//! Wysyłanie `strona/` do Firebase Hosting oficjalnym narzędziem `firebase-tools`.

use crate::skan::WERSJE;
use crate::{stan, strona, wspolna};
use std::fs;
use std::io::{BufRead, Write};
use std::path::Path;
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

pub fn wyslij(mapa: &Path) -> Result<(), String> {
    stan::wczytaj(mapa)?;
    let projekt = stan::ustawienia(mapa)?.projekt_firebase;
    if !poprawny_projekt(&projekt) {
        return Err(format!("wpisz identyfikator projektu jako projekt_firebase w {}", mapa.join("ustawienia.json").display()));
    }
    let wysylka = fs::File::create(mapa.join("blokada-wysylki")).map_err(|e| e.to_string())?;
    wysylka.try_lock().map_err(|_| "ta mapa jest już wysyłana w innym oknie")?;
    if wspolna::jest(mapa) {
        println!("Sprawdzam wspólną mapę…");
        // Bez tego starsza kopia mogłaby zastąpić w internecie pracę drugiej osoby.
        wspolna::synchronizuj(mapa, &wspolna::wiadro(mapa)?).map_err(|e| format!("{e}. Strona nie została wysłana"))?;
    }
    let s = {
        let _blokada = stan::zablokuj(mapa)?;
        let s = stan::wczytaj(mapa)?;
        strona::buduj(mapa, &s)?;
        zamroz(mapa)?;
        s
    };
    let ile = s.zdjecia.iter().filter(|z| s.pozycja(z).is_some()).count();
    if ile == 0 {
        print!("Na mapie nie ma żadnego zdjęcia. Wysłanie usunie zdjęcia z https://{projekt}.web.app. Wysłać pustą stronę? [t/N] ");
    } else {
        print!("Zdjęć: {ile}. Każdy zobaczy je pod https://{projekt}.web.app. Wysłać? [t/N] ");
    }
    std::io::stdout().flush().map_err(|e| e.to_string())?;
    let mut odp = String::new();
    std::io::stdin().lock().read_line(&mut odp).map_err(|e| e.to_string())?;
    if !matches!(odp.trim().to_lowercase().as_str(), "t" | "tak") {
        println!("Nic nie wysłano.");
        return Ok(());
    }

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
        .args(["--yes", "firebase-tools@16", "deploy", "--only", "hosting", "--project", &projekt])
        .current_dir(mapa)
        .status()
        .map_err(|e| format!("npx: {e} – potrzebny jest Node.js"))?;
    if !wynik.success() {
        return Err("wysyłanie się nie udało. Jeśli to pierwszy raz, zaloguj się: npx firebase-tools@16 login".into());
    }
    println!("Gotowe: https://{projekt}.web.app");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{poprawny_projekt, zamroz, KOPIA};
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
        zamroz(&m).unwrap();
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
