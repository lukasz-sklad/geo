//! Wspólna mapa: te same dane na kilku komputerach przez prywatne wiadro Google Cloud Storage.
//!
//! W wiadrze leży `mapa.json` i zmniejszone zdjęcia. Każdy komputer pamięta ostatnio uzgodnioną wersję (`baza`), więc
//! wiadomo, kto co zmienił, i zmiany dają się połączyć. Zapis udaje się tylko wtedy, gdy nikt inny nie zapisał w międzyczasie.

use crate::dostep::{token_google, Google, Token};
use crate::skan::{obraz, WERSJE};
use crate::stan::{self, Pole, Reczna, Stan, Ustawienia, Zamazanie, Zdjecie};
use crate::strona;
use rayon::prelude::*;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::Mutex;

/// Numer rośnie dopiero, gdy na mapie jest coś, co starszy program by zgubił. Wtedy prosi on o aktualizację.
/// 2: usunięte na zawsze, 3: zamazywanie.
fn format(d: &Dane) -> u32 {
    match (d.zamazuj || !d.zamazane.is_empty(), d.skasowane.is_empty()) {
        (true, _) => 3,
        (false, false) => 2,
        (false, true) => 1,
    }
}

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
    /// Usunięte na zawsze. Lista tylko rośnie i wygrywa z każdą inną zmianą.
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    skasowane: BTreeSet<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    zamazuj: bool,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    zamazane: BTreeMap<String, Zamazanie>,
}

/// `wspolna.json` w folderze mapy.
#[derive(Serialize, Deserialize)]
struct Polaczenie {
    wiadro: String,
    baza: Option<Dane>,
    /// Zapisane zmiany z internetu, których nie ma jeszcze na stronie: poprzednie budowanie się nie udało.
    #[serde(default)]
    przebuduj: bool,
    /// Uzgodnione z wiadrem, ale może jeszcze nie wpisane do mapy. Bez tego po przerwaniu programu wartość
    /// przyjęta z internetu wyglądałaby jak nasza zmiana i zastąpiłaby nowszą.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    w_toku: Option<WToku>,
}

#[derive(Serialize, Deserialize)]
struct WToku {
    nasze: Dane,
    razem: Dane,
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
        let d = Dane {
            format: 0,
            zdjecia: s.usuniete.iter().map(|z| wpis(z, true)).chain(s.zdjecia.iter().map(|z| wpis(z, false))).collect(),
            reczne: s.reczne.iter().map(|r| (r.id.clone(), r.clone())).collect(),
            kolory: s.kolory.clone(),
            ustawienia: u,
            skasowane: s.skasowane.clone(),
            zamazuj: s.zamazuj,
            zamazane: s.zamazane.clone(),
        };
        Dane { format: format(&d), ..d }
    }

    /// Z internetu przyjmujemy tylko dane, które rozumiemy; `id` staje się nazwą pliku na dysku.
    fn sprawdz(self) -> Result<Self, String> {
        if !(1..=3).contains(&self.format) {
            return Err("wspólna mapa jest z nowszej wersji programu – zaktualizuj Geo-mapę".into());
        }
        let ok = |id: &str| !id.is_empty() && id.bytes().all(|b| b.is_ascii_hexdigit());
        let zdjecia = self.zdjecia.iter().all(|(id, w)| ok(id) && *id == w.zdjecie.id);
        let zamazane = self.zamazane.iter().all(|(id, z)| ok(id) && z.pola.iter().flatten().all(Pole::poprawne));
        if zdjecia && zamazane && self.skasowane.iter().all(|id| ok(id)) && self.reczne.iter().all(|(id, r)| *id == r.id) {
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
        s.skasowane = self.skasowane;
        s.zamazuj = self.zamazuj;
        s.zamazane = self.zamazane;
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
        let razem = match (zdjecia.remove(id), b) {
            (None, _) => n.clone(),
            // Usunięcie po dowolnej stronie wygrywa z samym dodaniem tego samego pliku.
            (Some(z), None) => Wpis { usuniete: z.usuniete || n.usuniete, ..z },
            // Osobno, bo samo przeniesienie pliku nie może cofnąć usunięcia przez drugą osobę.
            (Some(z), Some(b)) => {
                Wpis { zdjecie: wybierz(&b.zdjecie, n.zdjecie.clone(), z.zdjecie), usuniete: wybierz(&b.usuniete, n.usuniete, z.usuniete) }
            }
        };
        zdjecia.insert(id.clone(), razem);
    }

    let skasowane: BTreeSet<String> = nasze.skasowane.union(&zdalne.skasowane).cloned().collect();
    zdjecia.retain(|id, _| !skasowane.contains(id));

    let ids: BTreeSet<&String> = nasze.reczne.keys().chain(zdalne.reczne.keys()).filter(|id| !skasowane.contains(*id)).collect();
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
        if let Some(w) = zdjecia.get(id) {
            (r.sciezka, r.czas) = (w.zdjecie.sciezka.clone(), w.zdjecie.czas.clone());
        }
        if !r.pusta() {
            reczne.insert(id.clone(), r);
        }
    }

    let mut zamazane = zdalne.zamazane.clone();
    for (id, n) in &nasze.zamazane {
        let b = baza.and_then(|b| b.zamazane.get(id)).cloned().unwrap_or_default();
        let z = zamazane.entry(id.clone()).or_default();
        // Osobno, bo jedna osoba mogła zmienić ustawienie, gdy u drugiej kończyło się wykrywanie.
        z.tryb = wybierz(&b.tryb, n.tryb, z.tryb);
        // Samo wykrywanie nie może zastąpić poprawek człowieka z drugiego komputera.
        if n.reczne && z.reczne {
            // Obie osoby coś zaznaczyły: zostają pola obu, a znikają te, które ktoś zdjął.
            let lista = |z: &Zamazanie| z.pola.clone().unwrap_or_default();
            let (bylo, nasze, mut pola) = (lista(&b), lista(n), lista(z));
            pola.retain(|p| nasze.contains(p) || !bylo.contains(p));
            let nowe: Vec<Pole> = nasze.into_iter().filter(|p| !pola.contains(p) && !bylo.contains(p)).collect();
            pola.extend(nowe);
            z.pola = Some(pola);
        } else if (&n.pola, n.reczne) != (&b.pola, b.reczne) && (n.reczne || !z.reczne) {
            (z.pola, z.reczne) = (n.pola.clone(), n.reczne);
        }
    }
    zamazane.retain(|id, _| !skasowane.contains(id));
    // Bez wspólnej wersji ostrożniej: zamazywać, jeśli chciała tego choć jedna osoba.
    let zamazuj = baza.map_or(nasze.zamazuj || zdalne.zamazuj, |b| wybierz(&b.zamazuj, nasze.zamazuj, zdalne.zamazuj));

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
    let d = Dane { format: 0, zdjecia, reczne, kolory, ustawienia, skasowane, zamazuj, zamazane };
    Dane { format: format(&d), ..d }
}

// ---- Wiadro ------------------------------------------------------------------------------------

pub struct Wiadro {
    adres: String,
    nazwa: String,
    google: Google,
    /// Ostatnio pobrana wersja: niezmienionej nie pobieramy co chwilę od nowa.
    ostatnie: Mutex<Option<(String, Dane)>>,
    /// Usunięte na zawsze, których kopie ten program już sprawdził.
    posprzatane: Mutex<BTreeSet<String>>,
}

impl Wiadro {
    fn nowe(adres: &str, nazwa: &str, token: Token) -> Self {
        Wiadro {
            adres: adres.into(),
            nazwa: nazwa.into(),
            google: Google::nowe(token),
            ostatnie: Mutex::new(None),
            posprzatane: Mutex::default(),
        }
    }

    fn pobierz(&self, nazwa: &str, inna_niz: &str) -> Result<Option<(String, Vec<u8>)>, String> {
        let warunek = if inna_niz.is_empty() { String::new() } else { format!("&ifGenerationNotMatch={inna_niz}") };
        let adres = format!("{}/storage/v1/b/{}/o/{}?alt=media{warunek}", self.adres, self.nazwa, nazwa.replace('/', "%2F"));
        match self.google.zapytaj("GET", &adres, "", &[])? {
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
        let typ = if nazwa.ends_with(".json") { "application/json" } else { "image/jpeg" };
        match self.google.zapytaj("POST", &adres, typ, tresc)? {
            (200, ..) => Ok(true),
            (412, ..) => Ok(false),
            (kod, ..) => Err(format!("wspólna mapa odpowiedziała błędem {kod} przy {nazwa}")),
        }
    }

    /// Usuwa kopie tych zdjęć ze wszystkimi wersjami. Zwykłe usunięcie w wiadrze z historią zmian tylko odkłada
    /// plik do historii. Spis całego folderu, bo to kilka zapytań bez względu na liczbę usuniętych.
    fn usun_kopie(&self, ids: &BTreeSet<String>) -> Result<(), String> {
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct Spis {
            #[serde(default)]
            items: Vec<Wersja>,
            next_page_token: Option<String>,
        }
        #[derive(Deserialize)]
        struct Wersja {
            name: String,
            generation: String,
        }
        let blad = |kod| format!("wspólna mapa odpowiedziała błędem {kod} przy usuwaniu zdjęć");
        let wiadro = format!("{}/storage/v1/b/{}/o", self.adres, self.nazwa);
        for (f, ..) in WERSJE {
            let mut znalezione = Vec::new();
            let mut strona = String::new();
            loop {
                let adres = format!("{wiadro}?versions=true&prefix={f}%2F&fields=nextPageToken,items(name,generation)&pageToken={strona}");
                let spis: Spis = match self.google.zapytaj("GET", &adres, "", &[])? {
                    (200, _, t) => serde_json::from_slice(&t).map_err(|e| format!("niezrozumiała odpowiedź wspólnej mapy ({e})"))?,
                    (kod, ..) => return Err(blad(kod)),
                };
                let id = |n: &str| n.strip_prefix(f)?.strip_prefix('/')?.strip_suffix(".jpg").map(String::from);
                znalezione.extend(spis.items.into_iter().filter(|w| id(&w.name).is_some_and(|id| ids.contains(&id))));
                let Some(nastepna) = spis.next_page_token else { break };
                strona = nastepna.bytes().map(|b| format!("%{b:02X}")).collect();
            }
            znalezione.par_iter().try_for_each(|w| {
                let adres = format!("{wiadro}/{}?generation={}", w.name.replace('/', "%2F"), w.generation);
                match self.google.zapytaj("DELETE", &adres, "", &[])? {
                    (200 | 204 | 404, ..) => Ok(()),
                    (kod, ..) => Err(blad(kod)),
                }
            })?;
        }
        Ok(())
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
    Ok(Wiadro::nowe("https://storage.googleapis.com", &wczytaj(mapa)?.wiadro, token_google()))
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

/// Ile razy przyszły zmiany z internetu, bez względu na to, kto uruchomił synchronizację: edytor czy wysyłanie strony.
pub static ZMIANY: AtomicU64 = AtomicU64::new(0);

/// Stan mapy gotowy do zmiany; blokadę trzyma wołający. Najpierw wpisuje wynik z `w_toku`, bo ponowione po zmianie
/// mogłoby ją cofnąć, np. przywrócenie zdjęcia. Można to bezpiecznie powtórzyć po przerwaniu w dowolnym miejscu.
pub fn stan_do_zmiany(mapa: &Path) -> Result<Stan, String> {
    let mut s = stan::wczytaj(mapa)?;
    if !jest(mapa) {
        return Ok(s);
    }
    let mut p = wczytaj(mapa)?;
    let Some(t) = &p.w_toku else { return Ok(s) };
    let teraz = Dane::z(&s, stan::ustawienia(mapa)?);
    let koniec = polacz(Some(&t.nasze), &teraz, &t.razem);
    if koniec != teraz {
        p.przebuduj = true;
        zapisz(mapa, &p)?;
        if koniec.ustawienia != teraz.ustawienia {
            stan::zapisz_ustawienia(mapa, &koniec.ustawienia)?;
        }
        koniec.wpisz(&mut s);
        s.nadaj_kolory();
        stan::zapisz(mapa, &s)?;
    }
    p.baza = p.w_toku.take().map(|t| t.razem);
    zapisz(mapa, &p)?;
    Ok(s)
}

/// Wpisuje przyjęte zmiany do mapy i na stronę.
fn dokoncz(mapa: &Path) -> Result<bool, String> {
    let _blokada = stan::zablokuj(mapa)?;
    let s = stan_do_zmiany(mapa)?;
    let mut p = wczytaj(mapa)?;
    if !p.przebuduj && mapa.join("strona/dane.js").exists() {
        return Ok(false);
    }
    strona::buduj(mapa, &s)?;
    p.przebuduj = false;
    zapisz(mapa, &p)?;
    ZMIANY.fetch_add(1, Ordering::Relaxed);
    Ok(true)
}

/// Kasuje kopie zdjęć usuniętych na zawsze, dopiero gdy spis bez nich jest już w wiadrze. Po każdym uruchomieniu
/// programu sprawdza wszystkie od nowa: inny komputer mógł przerwać sprzątanie albo wysłać kopię już po nim.
fn posprzataj(mapa: &Path, w: &Wiadro) -> Result<(), String> {
    let skasowane = wczytaj(mapa)?.baza.map(|b| b.skasowane).unwrap_or_default();
    let mut posprzatane = w.posprzatane.lock().map_err(|e| e.to_string())?;
    // Kopia na dysku mogła powstać później, w trwającym skanie.
    let na_dysku = |id: &str| WERSJE.iter().any(|(f, ..)| obraz(mapa, id, f).exists());
    let zostaly: BTreeSet<String> = skasowane.into_iter().filter(|id| !posprzatane.contains(id) || na_dysku(id)).collect();
    if zostaly.is_empty() {
        return Ok(());
    }
    w.usun_kopie(&zostaly)?;
    zostaly.iter().try_for_each(|id| crate::skan::skasuj_obrazy(mapa, id))?;
    posprzatane.extend(zostaly);
    Ok(())
}

/// Uzgadnia mapę z wiadrem. `true`: z internetu przyszło coś nowego.
pub fn synchronizuj(mapa: &Path, w: &Wiadro) -> Result<bool, String> {
    let jedna = fs::File::create(mapa.join("blokada-synchronizacji")).map_err(|e| e.to_string())?;
    jedna.lock().map_err(|e| e.to_string())?;

    let odzyskane = wczytaj(mapa)?.w_toku.is_some() && dokoncz(mapa)?;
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

        if baza.as_ref() != Some(&razem) || nasze != razem {
            let _blokada = stan::zablokuj(mapa)?;
            zapisz(mapa, &Polaczenie { w_toku: Some(WToku { nasze, razem }), ..wczytaj(mapa)? })?;
        }
        let zmiana = dokoncz(mapa)? || odzyskane;
        posprzataj(mapa, w)?;
        return Ok(zmiana);
    }
    Err("ktoś ciągle zapisuje wspólną mapę – spróbuję ponownie za chwilę".into())
}

/// Zamienia mapę we wspólną albo dołącza nowy komputer (wtedy folderu mapy jeszcze nie ma).
pub fn dolacz(mapa: &Path, nazwa: &str) -> Result<(), String> {
    if nazwa.len() < 3 || !nazwa.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b"-_.".contains(&b)) {
        return Err(format!("zła nazwa wspólnej mapy: {nazwa}"));
    }
    dolacz_do(mapa, &Wiadro::nowe("https://storage.googleapis.com", nazwa, token_google()))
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
            zapisz(mapa, &Polaczenie { wiadro: w.nazwa.clone(), baza: None, przebuduj: false, w_toku: None })?;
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
                            // Wiadro z historią zmian: poprzednia wersja zostaje pod `nazwa#numer`.
                            if let Some(stara) = p.remove(&n) {
                                p.insert(format!("{n}#{w}"), stara);
                            }
                            p.insert(n, (w + 1, t));
                            (200, w + 1, vec![])
                        } else {
                            (412, w, vec![])
                        }
                    } else if *r.method() == tiny_http::Method::Delete {
                        let n = url.split("/o/").nth(1).unwrap().split('?').next().unwrap();
                        match (param("generation"), p.get(n).map(|x| x.0)) {
                            (Some(g), Some(w)) if g == w.to_string() => (if p.remove(n).is_some() { 204 } else { 404 }, 0, vec![]),
                            (Some(g), _) => (if p.remove(&format!("{n}#{g}")).is_some() { 204 } else { 404 }, 0, vec![]),
                            (None, Some(w)) => {
                                let stara = p.remove(n).unwrap();
                                p.insert(format!("{n}#{w}"), stara);
                                (204, 0, vec![])
                            }
                            (None, None) => (404, 0, vec![]),
                        }
                    } else if let Some(n) = param("prefix") {
                        let pasuja = p.iter().filter(|(k, _)| k.starts_with(&n));
                        let items: Vec<_> = pasuja
                            .map(|(k, x)| serde_json::json!({ "name": k.split('#').next(), "generation": x.0.to_string() }))
                            .collect();
                        // Po dwa na stronę, a znak następnej ma na końcu „=”, który trzeba zakodować.
                        let znak = param("pageToken").unwrap_or_default().replace("%3D", "").replace("%3", "");
                        let od: usize = znak.parse().unwrap_or(0);
                        let mut o = serde_json::json!({ "items": items[od..items.len().min(od + 2)] });
                        if od + 2 < items.len() {
                            o["nextPageToken"] = format!("{}=", od + 2).into();
                        }
                        (200, 0, serde_json::to_vec(&o).unwrap())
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
        let mut s = stan_do_zmiany(mapa).unwrap();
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

        // Ta sama kopia dodana z drugiego folderu na tym samym komputerze nie jest przeniesieniem.
        let fc = t.p("zdjecia-c");
        fs::create_dir_all(fc.join("Kopie")).unwrap();
        fs::copy(fa.join("Stare/1.png"), fc.join("Kopie/x.png")).unwrap();
        skanuj(&fc, &a, Zgody::default()).unwrap();
        assert_eq!(id(&a, "Stare/1.png"), jeden);
        skanuj(&fa, &a, Zgody::default()).unwrap();

        // Jedna osoba przenosi plik, druga w tym czasie usuwa zdjęcie i opisuje inne: usunięcie zostaje.
        let cztery = id(&b, "Ławki/4.png");
        fs::rename(fa.join("Stare/1.png"), fa.join("Ławki/1.png")).unwrap();
        fs::rename(fa.join("Ławki/4.png"), fa.join("Stare/4.png")).unwrap();
        skanuj(&fa, &a, Zgody::default()).unwrap();
        zmien(&b, |s| s.usun(std::slice::from_ref(&jeden), true));
        zmien(&b, |s| s.opisz(&cztery, "Cztery", ""));
        synchronizuj(&b, &wb).unwrap();
        synchronizuj(&a, &wa).unwrap();
        synchronizuj(&b, &wb).unwrap();
        for m in [&a, &b] {
            let s = stan::wczytaj(m).unwrap();
            assert!(s.usuniete.iter().any(|z| z.id == jeden) && s.zdjecia.iter().all(|z| z.id != jeden));
            assert_eq!(s.reczne.iter().find(|r| r.id == cztery).unwrap().sciezka, "Stare/4.png");
        }

        // Nieudane budowanie strony zostaje dokończone i zgłoszone przy następnej synchronizacji.
        zmien(&a, |s| s.opisz(&cztery, "Po awarii", ""));
        synchronizuj(&a, &wa).unwrap();
        fs::remove_file(b.join("strona/dane.js")).unwrap();
        fs::create_dir_all(b.join("strona/dane.js/x")).unwrap();
        assert!(synchronizuj(&b, &wb).is_err());
        fs::remove_dir_all(b.join("strona/dane.js")).unwrap();
        fs::write(b.join("strona/dane.js"), "stare").unwrap();
        assert!(synchronizuj(&b, &wb).unwrap());
        assert!(!synchronizuj(&b, &wb).unwrap());

        // Program przerwany przed wpisaniem zmian do mapy (false) albo tuż po nim (true): nowsza zmiana A zostaje.
        let nazwa = |m: &Path| stan::wczytaj(m).unwrap().reczne.iter().find(|r| r.id == cztery).unwrap().nazwa.clone();
        for po_wpisaniu in [false, true] {
            let stare = wczytaj(&b).unwrap().baza.unwrap();
            let stan_przed = fs::read(b.join("stan.json")).unwrap();
            zmien(&a, |s| s.opisz(&cztery, "druga", ""));
            synchronizuj(&a, &wa).unwrap();
            synchronizuj(&b, &wb).unwrap();
            let razem = wczytaj(&b).unwrap().baza.unwrap();
            if !po_wpisaniu {
                fs::write(b.join("stan.json"), stan_przed).unwrap();
            }
            let w_toku = Some(WToku { nasze: stare.clone(), razem });
            zapisz(&b, &Polaczenie { baza: Some(stare), w_toku, ..wczytaj(&b).unwrap() }).unwrap();
            zmien(&a, |s| s.opisz(&cztery, "trzecia", ""));
            synchronizuj(&a, &wa).unwrap();
            synchronizuj(&b, &wb).unwrap();
            synchronizuj(&a, &wa).unwrap();
            assert_eq!((nazwa(&a), nazwa(&b)), ("trzecia".into(), "trzecia".into()), "{po_wpisaniu}");
        }

        // Usunięcie przyjęte, ale zapis `w_toku` został. Przywrócenie zrobione przed ponowieniem ma zostać.
        let stare = wczytaj(&b).unwrap().baza.unwrap();
        zmien(&a, |s| s.usun(std::slice::from_ref(&cztery), true));
        synchronizuj(&a, &wa).unwrap();
        synchronizuj(&b, &wb).unwrap();
        let w_toku = Some(WToku { nasze: stare.clone(), razem: wczytaj(&b).unwrap().baza.unwrap() });
        zapisz(&b, &Polaczenie { baza: Some(stare), w_toku, ..wczytaj(&b).unwrap() }).unwrap();
        zmien(&b, |s| s.usun(std::slice::from_ref(&cztery), false));
        synchronizuj(&b, &wb).unwrap();
        synchronizuj(&a, &wa).unwrap();
        for m in [&a, &b] {
            assert!(stan::wczytaj(m).unwrap().zdjecia.iter().any(|z| z.id == cztery));
        }

        // Ten sam plik dodany u obu przed synchronizacją: usunięcie zostaje, kto by go nie zrobił.
        let d = |m: &Path| Dane::z(&stan::wczytaj(m).unwrap(), Ustawienia::default());
        let jest = d(&a);
        let mut bez = jest.clone();
        bez.zdjecia.get_mut(&cztery).unwrap().usuniete = true;
        assert!(polacz(None, &bez, &jest).zdjecia[&cztery].usuniete);
        assert!(polacz(None, &jest, &bez).zdjecia[&cztery].usuniete);
    }

    #[test]
    fn usuniete_na_zawsze_nie_wraca() {
        let t = Proba::nowa("zawsze");
        let (adres, pliki) = serwer();
        let (f, a, b, c) = (t.p("f"), t.p("a"), t.p("b"), t.p("c"));
        for n in 1..4 {
            foto(&f.join(format!("A/{n}.png")), n, 60);
        }
        skanuj(&f, &a, Zgody::default()).unwrap();
        let (wa, wb) = (wiadro(&adres), wiadro(&adres));
        dolacz_do(&a, &wa).unwrap();
        dolacz_do(&b, &wb).unwrap();
        let ids = [id(&a, "A/1.png")];
        let kopie = |m: &Path| WERSJE.iter().filter(|(w, ..)| obraz(m, &ids[0], w).exists()).count();
        let w_wiadrze = || pliki.lock().unwrap().keys().filter(|n| n.contains(&ids[0])).count();
        zmien(&a, |s| s.opisz(&ids[0], "Opis", ""));
        zmien(&a, |s| s.usun(&ids, true));
        synchronizuj(&a, &wa).unwrap();
        synchronizuj(&b, &wb).unwrap();
        assert_eq!((stan::wczytaj(&b).unwrap().usuniete.len(), w_wiadrze(), wa.dane().unwrap().1.unwrap().format), (1, 2, 1));

        // Jedna osoba kasuje na zawsze, a druga w tym czasie przywraca i opisuje.
        zmien(&a, |s| s.skasuj(&ids));
        zmien(&b, |s| s.usun(&ids, false));
        zmien(&b, |s| s.opisz(&ids[0], "Inny", ""));
        synchronizuj(&b, &wb).unwrap();
        assert_eq!(kopie(&a), 2); // dopóki spis nie jest w wiadrze, kopie zostają
        synchronizuj(&a, &wa).unwrap();
        synchronizuj(&b, &wb).unwrap();
        // Ponowne dodanie folderu i nowy komputer też go nie przywracają.
        skanuj(&f, &a, Zgody::default()).unwrap();
        assert_eq!(kopie(&a), 0);
        synchronizuj(&a, &wa).unwrap();
        dolacz_do(&c, &wiadro(&adres)).unwrap();
        for m in [&a, &b, &c] {
            let s = stan::wczytaj(m).unwrap();
            assert_eq!(
                (s.zdjecia.len(), s.usuniete.len(), s.reczne.len(), s.skasowane.len(), kopie(m)),
                (2, 0, 0, 1, 0),
                "{}",
                m.display()
            );
        }
        assert_eq!((w_wiadrze(), wa.dane().unwrap().1.unwrap().format), (0, 2));

        // Przerwane sprzątanie kończy następna synchronizacja.
        fs::write(obraz(&b, &ids[0], "zdjecia"), "x").unwrap();
        pliki.lock().unwrap().insert(format!("zdjecia/{}.jpg", ids[0]), (1, vec![]));
        synchronizuj(&b, &wb).unwrap();
        assert_eq!((kopie(&b), w_wiadrze()), (0, 0));
        // Także na nowym komputerze, który tego zdjęcia nigdy nie miał, i razem z wersjami z historii.
        pliki.lock().unwrap().insert(format!("zdjecia/{}.jpg#5", ids[0]), (5, vec![]));
        pliki.lock().unwrap().insert(format!("miniatury/{}.jpg", ids[0]), (6, vec![]));
        dolacz_do(&t.p("d"), &wiadro(&adres)).unwrap();
        assert_eq!(w_wiadrze(), 0);
        // Drugi komputer wysłał kopię już po sprzątaniu i nie wrócił: usuwa ją każdy po ponownym uruchomieniu.
        pliki.lock().unwrap().insert(format!("zdjecia/{}.jpg", ids[0]), (7, vec![]));
        synchronizuj(&a, &wiadro(&adres)).unwrap();
        assert_eq!((w_wiadrze(), stan::wczytaj(&a).unwrap().zdjecia.len()), (0, 2));
        let reszta = pliki.lock().unwrap().keys().filter(|n| n.starts_with("zdjecia/")).count();
        assert_eq!(reszta, 2, "pozostałe zdjęcia zostają w wiadrze");

        // Zdjęcia z mapy, a nie z kosza, nie da się skasować od razu.
        let dwa = [id(&a, "A/2.png")];
        zmien(&a, |s| s.skasuj(&dwa));
        assert_eq!(stan::wczytaj(&a).unwrap().zdjecia.len(), 2);
    }

    #[test]
    fn zamazywanie_na_dwoch_komputerach() {
        let t = Proba::nowa("zamazywanie");
        let (adres, _) = serwer();
        let (f, a, b) = (t.p("f"), t.p("a"), t.p("b"));
        foto(&f.join("A/1.png"), 1, 400);
        foto(&f.join("A/2.png"), 2, 400);
        skanuj(&f, &a, Zgody::default()).unwrap();
        let (jeden, dwa) = (id(&a, "A/1.png"), id(&a, "A/2.png"));
        zmien(&a, |s| s.ustaw(&[jeden.clone(), dwa.clone()], Punkt::poprawny(52.0, 21.0)));
        let (wa, wb) = (wiadro(&adres), wiadro(&adres));
        dolacz_do(&a, &wa).unwrap();
        dolacz_do(&b, &wb).unwrap();
        let na_stronie = |m: &Path| {
            let mut v: Vec<String> =
                fs::read_dir(m.join("strona/zdjecia")).unwrap().map(|f| f.unwrap().file_name().into_string().unwrap()).collect();
            v.sort();
            v
        };
        let mut zwykle = vec![format!("{jeden}.jpg"), format!("{dwa}.jpg")];
        zwykle.sort();
        assert_eq!(na_stronie(&b), zwykle);

        // Włączone u jednej osoby: u drugiej zdjęcia znikają ze strony, dopóki nie są sprawdzone.
        let pole = |x| vec![Pole { x, y: 0, w: 3000, h: 3000 }];
        zmien(&a, |s| s.zamazuj = true);
        synchronizuj(&a, &wa).unwrap();
        synchronizuj(&b, &wb).unwrap();
        assert!(na_stronie(&b).is_empty());
        assert_eq!(wa.dane().unwrap().1.unwrap().format, 3);

        // Człowiek poprawia, a na drugim komputerze kończy się wykrywanie: poprawka zostaje, kto by nie był pierwszy.
        let popraw = |m: &Path, id: &str, dodaj: Vec<Pole>, usun: Vec<Pole>| {
            zmien(m, |s| {
                s.popraw_zamazanie(id, stan::Poprawka { dodaj, usun, ..Default::default() });
            })
        };
        popraw(&a, &jeden, pole(100), vec![]);
        zmien(&a, |s| s.wykryte(&dwa, vec![]));
        zmien(&b, |s| s.wykryte(&jeden, pole(5000)));
        popraw(&b, &dwa, pole(200), vec![]);
        synchronizuj(&a, &wa).unwrap();
        synchronizuj(&b, &wb).unwrap();
        synchronizuj(&a, &wa).unwrap();
        for m in [&a, &b] {
            let s = stan::wczytaj(m).unwrap();
            assert_eq!((s.pola(&jeden), s.pola(&dwa)), (Some(&pole(100)[..]), Some(&pole(200)[..])), "{}", m.display());
            strona::buduj(m, &s).unwrap();
            let mut nazwy = vec![format!("{}.jpg", s.obraz(&jeden).unwrap()), format!("{}.jpg", s.obraz(&dwa).unwrap())];
            nazwy.sort();
            assert_eq!(na_stronie(m), nazwy); // zwykłych kopii już nie ma
            let js = fs::read_to_string(m.join("strona/dane.js")).unwrap();
            assert!(js.contains(&s.obraz(&jeden).unwrap()) && !js.contains("pola") && !js.contains("tryb"));
            assert!(!fs::read_to_string(m.join("strona/mapa.kml")).unwrap().contains(&format!("{jeden}.jpg")));
        }

        // Ustawienie z jednego komputera i pola z drugiego, zmienione jednocześnie: zostaje jedno i drugie.
        zmien(&a, |s| {
            s.popraw_zamazanie(&jeden, stan::Poprawka { tryb: Some(stan::Tryb::Tak), ..Default::default() });
        });
        popraw(&b, &jeden, pole(300), pole(100));
        synchronizuj(&b, &wb).unwrap();
        synchronizuj(&a, &wa).unwrap();
        synchronizuj(&b, &wb).unwrap();
        for m in [&a, &b] {
            let z = &stan::wczytaj(m).unwrap().zamazane[&jeden];
            assert_eq!((z.tryb, z.pola.as_deref()), (stan::Tryb::Tak, Some(&pole(300)[..])));
        }

        // Obie osoby zaznaczyły coś naraz: zostaje jedno i drugie, bo inaczej czyjaś twarz trafiłaby na stronę.
        popraw(&a, &jeden, pole(400), vec![]);
        popraw(&b, &jeden, pole(500), pole(300));
        synchronizuj(&a, &wa).unwrap();
        synchronizuj(&b, &wb).unwrap();
        synchronizuj(&a, &wa).unwrap();
        for m in [&a, &b] {
            assert_eq!(stan::wczytaj(m).unwrap().pola(&jeden).unwrap(), [pole(400), pole(500)].concat());
        }

        // Usunięte na zawsze: znika też zamazana kopia i jej opis.
        zmien(&a, |s| s.usun(std::slice::from_ref(&jeden), true));
        zmien(&a, |s| s.skasuj(std::slice::from_ref(&jeden)));
        synchronizuj(&a, &wa).unwrap();
        synchronizuj(&b, &wb).unwrap();
        assert!(!stan::wczytaj(&b).unwrap().zamazane.contains_key(&jeden));
        assert_eq!(fs::read_dir(crate::zamaz::folder(&b, "zdjecia")).unwrap().count(), 1);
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
        fs::create_dir_all(t.p("f")).unwrap();
        // Tak jak skan: na Macu folder tymczasowy jest dowiązaniem.
        let (f, m) = (t.p("f").canonicalize().unwrap(), t.p("m"));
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
        // Zdjęcie z innego komputera pod tą samą ścieżką i czasem nie jest naszym ponownym eksportem.
        let mut obce = stan::wczytaj(&m).unwrap();
        obce.zdjecia[0].czas = Some("t".into());
        obce.zrodlo = None;
        assert_eq!(obce.doloz(&f, vec![nowy.clone()]), (1, 0));
        assert_eq!((obce.zdjecia.len(), obce.usuniete.len()), (4, 0));
        s.tutaj = s.zdjecia.iter().map(stan::Lokalny::wpis).collect();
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
        assert!(Dane { format: 4, ..d("ab") }.sprawdz().is_err());
        assert!(Dane { skasowane: ["../x".into()].into(), ..d("ab") }.sprawdz().is_err());
    }
}
