//! Edytor pozycji: strona mapy z zapisem, dostępna tylko z tego komputera.

use crate::stan::{self, Punkt, Stan};
use crate::strona;
use serde::Deserialize;
use std::fs;
use std::io::Read;
use std::path::Path;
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

type Odpowiedz = (u16, &'static str, Vec<u8>);

pub fn edytuj(mapa: &Path, port: u16, przegladarka: bool) -> Result<(), String> {
    stan::wczytaj(mapa)?;
    let serwer =
        Server::http(("127.0.0.1", port)).map_err(|e| format!("port {port}: {e} – zamknij poprzedni edytor i spróbuj ponownie"))?;
    println!("Edytor: http://localhost:{port}/   (koniec: Ctrl+C)");
    if przegladarka {
        // Port już nasłuchuje. Gdy przeglądarka się nie otworzy, adres jest wypisany wyżej.
        let otworz = if cfg!(target_os = "macos") { "open" } else { "xdg-open" };
        let _ = std::process::Command::new(otworz).arg(format!("http://localhost:{port}/")).spawn();
    }
    for mut r in serwer.incoming_requests() {
        let (kod, typ, tresc) = obsluz(mapa, port, &mut r).unwrap_or_else(|e| {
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
    Ok(())
}

fn naglowek<'a>(r: &'a Request, n: &'static str) -> Option<&'a str> {
    r.headers().iter().find(|h| h.field.equiv(n)).map(|h| h.value.as_str())
}

/// Stan czytany za każdym razem, bo w międzyczasie mógł go zmienić `skanuj`.
fn zmien(mapa: &Path, ids: &[String], zmiana: impl FnOnce(&mut Stan)) -> Result<Odpowiedz, String> {
    let _blokada = stan::zablokuj(mapa)?;
    let mut s = stan::wczytaj(mapa)?;
    if !ids.iter().all(|id| s.zdjecia.iter().any(|x| &x.id == id)) {
        return Ok((409, "text/plain; charset=utf-8", "Zdjęcia zmieniły się od otwarcia edytora".into()));
    }
    zmiana(&mut s);
    stan::zapisz(mapa, &s)?;
    // Zmiana jest już zapisana, więc błąd strony zgłaszamy osobno.
    let blad = strona::buduj(mapa, &s).err();
    Ok((200, "application/json", serde_json::json!({ "bladStrony": blad }).to_string().into_bytes()))
}

fn obsluz(mapa: &Path, port: u16, r: &mut Request) -> Result<Odpowiedz, String> {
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
        (Method::Post, adres @ ("/api/pozycje" | "/api/opis")) => {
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
                return zmien(mapa, std::slice::from_ref(&o.id), |s| s.opisz(&o.id, &o.nazwa, &o.tekst));
            }
            let Ok(z) = serde_json::from_slice::<Zmiana>(&t) else { return tekst(400, "Złe dane") };
            let punkt = match (z.lat, z.lng) {
                (None, None) => None,
                (Some(a), Some(b)) if Punkt::poprawny(a, b).is_some() => Punkt::poprawny(a, b),
                _ => return tekst(400, "Złe współrzędne"),
            };
            zmien(mapa, &z.ids, |s| s.ustaw(&z.ids, punkt))
        }
        (Method::Get, "/dane.js") => {
            let js = strona::dane_js(&stan::wczytaj(mapa)?, &stan::ustawienia(mapa)?, true);
            Ok((200, "text/javascript; charset=utf-8", js.into_bytes()))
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
