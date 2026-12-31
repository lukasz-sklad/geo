//! Wysyłanie strony do internetu: przygotowanie kopii, zgoda i publikacja.

use crate::dostep::{self, token_google, Google};
use crate::skan::WERSJE;
use crate::{hosting, stan, strona, wspolna, zamaz};
use rayon::prelude::*;
use sha2::{Digest, Sha256};
use std::fs;
use std::io::{BufRead, Write};
use std::path::{Path, PathBuf};
use std::process::Command;

/// Trafia do adresu i do argumentów polecenia, więc tylko dozwolone znaki identyfikatora projektu Google.
fn poprawny_projekt(p: &str) -> bool {
    (6..=30).contains(&p.len())
        && p.starts_with(|c: char| c.is_ascii_lowercase())
        && p.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}

/// Edytor może zmienić `strona/` w trakcie pytania i wysyłania, dlatego wysyłana jest osobna kopia.
const KOPIA: &str = "do-wyslania";

/// Dowiązania zamiast kopiowania są bezpieczne: program nigdy nie zmienia tych plików w miejscu, tylko podmienia na nowe.
fn zamroz(mapa: &Path) -> Result<(), String> {
    let (z, na) = (mapa.join("strona"), mapa.join(KOPIA));
    let blad = |e: std::io::Error| format!("{}: {e}", na.display());
    if na.exists() {
        fs::remove_dir_all(&na).map_err(blad)?;
    }
    for f in [""].into_iter().chain(WERSJE.iter().map(|w| w.0)) {
        fs::create_dir_all(na.join(f)).map_err(blad)?;
        for p in fs::read_dir(z.join(f)).map_err(blad)? {
            let p = p.map_err(blad)?;
            let cel = na.join(f).join(p.file_name());
            if p.path().is_file() && fs::hard_link(p.path(), &cel).is_err() {
                fs::copy(p.path(), &cel).map_err(blad)?;
            }
        }
    }
    Ok(())
}

/// Kopia strony, o której wysłanie pytamy.
#[derive(serde::Serialize)]
pub struct Gotowa {
    pub ile: usize,
    pub adres: String,
    /// Projekt i skrót wszystkich plików. Zgoda dotyczy dokładnie tej zawartości.
    pub znak: String,
}

fn znak(strona: &Path, projekt: &str) -> Result<String, String> {
    let mut pliki = Vec::new();
    for f in [""].into_iter().chain(WERSJE.iter().map(|w| w.0)) {
        let folder = strona.join(f);
        for p in fs::read_dir(&folder).map_err(|e| format!("{}: {e}", folder.display()))? {
            let p = p.map_err(|e| e.to_string())?;
            if p.path().is_file() {
                pliki.push((format!("{f}/{}", p.file_name().to_string_lossy()), p.path()));
            }
        }
    }
    pliki.sort();
    let skrot = |(n, p): &(String, PathBuf)| {
        let t = fs::read(p).map_err(|e| format!("{}: {e}", p.display()))?;
        Ok(format!("{:x} {n}\n", Sha256::digest(t)))
    };
    let spis = pliki.par_iter().map(skrot).collect::<Result<String, String>>()?;
    Ok(format!("{projekt}-{:x}", Sha256::digest(spis)))
}

fn blokada(mapa: &Path) -> Result<fs::File, String> {
    let f = fs::File::create(mapa.join("blokada-wysylki")).map_err(|e| e.to_string())?;
    f.try_lock().map_err(|_| "ta mapa jest już wysyłana w innym oknie")?;
    Ok(f)
}

fn projekt(mapa: &Path) -> Result<String, String> {
    let p = stan::ustawienia(mapa)?.projekt_firebase;
    if poprawny_projekt(&p) {
        Ok(p)
    } else {
        Err(format!("wpisz identyfikator projektu jako projekt_firebase w {}", mapa.join("ustawienia.json").display()))
    }
}

/// Bez tego starsza kopia mogłaby zastąpić w internecie pracę drugiej osoby.
fn uzgodnij(mapa: &Path) -> Result<(), String> {
    if wspolna::jest(mapa) {
        wspolna::synchronizuj(mapa, &wspolna::wiadro(mapa)?).map_err(|e| format!("{e}. Strona nie została wysłana"))?;
    }
    Ok(())
}

pub fn przygotuj(mapa: &Path) -> Result<Gotowa, String> {
    stan::wczytaj(mapa)?;
    let _wysylka = blokada(mapa)?;
    uzgodnij(mapa)?;
    zamaz::wykryj_brakujace(mapa).map_err(|e| format!("{e}. Strona nie została przygotowana"))?;
    let _blokada = stan::zablokuj(mapa)?;
    let projekt = projekt(mapa)?; // dopiero teraz, bo synchronizacja mogła przynieść nowe ustawienia
    let s = stan::wczytaj(mapa)?;
    strona::buduj(mapa, &s)?;
    zamroz(mapa)?;
    let ile = s.zdjecia.iter().filter(|z| s.pozycja(z).is_some() && s.obraz(&z.id).is_some()).count();
    Ok(Gotowa { ile, adres: format!("https://{projekt}.web.app"), znak: znak(&mapa.join(KOPIA), &projekt)? })
}

/// Wysyła przygotowaną kopię. `false`: mapa zmieniła się po pytaniu, więc trzeba zapytać jeszcze raz.
pub fn wyslij_gotowa(mapa: &Path, zgoda: &str, postep: &(dyn Fn(String) + Sync)) -> Result<bool, String> {
    let _wysylka = blokada(mapa)?;
    let aktualna = || -> Result<Option<String>, String> {
        uzgodnij(mapa)?;
        let _blokada = stan::zablokuj(mapa)?; // edytor nie podmienia plików w trakcie liczenia
        let projekt = projekt(mapa)?;
        strona::buduj(mapa, &stan::wczytaj(mapa)?)?; // po zmianie w edytorze budowanie mogło się nie udać
        let zgodna = znak(&mapa.join("strona"), &projekt)? == zgoda && znak(&mapa.join(KOPIA), &projekt)? == zgoda;
        Ok(zgodna.then_some(projekt))
    };
    let Some(projekt) = aktualna()? else { return Ok(false) };
    if dostep::znajdz()?.is_some() {
        let g = Google::nowe(token_google());
        let wersja = hosting::wgraj(&g, hosting::ADRES, &projekt, &mapa.join(KOPIA), postep)?;
        // Wgrywanie mogło trwać minuty, a druga osoba mogła w tym czasie wysłać nowszą stronę.
        if aktualna()?.is_none() {
            return Ok(false);
        }
        hosting::opublikuj(&g, hosting::ADRES, &projekt, &wersja)?;
    } else {
        postep("Wysyłam przez firebase-tools".into());
        firebase_tools(mapa, &projekt)?;
    }
    Ok(true)
}

pub fn wyslij(mapa: &Path) -> Result<(), String> {
    loop {
        println!("Przygotowuję stronę…");
        let g = przygotuj(mapa)?;
        if g.ile == 0 {
            print!("Na mapie nie ma żadnego zdjęcia. Wysłanie usunie zdjęcia z {}. Wysłać pustą stronę? [t/N] ", g.adres);
        } else {
            print!("Zdjęć: {}. Każdy zobaczy je pod {}. Wysłać? [t/N] ", g.ile, g.adres);
        }
        std::io::stdout().flush().map_err(|e| e.to_string())?;
        let mut odp = String::new();
        std::io::stdin().lock().read_line(&mut odp).map_err(|e| e.to_string())?;
        if !matches!(odp.trim().to_lowercase().as_str(), "t" | "tak") {
            println!("Nic nie wysłano.");
            return Ok(());
        }
        if wyslij_gotowa(mapa, &g.znak, &|p| println!("{p}"))? {
            println!("Gotowe: {}", g.adres);
            return Ok(());
        }
        println!("Mapa zmieniła się w międzyczasie.");
    }
}

/// Bez pliku dostępu: oficjalne narzędzie i logowanie użytkownika.
fn firebase_tools(mapa: &Path, projekt: &str) -> Result<(), String> {
    // Nazwy zdjęć zależą od treści, więc mogą długo zostać w przeglądarce; reszta ma być zawsze świeża.
    let ustawienia = serde_json::json!({ "hosting": {
        "public": KOPIA,
        "ignore": ["**/.*", "**/*.tmp"],
        "headers": [
            { "source": "**", "headers": [{ "key": "Cache-Control", "value": "no-cache" }] },
            { "source": "{miniatury,zdjecia}/*.jpg", "headers": [{ "key": "Cache-Control", "value": "public, max-age=604800" }] },
        ],
    }});
    stan::zapisz_plik(&mapa.join("firebase.json"), &serde_json::to_vec_pretty(&ustawienia).map_err(|e| e.to_string())?)?;
    let wynik = Command::new("npx")
        .args(["--yes", "firebase-tools@16", "deploy", "--only", "hosting", "--project", projekt])
        .current_dir(mapa)
        .status()
        .map_err(|e| format!("npx: {e} – potrzebny jest Node.js"))?;
    if !wynik.success() {
        return Err("wysyłanie się nie udało. Jeśli to pierwszy raz, zaloguj się: npx firebase-tools@16 login".into());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{poprawny_projekt, zamroz, znak, KOPIA};
    use std::fs;

    #[test]
    fn kopia_nie_zmienia_sie_z_edytorem() {
        let m = std::env::temp_dir().join(format!("geo-mapa-wysylka-{}", std::process::id()));
        for (w, ..) in crate::skan::WERSJE {
            fs::create_dir_all(m.join("strona").join(w)).unwrap();
        }
        let dane = m.join("strona/dane.js");
        crate::stan::zapisz_plik(&dane, b"stare").unwrap();
        fs::write(m.join("strona/zdjecia/a.jpg"), "a").unwrap();
        fs::write(m.join("strona/mapa.kml"), "stary adres").unwrap();
        zamroz(&m).unwrap();
        // Zgoda obejmuje każdy wysyłany plik, nie tylko spis zdjęć.
        let z = |f: &str| znak(&m.join(f), "geo-mapa-2027").unwrap();
        assert_eq!(z("strona"), z(KOPIA));
        crate::stan::zapisz_plik(&m.join("strona/mapa.kml"), b"nowy adres").unwrap();
        assert_ne!(z("strona"), z(KOPIA));
        crate::stan::zapisz_plik(&dane, b"nowe").unwrap();
        fs::remove_file(m.join("strona/zdjecia/a.jpg")).unwrap();
        assert_eq!(fs::read(m.join(KOPIA).join("dane.js")).unwrap(), b"stare");
        assert!(m.join(KOPIA).join("zdjecia/a.jpg").exists());
        zamroz(&m).unwrap();
        assert_eq!(fs::read(m.join(KOPIA).join("dane.js")).unwrap(), b"nowe");
        assert!(!m.join(KOPIA).join("zdjecia/a.jpg").exists());
        fs::remove_dir_all(m).unwrap();
    }

    #[test]
    fn identyfikator_projektu() {
        assert!(poprawny_projekt("geo-mapa-2027"));
        for zly in ["", "--force", "Geo-mapa", "a.b/c-dd", "geo mapa"] {
            assert!(!poprawny_projekt(zly), "{zly}");
        }
    }
}
