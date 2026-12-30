//! Wspólna mapa: te same dane na kilku komputerach przez prywatne wiadro Google Cloud Storage.
//!
//! W wiadrze leży `mapa.json` i zmniejszone zdjęcia. Każdy komputer pamięta ostatnio uzgodnioną wersję (`baza`), więc
//! wiadomo, kto co zmienił, i zmiany dają się połączyć. Zapis udaje się tylko wtedy, gdy nikt inny nie zapisał w międzyczasie.

use crate::dostep;
use crate::skan::{obraz, WERSJE};
use crate::stan::{self, Reczna, Stan, Ustawienia, Zdjecie};
use crate::strona;
use rayon::prelude::*;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Mutex;
use std::time::Duration;

const FORMAT: u32 = 1;
const MAKS_PLIK: u64 = 64 * 1024 * 1024;

#[derive(Serialize, Deserialize, Clone, PartialEq, Debug)]
struct Wpis {
    zdjecie: Zdjecie,
    usuniete: bool,
}

/// To, co wspólne. Bez ścieżek z dysku: folder zdjęć każdy ma swój.
#[derive(Serialize, Deserialize, Clone, PartialEq, Default, Debug)]
struct Dane {
    format: u32,
    zdjecia: BTreeMap<String, Wpis>,
    reczne: BTreeMap<String, Reczna>,
    kolory: BTreeMap<String, String>,
    ustawienia: Ustawienia,
}

/// `wspolna.json` w folderze mapy.
#[derive(Serialize, Deserialize)]
struct Polaczenie {
    wiadro: String,
    baza: Option<Dane>,
}

fn plik(mapa: &Path) -> PathBuf {
    mapa.join("wspolna.json")
}

pub fn jest(mapa: &Path) -> bool {
    plik(mapa).is_file()
}

fn wczytaj(mapa: &Path) -> Result<Polaczenie, String> {
    stan::czytaj(&plik(mapa))
}

fn zapisz(mapa: &Path, p: &Polaczenie) -> Result<(), String> {
    stan::zapisz_plik(&plik(mapa), &serde_json::to_vec(p).map_err(|e| e.to_string())?)
}

impl Dane {
    fn z(s: &Stan, u: Ustawienia) -> Self {
        let wpis = |z: &Zdjecie, usuniete| (z.id.clone(), Wpis { zdjecie: z.clone(), usuniete });
        Dane {
            format: FORMAT,
            zdjecia: s.usuniete.iter().map(|z| wpis(z, true)).chain(s.zdjecia.iter().map(|z| wpis(z, false))).collect(),
            reczne: s.reczne.iter().map(|r| (r.id.clone(), r.clone())).collect(),
            kolory: s.kolory.clone(),
            ustawienia: u,
        }
    }

    /// Z internetu przyjmujemy tylko dane, które rozumiemy; `id` staje się nazwą pliku na dysku.
    fn sprawdz(self) -> Result<Self, String> {
        if self.format != FORMAT {
            return Err("wspólna mapa jest z nowszej wersji programu – zaktualizuj Geo-mapę".into());
        }
        let ok = |id: &str| !id.is_empty() && id.bytes().all(|b| b.is_ascii_hexdigit());
        let zdjecia = self.zdjecia.iter().all(|(id, w)| ok(id) && *id == w.zdjecie.id);
        if zdjecia && self.reczne.iter().all(|(id, r)| *id == r.id) {
            Ok(self)
        } else {
            Err("wspólna mapa ma uszkodzone dane".into())
        }
    }

    fn wpisz(self, s: &mut Stan) {
        let (usuniete, mut zdjecia): (Vec<_>, Vec<_>) = self.zdjecia.into_values().partition(|w| w.usuniete);
        zdjecia.sort_by(|a, b| a.zdjecie.sciezka.cmp(&b.zdjecie.sciezka));
        s.zdjecia = zdjecia.into_iter().map(|w| w.zdjecie).collect();
        s.usuniete = usuniete.into_iter().map(|w| w.zdjecie).collect();
        s.reczne = self.reczne.into_values().collect();
        s.kolory = self.kolory;
    }
}

/// Zmienione tylko u nas: nasze. W innym wypadku to, co w internecie. Zmienione u obu: późniejszy zapis, czyli nasz.
fn wybierz<T: PartialEq>(baza: &T, nasze: T, zdalne: T) -> T {
    if nasze == *baza {
        zdalne
    } else {
        nasze
    }
}

fn polacz(baza: Option<&Dane>, nasze: &Dane, zdalne: &Dane) -> Dane {
    let mut zdjecia = zdalne.zdjecia.clone();
    for (id, n) in &nasze.zdjecia {
        // Brak u nas nigdy nie usuwa. Usunięcie to osobny znacznik, a ten sam plik dodany przez dwie osoby ma to samo id.
        let b = baza.and_then(|b| b.zdjecia.get(id));
        if !zdjecia.contains_key(id) || b.is_some_and(|b| b != n) {
            zdjecia.insert(id.clone(), n.clone());
        }
    }

    let ids: BTreeSet<&String> = nasze.reczne.keys().chain(zdalne.reczne.keys()).collect();
    let mut reczne = BTreeMap::new();
    for id in ids {
        let (n, z) = (nasze.reczne.get(id), zdalne.reczne.get(id));
        let b = baza.and_then(|b| b.reczne.get(id));
        // Pozycja, nazwa i tekst osobno: jedna osoba może ustawiać miejsce, a druga opisywać.
        let punkt = |r: Option<&Reczna>| r.and_then(|r| r.punkt);
        let nazwa = |r: Option<&Reczna>| r.map_or(String::new(), |r| r.nazwa.clone());
        let tekst = |r: Option<&Reczna>| r.map_or(String::new(), |r| r.tekst.clone());
        let mut r = if n.is_some() && (n != b || z.is_none()) { n } else { z.or(n) }.expect("id pochodzi z jednej z map").clone();
        r.punkt = wybierz(&punkt(b), punkt(n), punkt(z));
        r.nazwa = wybierz(&nazwa(b), nazwa(n), nazwa(z));
        r.tekst = wybierz(&tekst(b), tekst(n), tekst(z));
        if !r.pusta() {
            reczne.insert(id.clone(), r);
        }
    }

    let mut kolory = nasze.kolory.clone();
    kolory.extend(zdalne.kolory.clone());

    // Świeżo dołączony komputer ma ustawienia domyślne, więc nie mogą zastąpić wspólnych.
    let pole = |f: fn(&Ustawienia) -> &String| {
        let (n, z) = (f(&nasze.ustawienia).clone(), f(&zdalne.ustawienia).clone());
        match baza {
            Some(b) => wybierz(f(&b.ustawienia), n, z),
            None if z.is_empty() => n,
            None => z,
        }
    };
    let ustawienia = Ustawienia {
        tytul: pole(|u| &u.tytul),
        klucz_google: pole(|u| &u.klucz_google),
        adres_strony: pole(|u| &u.adres_strony),
        projekt_firebase: pole(|u| &u.projekt_firebase),
    };
    Dane { format: FORMAT, zdjecia, reczne, kolory, ustawienia }
}

// ---- Wiadro ------------------------------------------------------------------------------------

/// Token dostępu; `true` prosi o nowy, bo poprzedni wygasł.
type Token = Box<dyn Fn(bool) -> Result<String, String> + Send + Sync>;

pub struct Wiadro {
    adres: String,
    nazwa: String,
    klient: ureq::Agent,
    token: Token,
    /// Ostatnio pobrana wersja: niezmienionej nie pobieramy co chwilę od nowa.
    ostatnie: Mutex<Option<(String, Dane)>>,
}

fn token_google(klient: ureq::Agent) -> Token {
    let pamiec: Mutex<Option<String>> = Mutex::new(None);
    Box::new(move |nowy| {
        let mut p = pamiec.lock().map_err(|e| e.to_string())?;
        if nowy {
            *p = None;
        }
        if p.is_none() {
            *p = Some(match dostep::znajdz()? {
                Some(d) => d.token(&klient)?,
                None => token_gcloud()?,
            });
        }
        Ok(p.clone().unwrap_or_default())
    })
}

fn token_gcloud() -> Result<String, String> {
    let w = Command::new("gcloud")
        .args(["auth", "print-access-token"])
        .output()
        .map_err(|_| "ten komputer nie ma jeszcze dostępu do wspólnej mapy – połóż plik dostep.json obok programu")?;
    if !w.status.success() {
        return Err("zaloguj się do wspólnej mapy: gcloud auth login".into());
    }
    Ok(String::from_utf8_lossy(&w.stdout).trim().to_string())
}

fn klient() -> ureq::Agent {
    ureq::Agent::config_builder().http_status_as_error(false).timeout_global(Some(Duration::from_secs(120))).build().into()
}

impl Wiadro {
    fn nowe(adres: &str, nazwa: &str, token: Token) -> Self {
        Wiadro { adres: adres.into(), nazwa: nazwa.into(), klient: klient(), token, ostatnie: Mutex::new(None) }
    }

    /// Kod odpowiedzi, numer wersji pliku i treść.
    fn zapytaj(&self, adres: &str, tresc: Option<&[u8]>) -> Result<(u16, String, Vec<u8>), String> {
        let mut odnowiony = false;
        loop {
            let token = format!("Bearer {}", (self.token)(odnowiony)?);
            let odp = match tresc {
                None => self.klient.get(adres).header("Authorization", &token).call(),
                Some(t) => {
                    let typ = if t.starts_with(b"{") { "application/json" } else { "image/jpeg" };
                    self.klient.post(adres).header("Authorization", &token).header("Content-Type", typ).send(t)
                }
            };
            let mut odp = odp.map_err(|e| format!("brak połączenia ze wspólną mapą ({e})"))?;
            let kod = odp.status().as_u16();
            if kod == 401 && !odnowiony {
                odnowiony = true;
                continue;
            }
            if matches!(kod, 401 | 403) {
                return Err("to konto nie ma dostępu do wspólnej mapy".into());
            }
            let wersja = odp.headers().get("x-goog-generation").and_then(|w| w.to_str().ok()).unwrap_or("0").to_string();
            let t = odp.body_mut().with_config().limit(MAKS_PLIK).read_to_vec().map_err(|e| format!("przerwane pobieranie ({e})"))?;
            return Ok((kod, wersja, t));
        }
    }

    fn pobierz(&self, nazwa: &str, inna_niz: &str) -> Result<Option<(String, Vec<u8>)>, String> {
        let warunek = if inna_niz.is_empty() { String::new() } else { format!("&ifGenerationNotMatch={inna_niz}") };
        let adres = format!("{}/storage/v1/b/{}/o/{}?alt=media{warunek}", self.adres, self.nazwa, nazwa.replace('/', "%2F"));
        match self.zapytaj(&adres, None)? {
            (200, wersja, t) => Ok(Some((wersja, t))),
            (304 | 404, ..) => Ok(None),
            (kod, ..) => Err(format!("wspólna mapa odpowiedziała błędem {kod} przy {nazwa}")),
        }
    }

    /// `false`: w wiadrze jest już inna wersja niż `zamiast` („0”: pliku ma nie być).
    fn wyslij(&self, nazwa: &str, tresc: &[u8], zamiast: &str) -> Result<bool, String> {
        let adres = format!(
            "{}/upload/storage/v1/b/{}/o?uploadType=media&name={}&ifGenerationMatch={zamiast}",
            self.adres,
            self.nazwa,
            nazwa.replace('/', "%2F")
        );
        match self.zapytaj(&adres, Some(tresc))? {
            (200, ..) => Ok(true),
            (412, ..) => Ok(false),
            (kod, ..) => Err(format!("wspólna mapa odpowiedziała błędem {kod} przy {nazwa}")),
        }
    }

    fn dane(&self) -> Result<(String, Option<Dane>), String> {
        let mut o = self.ostatnie.lock().map_err(|e| e.to_string())?;
        let znana = o.as_ref().map_or("", |(w, _)| w).to_string();
        if let Some((wersja, t)) = self.pobierz("mapa.json", &znana)? {
            let d: Dane = serde_json::from_slice(&t).map_err(|e| format!("wspólna mapa ma uszkodzone dane ({e})"))?;
            *o = Some((wersja, d.sprawdz()?));
        }
        Ok(o.as_ref().map_or(("0".into(), None), |(w, d)| (w.clone(), Some(d.clone()))))
    }
}

pub fn wiadro(mapa: &Path) -> Result<Wiadro, String> {
    Ok(Wiadro::nowe("https://storage.googleapis.com", &wczytaj(mapa)?.wiadro, token_google(klient())))
}

// ---- Synchronizacja ----------------------------------------------------------------------------

fn przenies(ids: &[&String], co: &str, praca: impl Fn(&str, &str) -> Result<(), String> + Sync) -> Result<(), String> {
    let gotowe = AtomicUsize::new(0);
    ids.par_iter().try_for_each(|id| {
        WERSJE.iter().try_for_each(|(w, ..)| praca(id, w))?;
        let n = gotowe.fetch_add(1, Ordering::Relaxed) + 1;
        if n.is_multiple_of(50) || n == ids.len() {
            println!("{co}: {n} z {}", ids.len());
        }
        Ok(())
    })
}

/// Uzgadnia mapę z wiadrem. `true`: z internetu przyszło coś nowego.
pub fn synchronizuj(mapa: &Path, w: &Wiadro) -> Result<bool, String> {
    let jedna = fs::File::create(mapa.join("blokada-synchronizacji")).map_err(|e| e.to_string())?;
    jedna.lock().map_err(|e| e.to_string())?;

    for _ in 0..8 {
        let baza = wczytaj(mapa)?.baza;
        let nasze = {
            let _blokada = stan::zablokuj(mapa)?;
            Dane::z(&stan::wczytaj(mapa)?, stan::ustawienia(mapa)?)
        };
        let (wersja, zdalne) = w.dane()?;
        let razem = zdalne.as_ref().map_or_else(|| nasze.clone(), |z| polacz(baza.as_ref(), &nasze, z));

        let brak: Vec<&String> = razem.zdjecia.keys().filter(|id| !crate::skan::gotowe(mapa, id)).collect();
        for (f, ..) in WERSJE {
            fs::create_dir_all(mapa.join("obrazy").join(f)).map_err(|e| e.to_string())?;
        }
        przenies(&brak, "Pobrane zdjęcia", |id, f| {
            let (_, t) = w.pobierz(&format!("{f}/{id}.jpg"), "")?.ok_or(format!("we wspólnej mapie brakuje pliku zdjęcia {id}"))?;
            stan::zapisz_plik(&obraz(mapa, id, f), &t)
        })?;
        // Najpierw pliki, potem spis: nikt nie zobaczy zdjęcia, którego jeszcze nie ma w wiadrze.
        let nowe: Vec<&String> = razem.zdjecia.keys().filter(|id| !zdalne.as_ref().is_some_and(|z| z.zdjecia.contains_key(*id))).collect();
        przenies(&nowe, "Wysłane zdjęcia", |id, f| {
            let p = obraz(mapa, id, f);
            w.wyslij(&format!("{f}/{id}.jpg"), &fs::read(&p).map_err(|e| format!("{}: {e}", p.display()))?, "0").map(|_| ())
        })?;
        if zdalne.as_ref() != Some(&razem) && !w.wyslij("mapa.json", &serde_json::to_vec(&razem).map_err(|e| e.to_string())?, &wersja)? {
            continue; // ktoś zapisał przed nami: łączymy jeszcze raz z jego wersją
        }

        let _blokada = stan::zablokuj(mapa)?;
        let (mut s, u) = (stan::wczytaj(mapa)?, stan::ustawienia(mapa)?);
        // W trakcie wysyłania edytor mógł zapisać kolejną zmianę; pójdzie do internetu w następnym przebiegu.
        let teraz = Dane::z(&s, u);
        let koniec = polacz(Some(&nasze), &teraz, &razem);
        let przyszlo = koniec != teraz;
        if przyszlo {
            if koniec.ustawienia != teraz.ustawienia {
                stan::zapisz_ustawienia(mapa, &koniec.ustawienia)?;
            }
            koniec.wpisz(&mut s);
            s.nadaj_kolory();
            stan::zapisz(mapa, &s)?;
        }
        let wiadro = w.nazwa.clone();
        zapisz(mapa, &Polaczenie { wiadro, baza: Some(razem) })?;
        if przyszlo || !mapa.join("strona/dane.js").exists() {
            strona::buduj(mapa, &s)?;
        }
        return Ok(przyszlo);
    }
    Err("ktoś ciągle zapisuje wspólną mapę – spróbuję ponownie za chwilę".into())
}

/// Zamienia mapę we wspólną albo dołącza nowy komputer (wtedy folderu mapy jeszcze nie ma).
pub fn dolacz(mapa: &Path, nazwa: &str) -> Result<(), String> {
    if nazwa.len() < 3 || !nazwa.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b"-_.".contains(&b)) {
        return Err(format!("zła nazwa wspólnej mapy: {nazwa}"));
    }
    dolacz_do(mapa, &Wiadro::nowe("https://storage.googleapis.com", nazwa, token_google(klient())))
}

fn dolacz_do(mapa: &Path, w: &Wiadro) -> Result<(), String> {
    if jest(mapa) && wczytaj(mapa)?.wiadro != w.nazwa {
        return Err("ta mapa jest już połączona z inną wspólną mapą".into());
    }
    w.dane()?; // brak dostępu ma nie zostawić mapy połączonej do połowy
    fs::create_dir_all(mapa).map_err(|e| format!("{}: {e}", mapa.display()))?;
    {
        let _blokada = stan::zablokuj(mapa)?;
        let mut s = if mapa.join("stan.json").exists() { stan::wczytaj(mapa)? } else { Stan::default() };
        if s.tutaj.is_empty() {
            s.tutaj = s.zdjecia.iter().map(stan::Lokalny::wpis).collect();
        }
        stan::zapisz(mapa, &s)?;
        if !jest(mapa) {
            zapisz(mapa, &Polaczenie { wiadro: w.nazwa.clone(), baza: None })?;
        }
    }
    synchronizuj(mapa, w).map(|_| ())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::skan::{skanuj, Zgody};
    use crate::stan::Punkt;
    use std::sync::Arc;

    type Pliki = Arc<Mutex<BTreeMap<String, (u64, Vec<u8>)>>>;

    /// Udaje Google Cloud Storage: pobieranie i zapis z warunkiem na numer wersji.
    fn serwer() -> (String, Pliki) {
        let s = Arc::new(tiny_http::Server::http("127.0.0.1:0").unwrap());
        let adres = format!("http://{}", s.server_addr());
        let pliki = Pliki::default();
        for _ in 0..4 {
            let (s, pliki) = (Arc::clone(&s), Arc::clone(&pliki));
            std::thread::spawn(move || {
                for mut r in s.incoming_requests() {
                    let url = r.url().replace("%2F", "/");
                    let param = |n: &str| url.split(['?', '&']).find_map(|p| p.strip_prefix(n)?.strip_prefix('=')).map(String::from);
                    let mut t = Vec::new();
                    r.as_reader().read_to_end(&mut t).unwrap();
                    let token = r.headers().iter().any(|h| h.field.equiv("Authorization") && h.value.as_str() == "Bearer dobry");
                    let mut p = pliki.lock().unwrap();
                    let (kod, wersja, tresc) = if !token {
                        (403, 0, vec![])
                    } else if let Some(n) = param("name") {
                        let w = p.get(&n).map_or(0, |x| x.0);
                        if param("ifGenerationMatch").unwrap() == w.to_string() {
                            p.insert(n, (w + 1, t));
                            (200, w + 1, vec![])
                        } else {
                            (412, w, vec![])
                        }
                    } else {
                        let n = url.split("/o/").nth(1).unwrap().split('?').next().unwrap();
                        match p.get(n) {
                            None => (404, 0, vec![]),
                            Some((w, _)) if param("ifGenerationNotMatch") == Some(w.to_string()) => (304, *w, vec![]),
                            Some((w, t)) => (200, *w, t.clone()),
                        }
                    };
                    drop(p);
                    let h = tiny_http::Header::from_bytes("x-goog-generation", wersja.to_string()).unwrap();
                    let _ = r.respond(tiny_http::Response::from_data(tresc).with_status_code(kod).with_header(h));
                }
            });
        }
        (adres, pliki)
    }

    fn wiadro(adres: &str) -> Wiadro {
        Wiadro::nowe(adres, "test", Box::new(|_| Ok("dobry".into())))
    }

    /// Wzór zależny od `n`, żeby różne zdjęcia nie wyglądały na powtórki.
    fn foto(p: &Path, n: u32, bok: u32) {
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        let punkt = |x: u32, y: u32| {
            let (kx, ky) = (x * 9 / bok, y * 8 / bok);
            image::Rgb([(((kx + 1) * (ky + 3) * (n * 37 + 11)) % 251) as u8; 3])
        };
        image::RgbImage::from_fn(bok, bok, punkt).save(p).unwrap();
    }

    struct Proba(PathBuf);
    impl Proba {
        fn nowa(n: &str) -> Self {
            Proba(std::env::temp_dir().join(format!("geo-mapa-wspolna-{n}-{}", std::process::id())))
        }
        fn p(&self, s: &str) -> PathBuf {
            self.0.join(s)
        }
    }
    impl Drop for Proba {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn zmien(mapa: &Path, f: impl FnOnce(&mut Stan)) {
        let _b = stan::zablokuj(mapa).unwrap();
        let mut s = stan::wczytaj(mapa).unwrap();
        f(&mut s);
        stan::zapisz(mapa, &s).unwrap();
    }

    fn id(mapa: &Path, sciezka: &str) -> String {
        stan::wczytaj(mapa).unwrap().zdjecia.iter().find(|z| z.sciezka == sciezka).expect(sciezka).id.clone()
    }

    fn sciezki(mapa: &Path) -> Vec<String> {
        stan::wczytaj(mapa).unwrap().zdjecia.iter().map(|z| z.sciezka.clone()).collect()
    }

    #[test]
    fn dwa_komputery() {
        let t = Proba::nowa("dwa");
        let (adres, pliki) = serwer();
        let (fa, fb, a, b) = (t.p("zdjecia-a"), t.p("zdjecia-b"), t.p("a"), t.p("b"));
        foto(&fa.join("Ławki/1.png"), 1, 400);
        foto(&fa.join("Ławki/2.png"), 2, 400);
        skanuj(&fa, &a, Zgody::default()).unwrap();
        let u = Ustawienia { tytul: "Miasto".into(), klucz_google: "klucz".into(), ..Default::default() };
        stan::zapisz_ustawienia(&a, &u).unwrap();
        let jeden = id(&a, "Ławki/1.png");
        zmien(&a, |s| s.ustaw(std::slice::from_ref(&jeden), Punkt::poprawny(52.123456789, 21.0)));

        // Konto bez dostępu niczego nie zaczyna.
        let obcy = Wiadro::nowe(&adres, "test", Box::new(|_| Ok("zly".into())));
        assert!(dolacz_do(&b, &obcy).is_err() && !b.exists());

        let (wa, wb) = (wiadro(&adres), wiadro(&adres));
        dolacz_do(&a, &wa).unwrap();
        dolacz_do(&b, &wb).unwrap();
        // Nowy komputer dostaje zdjęcia, pozycje, tytuł i klucz.
        assert_eq!(sciezki(&b), ["Ławki/1.png", "Ławki/2.png"]);
        assert!(stan::ustawienia(&b).unwrap() == u);
        assert!(b.join(format!("strona/zdjecia/{jeden}.jpg")).exists());
        assert!(!synchronizuj(&a, &wa).unwrap() && !synchronizuj(&b, &wb).unwrap());
        assert_eq!(pliki.lock().unwrap()["mapa.json"].0, 1, "bez zmian nie ma nowych zapisów");
        let spis = String::from_utf8(pliki.lock().unwrap()["mapa.json"].1.clone()).unwrap();
        assert!(!spis.contains("zdjecia-a"), "folder z dysku nie trafia do internetu");

        // Ten sam plik z innego folderu wchodzi raz, a różne zdjęcia dodane równocześnie zostają oba.
        fs::create_dir_all(fb.join("Inne")).unwrap();
        fs::copy(fa.join("Ławki/1.png"), fb.join("Inne/kopia.png")).unwrap();
        foto(&fb.join("Kosze/3.png"), 3, 400);
        skanuj(&fb, &b, Zgody::default()).unwrap();
        foto(&fa.join("Ławki/4.png"), 4, 400);
        skanuj(&fa, &a, Zgody::default()).unwrap();
        // Jedna osoba opisuje, druga przesuwa to samo zdjęcie.
        zmien(&a, |s| s.opisz(&jeden, "Ławka", ""));
        zmien(&b, |s| s.ustaw(std::slice::from_ref(&jeden), Punkt::poprawny(50.0, 20.0)));
        synchronizuj(&a, &wa).unwrap();
        assert!(synchronizuj(&b, &wb).unwrap() && synchronizuj(&a, &wa).unwrap());
        for m in [&a, &b] {
            assert_eq!(sciezki(m), ["Kosze/3.png", "Ławki/1.png", "Ławki/2.png", "Ławki/4.png"]);
            let s = stan::wczytaj(m).unwrap();
            let z = s.zdjecia.iter().find(|z| z.id == jeden).unwrap();
            assert_eq!((s.nazwa(z), s.pozycja(z)), ("Ławka", Punkt::poprawny(50.0, 20.0)));
        }

        // Zniknięcie folderu nic nie usuwa. Usunięcie przyciskiem działa u obu i skan go nie cofa.
        fs::remove_file(fa.join("Ławki/2.png")).unwrap();
        skanuj(&fa, &a, Zgody::default()).unwrap();
        zmien(&b, |s| s.usun(std::slice::from_ref(&jeden), true));
        synchronizuj(&b, &wb).unwrap();
        synchronizuj(&a, &wa).unwrap();
        skanuj(&fa, &a, Zgody::default()).unwrap();
        synchronizuj(&a, &wa).unwrap();
        assert_eq!(sciezki(&a), ["Kosze/3.png", "Ławki/2.png", "Ławki/4.png"]);
        zmien(&a, |s| s.usun(std::slice::from_ref(&jeden), false));
        synchronizuj(&a, &wa).unwrap();
        synchronizuj(&b, &wb).unwrap();
        let s = stan::wczytaj(&b).unwrap();
        assert_eq!(s.nazwa(s.zdjecia.iter().find(|z| z.id == jeden).unwrap()), "Ławka");

        // Przeniesienie pliku do innego folderu zmienia kategorię, ale tylko u osoby, która go dodała.
        fs::create_dir_all(fa.join("Stare")).unwrap();
        fs::rename(fa.join("Ławki/1.png"), fa.join("Stare/1.png")).unwrap();
        skanuj(&fa, &a, Zgody::default()).unwrap();
        synchronizuj(&a, &wa).unwrap();
        skanuj(&fb, &b, Zgody::default()).unwrap();
        synchronizuj(&b, &wb).unwrap();
        assert_eq!(id(&b, "Stare/1.png"), jeden);
    }

    #[test]
    fn zapisy_w_tym_samym_czasie_nie_gina() {
        let t = Proba::nowa("razem");
        let (adres, _) = serwer();
        let (f, a, b) = (t.p("f"), t.p("a"), t.p("b"));
        for n in 0..8 {
            foto(&f.join(format!("A/{n}.png")), n, 60);
        }
        skanuj(&f, &a, Zgody::default()).unwrap();
        dolacz_do(&a, &wiadro(&adres)).unwrap();
        dolacz_do(&b, &wiadro(&adres)).unwrap();
        let ids: Vec<String> = stan::wczytaj(&a).unwrap().zdjecia.iter().map(|z| z.id.clone()).collect();
        std::thread::scope(|w| {
            for (m, polowa) in [(&a, &ids[..4]), (&b, &ids[4..])] {
                let adres = &adres;
                w.spawn(move || {
                    let wiadro = wiadro(adres);
                    for id in polowa {
                        zmien(m, |s| s.opisz(id, &format!("nazwa {id}"), "tekst"));
                        synchronizuj(m, &wiadro).unwrap();
                    }
                });
            }
        });
        for m in [&a, &b] {
            synchronizuj(m, &wiadro(&adres)).unwrap();
            let s = stan::wczytaj(m).unwrap();
            assert!(s.zdjecia.iter().all(|z| s.nazwa(z) == format!("nazwa {}", z.id)), "{}", m.display());
        }
    }

    #[test]
    fn podobne_i_poprawione_zdjecia() {
        let t = Proba::nowa("podobne");
        let (f, m) = (t.p("f"), t.p("m"));
        foto(&f.join("A/duze.png"), 1, 900);
        foto(&f.join("A/inne.png"), 2, 900);
        image::open(f.join("A/duze.png"))
            .unwrap()
            .resize(300, 300, image::imageops::FilterType::Triangle)
            .save(f.join("A/male.jpg"))
            .unwrap();
        skanuj(&f, &m, Zgody::default()).unwrap();
        assert_eq!(stan::wczytaj(&m).unwrap().powtorki(), [[id(&m, "A/duze.png"), id(&m, "A/male.jpg")]]);

        // Ponowny eksport: ta sama ścieżka i czas wykonania, inna treść. Opis przechodzi na nową wersję.
        let mut s = stan::wczytaj(&m).unwrap();
        s.zdjecia[0].czas = Some("t".into());
        let (stary, mut nowy) = (s.zdjecia[0].id.clone(), s.zdjecia[0].clone());
        s.opisz(&stary, "Opis", "");
        nowy.id = "ab".into();
        assert_eq!(s.doloz(&f, vec![nowy.clone()]), (0, 0));
        s.odswiez_reczne();
        assert_eq!((s.zdjecia.len(), s.usuniete[0].id.as_str(), s.nazwa(&nowy)), (3, stary.as_str(), "Opis"));
    }

    #[test]
    fn dane_z_internetu_nie_wyjda_poza_folder() {
        let d = |id: &str| {
            let z = serde_json::json!({ "id": id, "sciezka": "a", "kategoria": "", "podkategoria": "", "czas": null, "gps": null, "rozmiar": 1, "zmieniony": null });
            serde_json::from_value::<Dane>(serde_json::json!({ "format": 1, "zdjecia": { id: { "zdjecie": z, "usuniete": false } }, "reczne": {}, "kolory": {}, "ustawienia": {} })).unwrap()
        };
        assert!(d("ab12").sprawdz().is_ok());
        assert!(d("../../x").sprawdz().is_err() && d("").sprawdz().is_err());
        assert!(Dane { format: 2, ..d("ab") }.sprawdz().is_err());
    }
}
