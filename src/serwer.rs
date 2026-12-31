//! Edytor pozycji: strona mapy z zapisem, dostępna tylko z tego komputera.

use crate::stan::{self, Pole, Poprawka, Punkt, Stan};
use crate::{strona, wspolna, wysylka, zamaz};
use serde::Deserialize;
use std::fs;
use std::io::Read;
use std::path::Path;
use std::sync::atomic::Ordering;
use std::sync::mpsc::{channel, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tiny_http::{Header, Method, Request, Response, Server};

const MAKS_TRESC: u64 = 1024 * 1024;

#[derive(Deserialize)]
struct Zmiana {
    ids: Vec<String>,
    lat: Option<f64>,
    lng: Option<f64>,
}

#[derive(Deserialize)]
struct Opis {
    id: String,
    nazwa: String,
    tekst: String,
}

#[derive(Deserialize)]
struct Usun {
    ids: Vec<String>,
    /// `false` przywraca.
    usun: bool,
}

#[derive(Deserialize)]
struct Skasuj {
    ids: Vec<String>,
}

#[derive(Deserialize)]
struct Zamaz {
    id: String,
    #[serde(flatten)]
    poprawka: Poprawka,
}

#[derive(Deserialize)]
struct Zamazuj {
    wszystkie: bool,
}

/// Wśród których zdjęć muszą być zmieniane.
#[derive(PartialEq)]
enum Gdzie {
    Mapa,
    MapaIKosz,
    Kosz,
}

/// Wynik ostatniej synchronizacji, pokazywany w edytorze.
#[derive(Default, Clone)]
struct Synchro {
    blad: Option<String>,
    wysylka: Wysylka,
}

#[derive(Default, Clone, serde::Serialize)]
struct Wysylka {
    trwa: bool,
    napis: String,
}

#[derive(Deserialize)]
struct Zgoda {
    znak: String,
}

/// W tle, bo pierwsze wysłanie wielu zdjęć trwa minutami, a edytor ma dalej działać.
fn wyslij_strone(e: &Edytor, znak: String) -> Result<Odpowiedz, String> {
    let ustaw = |synchro: &Mutex<Synchro>, trwa, napis| {
        synchro.lock().unwrap_or_else(|e| e.into_inner()).wysylka = Wysylka { trwa, napis };
    };
    {
        let mut s = e.synchro.lock().map_err(|e| e.to_string())?;
        if s.wysylka.trwa {
            return Ok((409, "text/plain; charset=utf-8", "Strona jest już wysyłana".into()));
        }
        s.wysylka = Wysylka { trwa: true, napis: "Zaczynam wysyłać…".into() };
    }
    let (mapa, synchro) = (e.mapa.to_path_buf(), Arc::clone(&e.synchro));
    std::thread::spawn(move || {
        let napis = match wysylka::wyslij_gotowa(&mapa, &znak, &|p| ustaw(&synchro, true, p)) {
            Ok(true) => "Strona wysłana. Klient widzi już nową wersję.".into(),
            Ok(false) => "Mapa zmieniła się w międzyczasie. Nic nie wysłano, kliknij jeszcze raz.".into(),
            Err(e) => format!("Nie wysłano: {e}"),
        };
        println!("{napis}");
        ustaw(&synchro, false, napis);
    });
    Ok((200, "application/json", b"{}".to_vec()))
}

struct Edytor<'a> {
    mapa: &'a Path,
    port: u16,
    synchro: Arc<Mutex<Synchro>>,
    /// Budzi synchronizację po zapisie. `None`: mapa tylko na tym komputerze.
    budzik: Option<Sender<()>>,
    blad_zamazywania: Arc<Mutex<Option<String>>>,
}

/// W tle sprawdza zdjęcia, które mają być zamazane: nowe z tego komputera i dodane przez drugą osobę.
fn uruchom_zamazywanie(mapa: &Path) -> Arc<Mutex<Option<String>>> {
    let blad = Arc::new(Mutex::new(None));
    let (mapa, wynik) = (mapa.to_path_buf(), Arc::clone(&blad));
    std::thread::spawn(move || {
        let mut znany = None;
        loop {
            let zmieniony = fs::metadata(mapa.join("stan.json")).and_then(|m| m.modified()).ok();
            if zmieniony != znany {
                let b = zamaz::wykryj_brakujace(&mapa).err();
                if let Some(b) = &b {
                    eprintln!("Zamazywanie: {b}");
                }
                *wynik.lock().unwrap_or_else(|e| e.into_inner()) = b;
                // Własny zapis nie budzi ponownie; cudzy w trakcie wykrywania obejrzy następny obrót.
                znany = zmieniony;
            }
            std::thread::sleep(Duration::from_secs(2));
        }
    });
    blad
}

/// Od razu, potem po każdym zapisie i co 20 s, żeby zobaczyć zmiany drugiej osoby.
fn uruchom_synchronizacje(mapa: &Path, synchro: Arc<Mutex<Synchro>>) -> Result<Sender<()>, String> {
    let (budzik, sygnal) = channel();
    let (mapa, wiadro) = (mapa.to_path_buf(), wspolna::wiadro(mapa)?);
    println!("Łączę ze wspólną mapą…");
    let raz = move || {
        let w = wspolna::synchronizuj(&mapa, &wiadro);
        let mut s = synchro.lock().unwrap_or_else(|e| e.into_inner());
        let blad = w.err();
        if blad != s.blad {
            println!("{}", blad.as_ref().map_or("Wspólna mapa: połączono.".into(), |b| format!("Wspólna mapa: {b}")));
        }
        s.blad = blad;
    };
    raz();
    std::thread::spawn(move || loop {
        match sygnal.recv_timeout(Duration::from_secs(20)) {
            // Chwila na kolejne kliknięcia, żeby nie wysyłać każdego osobno.
            Ok(()) => while sygnal.recv_timeout(Duration::from_millis(1500)).is_ok() {},
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => return,
        }
        raz();
    });
    Ok(budzik)
}

type Odpowiedz = (u16, &'static str, Vec<u8>);

pub fn edytuj(mapa: &Path, port: u16, przegladarka: bool) -> Result<(), String> {
    {
        let _blokada = stan::zablokuj(mapa)?;
        crate::skan::posprzataj(mapa, &stan::wczytaj(mapa)?)?;
    }
    let serwer =
        Server::http(("127.0.0.1", port)).map_err(|e| format!("port {port}: {e} – zamknij poprzedni edytor i spróbuj ponownie"))?;
    let synchro = Arc::default();
    let budzik = wspolna::jest(mapa).then(|| uruchom_synchronizacje(mapa, Arc::clone(&synchro))).transpose()?;
    let edytor = Edytor { mapa, port, synchro, budzik, blad_zamazywania: uruchom_zamazywanie(mapa) };
    println!("Edytor: http://localhost:{port}/   (koniec: Ctrl+C)");
    if przegladarka {
        // Port już nasłuchuje. Gdy przeglądarka się nie otworzy, adres jest wypisany wyżej.
        let otworz = if cfg!(target_os = "macos") { "open" } else { "xdg-open" };
        let _ = std::process::Command::new(otworz).arg(format!("http://localhost:{port}/")).spawn();
    }
    let edytor = &edytor;
    std::thread::scope(|watki| {
        for r in serwer.incoming_requests() {
            // Przygotowanie strony czeka na internet, a szukanie twarzy trwa, a w tym czasie opisy i pozycje mają się dalej zapisywać.
            if ["/api/przygotuj", "/api/zamaz"].contains(&r.url()) {
                watki.spawn(move || odpowiedz(edytor, r));
            } else {
                odpowiedz(edytor, r);
            }
        }
    });
    Ok(())
}

fn odpowiedz(e: &Edytor, mut r: Request) {
    let (kod, typ, tresc) = obsluz(e, &mut r).unwrap_or_else(|e| {
        eprintln!("Błąd: {e}");
        (500, "text/plain; charset=utf-8", e.into_bytes())
    });
    let mut odp = Response::from_data(tresc).with_status_code(kod);
    for (n, w) in [
        ("Content-Type", typ),
        ("Cache-Control", "no-store"),
        ("X-Content-Type-Options", "nosniff"),
        ("Cross-Origin-Resource-Policy", "same-origin"),
    ] {
        odp.add_header(Header::from_bytes(n, w).expect("stały nagłówek"));
    }
    let _ = r.respond(odp);
}

fn naglowek<'a>(r: &'a Request, n: &'static str) -> Option<&'a str> {
    r.headers().iter().find(|h| h.field.equiv(n)).map(|h| h.value.as_str())
}

/// Stan czytany za każdym razem, bo w międzyczasie mógł go zmienić `skanuj`.
fn zmien(e: &Edytor, ids: &[String], gdzie: Gdzie, zmiana: impl FnOnce(&mut Stan)) -> Result<Odpowiedz, String> {
    let mapa = e.mapa;
    let _blokada = stan::zablokuj(mapa)?;
    let mut s = wspolna::stan_do_zmiany(mapa)?;
    // Zdjęcie usunięte na drugim komputerze da się tylko przywrócić; opis albo pozycja przepadłyby bez śladu.
    let zdjecia = if gdzie == Gdzie::Kosz { &[] } else { &s.zdjecia[..] };
    let usuniete = if gdzie == Gdzie::Mapa { &[] } else { &s.usuniete[..] };
    if !ids.iter().all(|id| zdjecia.iter().chain(usuniete).any(|x| &x.id == id)) {
        return Ok((409, "text/plain; charset=utf-8", "Zdjęcia zmieniły się od otwarcia edytora".into()));
    }
    zmiana(&mut s);
    stan::zapisz(mapa, &s)?;
    // Zmiana jest już zapisana, więc błąd strony zgłaszamy osobno.
    let blad = strona::buduj(mapa, &s).err();
    if let Some(b) = &e.budzik {
        let _ = b.send(());
    }
    Ok((200, "application/json", serde_json::json!({ "bladStrony": blad }).to_string().into_bytes()))
}

fn obsluz(e: &Edytor, r: &mut Request) -> Result<Odpowiedz, String> {
    let (mapa, port) = (e.mapa, e.port);
    let tekst = |kod, t: &str| Ok((kod, "text/plain; charset=utf-8", t.as_bytes().to_vec()));
    // Host i Origin: obca strona otwarta w przeglądarce nie odczyta ani nie zmieni mapy.
    let swoje = [format!("localhost:{port}"), format!("127.0.0.1:{port}")];
    if !naglowek(r, "Host").is_some_and(|h| swoje.iter().any(|s| s == h)) {
        return tekst(403, "Zły adres");
    }
    // `Host` nie wystarczy: obca strona może dołączyć dane.js jako <script>. Zwykłe wejście z linku jest dozwolone.
    let obca = naglowek(r, "Sec-Fetch-Site").is_some_and(|s| s != "same-origin" && s != "none");
    if obca && naglowek(r, "Sec-Fetch-Mode") != Some("navigate") {
        return tekst(403, "Obca strona");
    }
    let sciezka = r.url().split('?').next().unwrap_or("/").to_string();
    match (r.method(), sciezka.as_str()) {
        (
            Method::Post,
            adres @ ("/api/pozycje" | "/api/opis" | "/api/usun" | "/api/skasuj" | "/api/zamaz" | "/api/zamazuj" | "/api/przygotuj"
            | "/api/wyslij"),
        ) => {
            if !naglowek(r, "Origin").is_some_and(|o| swoje.iter().any(|s| o == format!("http://{s}"))) {
                return tekst(403, "Obca strona");
            }
            let mut t = Vec::new();
            r.as_reader().take(MAKS_TRESC + 1).read_to_end(&mut t).map_err(|e| e.to_string())?;
            if t.len() as u64 > MAKS_TRESC {
                return tekst(413, "Za dużo danych");
            }
            if adres == "/api/opis" {
                let Ok(o) = serde_json::from_slice::<Opis>(&t) else { return tekst(400, "Złe dane") };
                if o.nazwa.chars().count() > 120 || o.tekst.chars().count() > 2000 {
                    return tekst(400, "Za długa nazwa albo tekst");
                }
                return zmien(e, std::slice::from_ref(&o.id), Gdzie::Mapa, |s| s.opisz(&o.id, &o.nazwa, &o.tekst));
            }
            if adres == "/api/przygotuj" {
                return Ok((200, "application/json", serde_json::to_vec(&wysylka::przygotuj(mapa)?).map_err(|e| e.to_string())?));
            }
            if adres == "/api/wyslij" {
                let Ok(z) = serde_json::from_slice::<Zgoda>(&t) else { return tekst(400, "Złe dane") };
                return wyslij_strone(e, z.znak);
            }
            if adres == "/api/usun" {
                let Ok(u) = serde_json::from_slice::<Usun>(&t) else { return tekst(400, "Złe dane") };
                return zmien(e, &u.ids, Gdzie::MapaIKosz, |s| s.usun(&u.ids, u.usun));
            }
            if adres == "/api/zamazuj" {
                let Ok(z) = serde_json::from_slice::<Zamazuj>(&t) else { return tekst(400, "Złe dane") };
                return zmien(e, &[], Gdzie::Mapa, |s| s.zamazuj = z.wszystkie);
            }
            if adres == "/api/zamaz" {
                let Ok(Zamaz { id, poprawka: mut p }) = serde_json::from_slice(&t) else { return tekst(400, "Złe dane") };
                if p.dodaj.len() > 300 || p.usun.len() > 300 || !p.dodaj.iter().chain(&p.usun).all(Pole::poprawne) {
                    return tekst(400, "Złe pola");
                }
                let s = stan::wczytaj(mapa)?;
                if !s.zdjecia.iter().any(|z| z.id == id) {
                    return tekst(409, "Zdjęcia zmieniły się od otwarcia edytora");
                }
                let pola = s.zamazane.get(&id).and_then(|z| z.pola.as_ref());
                if pola.map_or(0, Vec::len) + p.dodaj.len() > 300 {
                    return tekst(400, "Za dużo zaznaczonych miejsc na jednym zdjęciu");
                }
                // Przed blokadą, bo trwa.
                if p.szukaj || p.zmienia_pola() && pola.is_none() {
                    p.wykryte = Some(zamaz::wykryj(mapa, &id)?);
                }
                let mut po = serde_json::Value::Null;
                let o = zmien(e, std::slice::from_ref(&id), Gdzie::Mapa, |s| {
                    let znalezione = s.popraw_zamazanie(&id, p);
                    let zam = &s.zamazane[&id];
                    po = serde_json::json!({ "obraz": s.obraz(&id).filter(|o| *o != id), "czeka": s.obraz(&id).is_none(), "tryb": zam.tryb, "pola": zam.pola, "znalezione": znalezione });
                })?;
                if o.0 != 200 {
                    return Ok(o);
                }
                let blad: serde_json::Value = serde_json::from_slice(&o.2).map_err(|e| e.to_string())?;
                po["bladStrony"] = blad["bladStrony"].clone();
                return Ok((200, "application/json", po.to_string().into_bytes()));
            }
            if adres == "/api/skasuj" {
                let Ok(k) = serde_json::from_slice::<Skasuj>(&t) else { return tekst(400, "Złe dane") };
                let o = zmien(e, &k.ids, Gdzie::Kosz, |s| s.skasuj(&k.ids))?;
                // Kopie ze wspólnej mapy kasuje synchronizacja, bo najpierw muszą zniknąć ze spisu w internecie.
                if o.0 == 200 {
                    crate::skan::posprzataj(mapa, &stan::wczytaj(mapa)?)?;
                }
                return Ok(o);
            }
            let Ok(z) = serde_json::from_slice::<Zmiana>(&t) else { return tekst(400, "Złe dane") };
            let punkt = match (z.lat, z.lng) {
                (None, None) => None,
                (Some(a), Some(b)) if Punkt::poprawny(a, b).is_some() => Punkt::poprawny(a, b),
                _ => return tekst(400, "Złe współrzędne"),
            };
            zmien(e, &z.ids, Gdzie::Mapa, |s| s.ustaw(&z.ids, punkt))
        }
        (Method::Get, "/dane.js") => {
            // Numer zmian przed danymi: zmiana w trakcie da najwyżej zbędne odświeżenie, a nie przeoczenie.
            let zmiany = wspolna::ZMIANY.load(Ordering::Relaxed);
            let mut js = strona::dane_js(&stan::wczytaj(mapa)?, &stan::ustawienia(mapa)?, true);
            if e.budzik.is_some() {
                js += &format!("window.DANE.zmiany = {zmiany};\n");
            }
            Ok((200, "text/javascript; charset=utf-8", js.into_bytes()))
        }
        (Method::Get, "/api/zamazywanie") => {
            let blad = e.blad_zamazywania.lock().map_err(|e| e.to_string())?.clone();
            let o = serde_json::json!({ "zostalo": stan::wczytaj(mapa)?.do_sprawdzenia().len(), "blad": blad });
            Ok((200, "application/json", o.to_string().into_bytes()))
        }
        (Method::Get, "/api/synchro") => {
            let s = e.synchro.lock().map_err(|e| e.to_string())?.clone();
            // Strona porównuje numer zmian z tym, z którym się wczytała.
            let zmiany = wspolna::ZMIANY.load(Ordering::Relaxed);
            let o = serde_json::json!({ "blad": s.blad, "wysylka": s.wysylka, "zmiany": zmiany });
            Ok((200, "application/json", o.to_string().into_bytes()))
        }
        (Method::Get, s) => {
            let s = if s == "/" { "index.html" } else { &s[1..] };
            if let Some((_, typ, t)) = strona::PLIKI.iter().find(|p| p.0 == s) {
                return Ok((200, typ, t.as_bytes().to_vec()));
            }
            for (n, typ) in [("punkty.csv", "text/csv; charset=utf-8"), ("mapa.kml", "application/vnd.google-earth.kml+xml")] {
                if s == n {
                    return Ok((200, typ, fs::read(mapa.join("strona").join(n)).map_err(|e| format!("{n}: {e}"))?));
                }
            }
            if let Some((w, n)) = s.strip_prefix("zamazane/").and_then(|s| s.split_once('/')) {
                let nazwa = n.strip_suffix(".jpg").filter(|n| n.bytes().all(|b| b.is_ascii_hexdigit() || b == b'-'));
                let (Some(n), true) = (nazwa, crate::skan::WERSJE.iter().any(|x| x.0 == w)) else {
                    return tekst(404, "Nie ma takiej strony");
                };
                return match fs::read(zamaz::folder(mapa, w).join(format!("{n}.jpg"))) {
                    Ok(t) => Ok((200, "image/jpeg", t)),
                    Err(_) => tekst(404, "Nie ma takiego zdjęcia"),
                };
            }
            let id = s.split_once('/').filter(|(f, _)| crate::skan::WERSJE.iter().any(|w| w.0 == *f));
            match id.and_then(|(f, n)| Some((f, n.strip_suffix(".jpg")?))) {
                Some((f, id)) if !id.is_empty() && id.bytes().all(|b| b.is_ascii_hexdigit()) => {
                    match fs::read(mapa.join("obrazy").join(f).join(format!("{id}.jpg"))) {
                        Ok(t) => Ok((200, "image/jpeg", t)),
                        Err(_) => tekst(404, "Nie ma takiego zdjęcia"),
                    }
                }
                _ => tekst(404, "Nie ma takiej strony"),
            }
        }
        _ => tekst(405, "Niedozwolone"),
    }
}
