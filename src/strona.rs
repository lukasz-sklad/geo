//! Gotowa strona (`strona/`) oraz pliki CSV i KML (`eksport/`).

use crate::skan::WERSJE;
use crate::stan::{self, Pole, Punkt, Stan, Ustawienia, Zdjecie};
use crate::zamaz;
use rayon::prelude::*;
use serde_json::json;
use std::collections::{BTreeSet, HashSet};
use std::fs;
use std::path::Path;

pub const PLIKI: [(&str, &str, &str); 5] = [
    ("index.html", "text/html; charset=utf-8", include_str!("../strona/index.html")),
    ("mapa.css", "text/css; charset=utf-8", include_str!("../strona/mapa.css")),
    ("mapa.js", "text/javascript; charset=utf-8", include_str!("../strona/mapa.js")),
    ("markerclusterer.js", "text/javascript; charset=utf-8", include_str!("../strona/markerclusterer.js")),
    ("markerclusterer.LICENSE", "text/plain; charset=utf-8", include_str!("../strona/markerclusterer.LICENSE")),
];

/// Dane jako skrypt, a nie JSON, żeby stronę dało się otworzyć także z dysku.
/// Publicznie idą tylko zdjęcia z pozycją.
pub fn dane_js(s: &Stan, u: &Ustawienia, edycja: bool) -> String {
    let zdjecia: Vec<_> = s
        .zdjecia
        .iter()
        .map(|z| (z, s.pozycja(z)))
        .filter(|(z, p)| edycja || (p.is_some() && s.obraz(&z.id).is_some()))
        .map(|(z, p)| {
            let mut d = json!({
                "id": z.id, "nazwa": s.nazwa(z), "tekst": s.tekst(z), "kat": z.kategoria, "pod": z.podkategoria, "czas": z.czas,
                "lat": p.map(|p| p.lat), "lng": p.map(|p| p.lng),
            });
            let obraz = s.obraz(&z.id);
            if edycja {
                d["czeka"] = obraz.is_none().into();
                let zam = s.zamazane.get(&z.id);
                d["tryb"] = json!(zam.map(|z| z.tryb).unwrap_or_default());
                d["pola"] = json!(zam.and_then(|z| z.pola.as_ref()));
                d["reczna"] = s.reczna(z).is_some().into();
                d["plik"] = z.nazwa().into();
                d["sciezka"] = z.sciezka.as_str().into();
            }
            if let Some(o) = obraz.filter(|o| *o != z.id) {
                d["obraz"] = o.into();
            }
            d
        })
        .collect();
    let mut dane = json!({
        "tytul": u.tytul, "klucz": u.klucz_google, "edycja": edycja, "kolory": s.kolory, "zdjecia": zdjecia,
    });
    if edycja {
        dane["wersja"] = crate::WERSJA.into();
        dane["zamazuj"] = s.zamazuj.into();
        dane["usuniete"] =
            s.usuniete.iter().map(|z| json!({ "id": z.id, "nazwa": z.sciezka, "kat": z.kategoria, "pod": z.podkategoria })).collect();
        dane["powtorki"] = json!(s.powtorki());
    }
    format!("window.DANE = {dane};\n")
}

/// Zamazane kopie dla strony i podglądu w edytorze. Zbędne znikają, brakujące powstają, np. po synchronizacji.
fn zamazane_kopie(mapa: &Path, s: &Stan) -> Result<(), String> {
    let kopie: Vec<(&str, String, &[Pole])> = s
        .zdjecia
        .iter()
        .filter_map(|z| {
            let pola = s.zamazane.get(&z.id)?.pola.as_deref()?; // także przy wyłączonym zamazywaniu, żeby włączenie było szybkie
            Some((z.id.as_str(), Stan::nazwa_zamazanego(&z.id, pola)?, pola))
        })
        .collect();
    let nazwy: HashSet<&str> = kopie.iter().map(|k| k.1.as_str()).collect();
    for (w, ..) in WERSJE {
        for f in pliki(&zamaz::folder(mapa, w))? {
            let nazwa = f.file_name().to_string_lossy().into_owned();
            if nazwa.strip_suffix(".jpg").is_some_and(|n| !nazwy.contains(n)) {
                fs::remove_file(f.path()).map_err(|e| format!("{}: {e}", f.path().display()))?;
            }
        }
    }
    kopie.par_iter().try_for_each(|(id, nazwa, pola)| zamaz::przygotuj_kopie(mapa, id, nazwa, pola))
}

/// Pliki folderu, którego może jeszcze nie być. Inny błąd nie może ukryć, że kopie zostały.
fn pliki(folder: &Path) -> Result<Vec<fs::DirEntry>, String> {
    let blad = |e| format!("{}: {e}", folder.display());
    match fs::read_dir(folder) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Vec::new()),
        r => r.map_err(blad)?.map(|f| f.map_err(blad)).collect(),
    }
}

/// Kasuje ze strony i z zamazanych kopie zdjęć usuniętych na zawsze, gdy budowanie strony nie doszło do końca.
pub fn usun_kopie(mapa: &Path, skasowane: &BTreeSet<String>) -> Result<(), String> {
    if skasowane.is_empty() {
        return Ok(());
    }
    for folder in WERSJE.iter().flat_map(|(w, ..)| [zamaz::folder(mapa, w), mapa.join("strona").join(w)]) {
        for f in pliki(&folder)? {
            let nazwa = f.file_name().to_string_lossy().into_owned();
            if nazwa.split(['-', '.']).next().is_some_and(|id| skasowane.contains(id)) {
                fs::remove_file(f.path()).map_err(|e| format!("{}: {e}", f.path().display()))?;
            }
        }
    }
    Ok(())
}

pub fn buduj(mapa: &Path, s: &Stan) -> Result<(), String> {
    let u = stan::ustawienia(mapa)?;
    let cel = mapa.join("strona");
    // Zdjęcie, które ma być zamazane, a nie było jeszcze sprawdzone, nie może trafić na stronę.
    let na_mapie: Vec<(&Zdjecie, Punkt)> =
        s.zdjecia.iter().filter(|z| s.obraz(&z.id).is_some()).filter_map(|z| Some((z, s.pozycja(z)?))).collect();
    let nazwy: HashSet<String> = na_mapie.iter().filter_map(|(z, _)| Some(format!("{}.jpg", s.obraz(&z.id)?))).collect();
    zamazane_kopie(mapa, s)?;

    for (w, ..) in WERSJE {
        let folder = cel.join(w);
        fs::create_dir_all(&folder).map_err(|e| format!("{}: {e}", folder.display()))?;
        // Zdjęcie usunięte z mapy ma zniknąć także ze strony.
        for f in fs::read_dir(&folder).map_err(|e| e.to_string())?.flatten() {
            if !nazwy.contains(&*f.file_name().to_string_lossy()) {
                fs::remove_file(f.path()).map_err(|e| format!("{}: {e}", f.path().display()))?;
            }
        }
        for n in &nazwy {
            let zrodlo = if n.contains('-') { zamaz::folder(mapa, w) } else { mapa.join("obrazy").join(w) };
            let (z, na) = (zrodlo.join(n), folder.join(n));
            if !na.exists() && fs::hard_link(&z, &na).is_err() {
                fs::copy(&z, &na).map_err(|e| format!("{}: {e}", z.display()))?;
            }
        }
    }
    for (nazwa, _, tresc) in PLIKI {
        stan::zapisz_plik(&cel.join(nazwa), tresc.as_bytes())?;
    }
    stan::zapisz_plik(&cel.join("dane.js"), dane_js(s, &u, false).as_bytes())?;

    let eksport = mapa.join("eksport");
    fs::create_dir_all(&eksport).map_err(|e| e.to_string())?;
    for (nazwa, tresc) in [("punkty.csv", csv(&na_mapie, &u, s)), ("mapa.kml", kml(&na_mapie, &u, s))] {
        stan::zapisz_plik(&eksport.join(nazwa), tresc.as_bytes())?;
        stan::zapisz_plik(&cel.join(nazwa), tresc.as_bytes())?; // do pobrania ze strony
    }
    let bez: String = s.zdjecia.iter().filter(|z| s.pozycja(z).is_none()).map(|z| format!("{}\n", pole(&z.sciezka))).collect();
    stan::zapisz_plik(&eksport.join("bez_pozycji.csv"), format!("\u{feff}Plik\n{bez}").as_bytes())
}

fn adres(u: &Ustawienia, w: &str, s: &Stan, z: &Zdjecie) -> String {
    let Some(obraz) = s.obraz(&z.id) else { return String::new() };
    match (u.adres_strony.trim_end_matches('/'), u.projekt_firebase.as_str()) {
        ("", "") => String::new(),
        ("", projekt) => format!("https://{projekt}.web.app/{w}/{obraz}.jpg"),
        (a, _) => format!("{a}/{w}/{obraz}.jpg"),
    }
}

fn pole(t: &str) -> String {
    // Arkusz potraktowałby taki tekst jak formułę; apostrof każe mu zostawić go tekstem.
    let formula = if t.starts_with(['=', '+', '-', '@', '\t', '\r']) { "'" } else { "" };
    format!("\"{formula}{}\"", t.replace('"', "\"\""))
}

/// Układ dla polskiego Excela: średniki, przecinek w liczbach i znacznik UTF-8, bez którego psują się polskie litery.
fn csv(z: &[(&Zdjecie, Punkt)], u: &Ustawienia, s: &Stan) -> String {
    let liczba = |x: f64| format!("{x:.6}").replace('.', ",");
    let mut t = String::from("\u{feff}Nazwa;Tekst;Kategoria;Podkategoria;Szerokość;Długość;Data;Zdjęcie\r\n");
    for (z, p) in z {
        t += &format!(
            "{};{};{};{};{};{};{};{}\r\n",
            pole(s.nazwa(z)),
            pole(s.tekst(z)),
            pole(&z.kategoria),
            pole(&z.podkategoria),
            liczba(p.lat),
            liczba(p.lng),
            // EXIF zapisuje datę jako 2022:12:09, a arkusz rozpoznaje 2022-12-09.
            pole(&z.czas.as_deref().unwrap_or("").replacen(':', "-", 2)),
            pole(&adres(u, "zdjecia", s, z)),
        );
    }
    t
}

fn xml(t: &str) -> String {
    // XML 1.0 nie dopuszcza tych znaków w żadnej postaci, a jeden psuje cały plik.
    let t = t.replace(|c: char| (c < ' ' && !matches!(c, '\t' | '\n' | '\r')) || matches!(c, '\u{fffe}' | '\u{ffff}'), " ");
    t.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
}

fn kml(lista: &[(&Zdjecie, Punkt)], u: &Ustawienia, s: &Stan) -> String {
    let mut t = format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<kml xmlns=\"http://www.opengis.net/kml/2.2\"><Document><name>{}</name>\n",
        xml(&u.tytul)
    );
    let grupy: Vec<&String> = s.kolory.keys().collect();
    for (i, g) in grupy.iter().enumerate() {
        // KML zapisuje kolor jako aabbggrr.
        let k = &s.kolory[*g];
        let bgr = if k.len() == 7 && k.is_ascii() { format!("{}{}{}", &k[5..7], &k[3..5], &k[1..3]) } else { "ffffff".into() };
        t += &format!("<Style id=\"g{i}\"><IconStyle><color>ff{bgr}</color></IconStyle></Style>\n");
    }
    for (i, g) in grupy.iter().enumerate() {
        let w_grupie: Vec<_> = lista.iter().filter(|(z, _)| z.grupa() == **g).collect();
        if w_grupie.is_empty() {
            continue;
        }
        t += &format!("<Folder><name>{}</name>\n", xml(g.trim_end_matches('/')));
        for (z, p) in w_grupie {
            let foto = adres(u, "miniatury", s, z);
            // Opis w KML to HTML zapisany w XML, dlatego tekst jest zabezpieczony dwa razy.
            let tekst = xml(s.tekst(z)).replace('\n', "<br>");
            let opis = if foto.is_empty() { xml(&tekst) } else { xml(&format!("<img src=\"{foto}\"><br>{tekst}")) };
            t += &format!(
                "<Placemark><name>{}</name><description>{opis}</description><styleUrl>#g{i}</styleUrl><Point><coordinates>{},{}</coordinates></Point></Placemark>\n",
                xml(s.nazwa(z)), p.lng, p.lat
            );
        }
        t += "</Folder>\n";
    }
    t + "</Document></kml>\n"
}

#[cfg(test)]
mod tests {
    use super::{csv, dane_js, pole, usun_kopie, xml};
    use crate::stan::{Stan, Ustawienia};

    #[test]
    fn csv_dla_polskiego_excela() {
        let s: Stan = serde_json::from_value(serde_json::json!({
            "zrodlo": null, "kolory": {},
            "zdjecia": [{ "id": "ab", "sciezka": "Ławki/1.jpg", "kategoria": "Ławki", "podkategoria": "", "czas": "2022:12:09 13:49:59", "gps": null, "rozmiar": 1, "zmieniony": null }],
            "reczne": [],
        }))
        .unwrap();
        let u = Ustawienia { projekt_firebase: "geo-test".into(), ..Default::default() };
        let t = csv(&[(&s.zdjecia[0], crate::stan::Punkt::poprawny(52.1, 21.25).unwrap())], &u, &s);
        assert!(t.starts_with('\u{feff}'));
        assert!(dane_js(&s, &u, true).contains("\"sciezka\":\"Ławki/1.jpg\""));
        assert_eq!(
            t.lines().nth(1).unwrap(),
            "\"1.jpg\";\"\";\"Ławki\";\"\";52,100000;21,250000;\"2022-12-09 13:49:59\";\"https://geo-test.web.app/zdjecia/ab.jpg\""
        );
    }

    #[test]
    fn blad_kasowania_kopii_nie_ginie() {
        let mapa = std::env::temp_dir().join(format!("geo-mapa-kopie-{}", std::process::id()));
        std::fs::create_dir_all(mapa.join("obrazy/zamazane")).unwrap();
        let id = ["ab".to_string()].into();
        assert!(usun_kopie(&mapa, &id).is_ok()); // folderów jeszcze nie ma
        std::fs::write(mapa.join("obrazy/zamazane/zdjecia"), "").unwrap(); // tego nie da się przejrzeć
        assert!(usun_kopie(&mapa, &id).is_err());
        std::fs::remove_dir_all(&mapa).unwrap();
    }

    #[test]
    fn csv_bez_formul() {
        for f in ["=1+1", "+1", "-1", "@A1", "\t=1", "\r=1"] {
            assert_eq!(pole(f), format!("\"'{f}\""));
        }
        assert_eq!(pole("Ławka \"A\" = 2 m"), "\"Ławka \"\"A\"\" = 2 m\"");
    }

    #[test]
    fn xml_bez_niedozwolonych_znakow() {
        assert_eq!(xml("a\u{b}b\u{0}c\u{ffff}\n<ł>"), "a b c \n&lt;ł&gt;");
    }

    #[test]
    fn sciezka_tylko_w_edytorze() {
        let s: Stan = serde_json::from_value(serde_json::json!({
            "kolory": {}, "reczne": [],
            "zdjecia": [{ "id": "ab", "sciezka": "Tajny folder/A/B/1.jpg", "kategoria": "A", "podkategoria": "", "czas": null,
                "gps": { "lat": 52.0, "lng": 21.0 }, "rozmiar": 1, "zmieniony": null }],
        }))
        .unwrap();
        let strona = dane_js(&s, &Ustawienia::default(), false);
        assert!(strona.contains("\"id\":\"ab\"") && !strona.contains("sciezka") && !strona.contains("Tajny"));
    }
}
