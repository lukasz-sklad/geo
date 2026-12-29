//! Gotowa strona (`strona/`) oraz pliki CSV i KML (`eksport/`).

use crate::skan::WERSJE;
use crate::stan::{self, Punkt, Stan, Ustawienia, Zdjecie};
use serde_json::json;
use std::collections::HashSet;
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
        .filter(|(_, p)| edycja || p.is_some())
        .map(|(z, p)| {
            let mut d = json!({
                "id": z.id, "nazwa": s.nazwa(z), "tekst": s.tekst(z), "kat": z.kategoria, "pod": z.podkategoria, "czas": z.czas,
                "lat": p.map(|p| p.lat), "lng": p.map(|p| p.lng),
            });
            if edycja {
                d["reczna"] = s.reczna(z).is_some().into();
                d["plik"] = z.nazwa().into();
            }
            d
        })
        .collect();
    let dane = json!({
        "tytul": u.tytul, "klucz": u.klucz_google, "edycja": edycja, "kolory": s.kolory, "zdjecia": zdjecia,
    });
    format!("window.DANE = {dane};\n")
}

pub fn buduj(mapa: &Path, s: &Stan) -> Result<(), String> {
    let u = stan::ustawienia(mapa)?;
    let cel = mapa.join("strona");
    let na_mapie: Vec<(&Zdjecie, Punkt)> = s.zdjecia.iter().filter_map(|z| Some((z, s.pozycja(z)?))).collect();
    let nazwy: HashSet<String> = na_mapie.iter().map(|(z, _)| format!("{}.jpg", z.id)).collect();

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
            let (z, na) = (mapa.join("obrazy").join(w).join(n), folder.join(n));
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
    stan::zapisz_plik(&eksport.join("punkty.csv"), csv(&na_mapie, &u, s).as_bytes())?;
    stan::zapisz_plik(&eksport.join("mapa.kml"), kml(&na_mapie, &u, s).as_bytes())?;
    let bez: String = s.zdjecia.iter().filter(|z| s.pozycja(z).is_none()).map(|z| format!("{}\n", pole(&z.sciezka))).collect();
    stan::zapisz_plik(&eksport.join("bez_pozycji.csv"), format!("Plik\n{bez}").as_bytes())
}

fn adres(u: &Ustawienia, w: &str, z: &Zdjecie) -> String {
    let a = u.adres_strony.trim_end_matches('/');
    if a.is_empty() {
        String::new()
    } else {
        format!("{a}/{w}/{}.jpg", z.id)
    }
}

fn pole(t: &str) -> String {
    format!("\"{}\"", t.replace('"', "\"\""))
}

fn csv(z: &[(&Zdjecie, Punkt)], u: &Ustawienia, s: &Stan) -> String {
    let mut t = String::from("Nazwa,Tekst,Kategoria,Podkategoria,Szerokosc,Dlugosc,Data,Zdjecie\n");
    for (z, p) in z {
        t += &format!(
            "{},{},{},{},{},{},{},{}\n",
            pole(s.nazwa(z)),
            pole(s.tekst(z)),
            pole(&z.kategoria),
            pole(&z.podkategoria),
            p.lat,
            p.lng,
            pole(z.czas.as_deref().unwrap_or("")),
            pole(&adres(u, "zdjecia", z)),
        );
    }
    t
}

fn xml(t: &str) -> String {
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
            let foto = adres(u, "miniatury", z);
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
