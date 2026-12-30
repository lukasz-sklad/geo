//! Firebase Hosting bez dodatkowych programów: nowa wersja strony, brakujące pliki, publikacja.
//! Opis: <https://firebase.google.com/docs/hosting/api-deploy>

use crate::dostep::Google;
use rayon::prelude::*;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};

pub const ADRES: &str = "https://firebasehosting.googleapis.com/v1beta1";

fn gzip(p: &Path) -> Result<Vec<u8>, String> {
    let blad = |e: std::io::Error| format!("{}: {e}", p.display());
    let mut g = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
    g.write_all(&fs::read(p).map_err(blad)?).and_then(|_| g.finish()).map_err(blad)
}

fn pliki(folder: &Path, przed: &str, lista: &mut Vec<(String, PathBuf)>) -> Result<(), String> {
    for p in fs::read_dir(folder).map_err(|e| format!("{}: {e}", folder.display()))? {
        let p = p.map_err(|e| e.to_string())?;
        let nazwa = p.file_name().to_string_lossy().into_owned();
        if p.path().is_dir() {
            pliki(&p.path(), &format!("{przed}/{nazwa}"), lista)?;
        } else if !nazwa.starts_with('.') && !nazwa.ends_with(".tmp") {
            lista.push((format!("{przed}/{nazwa}"), p.path()));
        }
    }
    Ok(())
}

fn api(g: &Google, metoda: &str, adres: &str, tresc: &Value) -> Result<Value, String> {
    let (kod, _, t) = g.zapytaj(metoda, adres, "application/json", tresc.to_string().as_bytes())?;
    if kod != 200 {
        let powod = serde_json::from_slice::<Value>(&t).ok().and_then(|o| Some(o["error"]["message"].as_str()?.to_string()));
        return Err(format!("Firebase odpowiedział błędem {kod}: {}", powod.unwrap_or_default()));
    }
    serde_json::from_slice(&t).map_err(|e| format!("nieznana odpowiedź Firebase ({e})"))
}

/// Wgrywa folder jako gotową wersję, której jeszcze nikt nie widzi. Zwraca jej nazwę dla `opublikuj`.
pub fn wgraj(g: &Google, api_adres: &str, strona: &str, folder: &Path, postep: &(dyn Fn(String) + Sync)) -> Result<String, String> {
    let mut lista = Vec::new();
    pliki(folder, "", &mut lista)?;
    postep(format!("Przygotowuję pliki: {}", lista.len()));
    let skroty = lista
        .into_par_iter()
        .map(|(n, p)| Ok((n, format!("{:x}", Sha256::digest(gzip(&p)?)), p)))
        .collect::<Result<Vec<(String, String, PathBuf)>, String>>()?;

    // Nazwy zdjęć zależą od treści, więc mogą długo zostać w przeglądarce; reszta ma być zawsze świeża.
    let naglowki = json!({ "config": { "headers": [
        { "glob": "**", "headers": { "Cache-Control": "no-cache" } },
        { "glob": "{miniatury,zdjecia}/*.jpg", "headers": { "Cache-Control": "public, max-age=604800" } },
    ]}});
    let wersja = api(g, "POST", &format!("{api_adres}/sites/{strona}/versions"), &naglowki)?;
    let wersja = wersja["name"].as_str().ok_or("Firebase nie podał nazwy wersji")?.to_string();

    // Firebase sam mówi, których plików jeszcze nie ma; jedno zapytanie mieści 1000.
    let po_skrocie: BTreeMap<&str, &PathBuf> = skroty.iter().map(|(_, s, p)| (s.as_str(), p)).collect();
    let mut brak: BTreeMap<String, String> = BTreeMap::new();
    for czesc in skroty.chunks(1000) {
        let spis: BTreeMap<&str, &str> = czesc.iter().map(|(n, s, _)| (n.as_str(), s.as_str())).collect();
        let o = api(g, "POST", &format!("{api_adres}/{wersja}:populateFiles"), &json!({ "files": spis }))?;
        for s in o["uploadRequiredHashes"].as_array().into_iter().flatten().filter_map(Value::as_str) {
            brak.insert(s.into(), o["uploadUrl"].as_str().ok_or("Firebase nie podał adresu wysyłania")?.into());
        }
    }
    let gotowe = AtomicUsize::new(0);
    brak.par_iter().try_for_each(|(skrot, adres)| {
        let plik = po_skrocie.get(skrot.as_str()).ok_or("Firebase prosi o nieznany plik")?;
        let (kod, ..) = g.zapytaj("POST", &format!("{adres}/{skrot}"), "application/octet-stream", &gzip(plik)?)?;
        if kod != 200 {
            return Err(format!("Firebase nie przyjął pliku {} (błąd {kod})", plik.display()));
        }
        postep(format!("Wysyłam pliki: {} z {}", gotowe.fetch_add(1, Ordering::Relaxed) + 1, brak.len()));
        Ok(())
    })?;
    api(g, "PATCH", &format!("{api_adres}/{wersja}?update_mask=status"), &json!({ "status": "FINALIZED" }))?;
    Ok(wersja)
}

pub fn opublikuj(g: &Google, api_adres: &str, strona: &str, wersja: &str) -> Result<(), String> {
    api(g, "POST", &format!("{api_adres}/sites/{strona}/releases?versionName={wersja}"), &json!({})).map(|_| ())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dostep::token_google;

    /// Prawdziwe wgranie bez publikacji, więc nikt nie widzi zmiany:
    /// `GEO_MAPA_PROBA=<folder> GEO_MAPA_STRONA=<projekt> cargo test -- --ignored wgranie`
    #[test]
    #[ignore = "wysyła pliki do Firebase"]
    fn wgranie_bez_publikacji() {
        let zm = |n| std::env::var(n).unwrap();
        let wersja =
            wgraj(&Google::nowe(token_google()), ADRES, &zm("GEO_MAPA_STRONA"), Path::new(&zm("GEO_MAPA_PROBA")), &|p| println!("{p}"));
        println!("wersja: {}", wersja.unwrap());
    }

    /// Publikuje wersję wgraną testem wyżej: `GEO_MAPA_WERSJA=sites/…/versions/…`
    #[test]
    #[ignore = "zmienia stronę w internecie"]
    fn publikacja_wgranej_wersji() {
        let zm = |n| std::env::var(n).unwrap();
        opublikuj(&Google::nowe(token_google()), ADRES, &zm("GEO_MAPA_STRONA"), &zm("GEO_MAPA_WERSJA")).unwrap();
    }

    #[test]
    fn wgranie_i_publikacja() {
        use std::sync::{Arc, Mutex};
        let f = std::env::temp_dir().join(format!("geo-mapa-hosting-{}", std::process::id()));
        fs::create_dir_all(f.join("zdjecia")).unwrap();
        for (n, t) in [("index.html", "nowe"), ("zdjecia/a.jpg", "znane"), ("smiec.tmp", "x"), (".ukryty", "x")] {
            fs::write(f.join(n), t).unwrap();
        }
        let s = Arc::new(tiny_http::Server::http("127.0.0.1:0").unwrap());
        let adres = format!("http://{}", s.server_addr());
        let dziennik = Arc::new(Mutex::new(Vec::new()));
        let nowy = format!("{:x}", Sha256::digest(gzip(&f.join("index.html")).unwrap()));
        let (a, d, brakuje) = (adres.clone(), Arc::clone(&dziennik), nowy.clone());
        std::thread::spawn(move || {
            for mut r in s.incoming_requests() {
                let mut t = Vec::new();
                r.as_reader().read_to_end(&mut t).unwrap();
                d.lock().unwrap().push((format!("{} {}", r.method(), r.url()), t));
                let o = if r.url().ends_with(":populateFiles") {
                    json!({ "uploadRequiredHashes": [brakuje], "uploadUrl": format!("{a}/upload") })
                } else {
                    json!({ "name": "sites/geo-test/versions/v1" })
                };
                let _ = r.respond(tiny_http::Response::from_string(o.to_string()));
            }
        });
        let g = Google::nowe(Box::new(|_| Ok("t".into())));
        let w = wgraj(&g, &adres, "geo-test", &f, &|_| ()).unwrap();
        assert!(!dziennik.lock().unwrap().iter().any(|(z, _)| z.contains("releases")), "samo wgranie nic nie publikuje");
        opublikuj(&g, &adres, "geo-test", &w).unwrap();
        let d = dziennik.lock().unwrap();
        let zapytania: Vec<&str> = d.iter().map(|(z, _)| z.as_str()).collect();
        assert_eq!(
            zapytania,
            [
                "POST /sites/geo-test/versions",
                "POST /sites/geo-test/versions/v1:populateFiles",
                &format!("POST /upload/{nowy}"),
                "PATCH /sites/geo-test/versions/v1?update_mask=status",
                "POST /sites/geo-test/releases?versionName=sites/geo-test/versions/v1",
            ]
        );
        let spis: Value = serde_json::from_slice(&d[1].1).unwrap();
        assert_eq!(spis["files"].as_object().unwrap().keys().collect::<Vec<_>>(), ["/index.html", "/zdjecia/a.jpg"]);
        fs::remove_dir_all(f).unwrap();
    }
}
