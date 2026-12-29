//! Przegląd folderów, odczyt EXIF i miniatury.

use crate::stan::{self, Punkt, Stan, Zdjecie};
use crate::strona;
use image::codecs::jpeg::JpegEncoder;
use image::{DynamicImage, ImageDecoder, ImageEncoder, ImageReader};
use rayon::prelude::*;
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::fs;
use std::io::Cursor;
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

/// Podfolder w `obrazy` i na stronie, dłuższy bok, jakość JPEG.
pub const WERSJE: [(&str, u32, u8); 2] = [("miniatury", 320, 78), ("zdjecia", 1600, 82)];

/// Zdjęcie i czy jest nowe na mapie.
type Wynik = Result<(Zdjecie, bool), String>;

pub fn skanuj(zdjecia: &Path, mapa: &Path) -> Result<(), String> {
    let zrodlo = zdjecia.canonicalize().map_err(|e| format!("{}: {e}", zdjecia.display()))?;
    fs::create_dir_all(mapa).map_err(|e| format!("{}: {e}", mapa.display()))?;
    if mapa.canonicalize().map_err(|e| e.to_string())?.starts_with(&zrodlo) {
        return Err("folder mapy nie może leżeć w folderze zdjęć".into());
    }
    let mut s = if mapa.join("stan.json").exists() { stan::wczytaj(mapa)? } else { Stan::default() };

    let mut pliki = Vec::new();
    zbierz(&zrodlo, &mut pliki)?;
    pliki.sort();
    if pliki.is_empty() {
        return Err(format!("brak zdjęć JPG, PNG ani WebP w {} – mapa bez zmian", zrodlo.display()));
    }
    for (w, ..) in WERSJE {
        fs::create_dir_all(mapa.join("obrazy").join(w)).map_err(|e| e.to_string())?;
    }

    let znane: HashMap<&str, &Zdjecie> = s.zdjecia.iter().map(|z| (z.sciezka.as_str(), z)).collect();
    let wyniki: Vec<(PathBuf, Wynik)> = pliki.par_iter().map(|p| (p.clone(), przetworz(&zrodlo, p, mapa, &znane))).collect();

    let mut nowe = 0;
    let mut bledy = 0;
    let mut lista: Vec<Zdjecie> = Vec::new();
    let mut widziane: HashMap<String, String> = HashMap::new();
    for (plik, w) in wyniki {
        match w {
            Err(e) => {
                bledy += 1;
                eprintln!("Pominięte {}: {e}", plik.display());
            }
            Ok((z, nowe_zdjecie)) => {
                if let Some(pierwsze) = widziane.insert(z.id.clone(), z.sciezka.clone()) {
                    eprintln!("Powtórka: {} to to samo zdjęcie co {pierwsze}", z.sciezka);
                    widziane.insert(z.id, pierwsze);
                    continue;
                }
                nowe += usize::from(nowe_zdjecie);
                lista.push(z);
            }
        }
    }
    // Dwa foldery o tej samej nazwie nie mogą po cichu zastąpić sobie mapy.
    let wspolne = s.zdjecia.iter().any(|z| lista.iter().any(|n| n.id == z.id || n.sciezka == z.sciezka));
    if !s.zdjecia.is_empty() && !wspolne {
        return Err(format!("mapa {} powstała z innych zdjęć – podaj inny folder mapy", mapa.display()));
    }
    let ubylo = s.zdjecia.iter().filter(|z| !widziane.contains_key(&z.id)).count();
    s.zdjecia = lista;
    s.nadaj_kolory();
    stan::zapisz(mapa, &s)?;
    strona::buduj(mapa, &s)?;

    let bez = s.zdjecia.iter().filter(|z| s.pozycja(z).is_none()).count();
    println!("Zdjęcia: {} (nowe: {nowe}, ubyło: {ubylo}, błędy: {bledy})", s.zdjecia.len());
    println!("Na mapie: {}, bez pozycji: {bez}", s.zdjecia.len() - bez);
    if bez > 0 {
        println!("Pozycje ustawisz przez: geo-mapa edytuj {}", mapa.display());
    }
    Ok(())
}

fn zbierz(folder: &Path, pliki: &mut Vec<PathBuf>) -> Result<(), String> {
    let blad = |e: std::io::Error| format!("{}: {e}", folder.display());
    for w in fs::read_dir(folder).map_err(blad)? {
        let w = w.map_err(blad)?;
        let nazwa = w.file_name().to_string_lossy().into_owned();
        if nazwa.starts_with('.') || nazwa == "__MACOSX" {
            continue;
        }
        // Dowiązania pomijamy: mogłyby wyprowadzić poza folder albo zapętlić przegląd.
        let typ = w.file_type().map_err(blad)?;
        if typ.is_dir() {
            zbierz(&w.path(), pliki)?;
        } else if typ.is_file() {
            let roz = w.path().extension().map(|e| e.to_string_lossy().to_lowercase());
            if matches!(roz.as_deref(), Some("jpg" | "jpeg" | "png" | "webp")) {
                pliki.push(w.path());
            }
        }
    }
    Ok(())
}

/// Pierwszy folder to kategoria, dalsze razem to podkategoria.
fn kategorie(sciezka: &str) -> (String, String) {
    let mut f: Vec<&str> = sciezka.split('/').collect();
    f.pop();
    match f.split_first() {
        None => ("Bez kategorii".into(), String::new()),
        Some((k, reszta)) => (k.to_string(), reszta.join(" / ")),
    }
}

fn przetworz(zrodlo: &Path, plik: &Path, mapa: &Path, znane: &HashMap<&str, &Zdjecie>) -> Wynik {
    let wzgledna = plik.strip_prefix(zrodlo).map_err(|e| e.to_string())?;
    let sciezka = wzgledna.iter().map(|c| c.to_string_lossy()).collect::<Vec<_>>().join("/");
    let meta = fs::metadata(plik).map_err(|e| e.to_string())?;
    let zmieniony = meta.modified().ok().and_then(|t| t.duration_since(UNIX_EPOCH).ok()).map_or(0, |d| d.as_millis() as u64);
    let obraz = |id: &str, w: &str| mapa.join("obrazy").join(w).join(format!("{id}.jpg"));
    let gotowe = |id: &str| WERSJE.iter().all(|(w, ..)| obraz(id, w).exists());

    if let Some(z) = znane.get(sciezka.as_str()) {
        if z.rozmiar == meta.len() && z.zmieniony == zmieniony && gotowe(&z.id) {
            return Ok(((*z).clone(), false));
        }
    }

    let bajty = fs::read(plik).map_err(|e| e.to_string())?;
    let id: String = Sha256::digest(&bajty).iter().take(10).map(|b| format!("{b:02x}")).collect();
    let nowe = !znane.values().any(|z| z.id == id);
    if !gotowe(&id) {
        let (img, icc) = dekoduj(&bajty)?;
        for (w, bok, jakosc) in WERSJE {
            zapisz_jpeg(&img, icc.clone(), bok, jakosc, &obraz(&id, w))?;
        }
    }
    let (gps, czas) = exif_dane(&bajty);
    let (kategoria, podkategoria) = kategorie(&sciezka);
    Ok((Zdjecie { id, sciezka, kategoria, podkategoria, czas, gps, rozmiar: meta.len(), zmieniony }, nowe))
}

fn dekoduj(bajty: &[u8]) -> Result<(DynamicImage, Option<Vec<u8>>), String> {
    let r = ImageReader::new(Cursor::new(bajty)).with_guessed_format().map_err(|e| e.to_string())?;
    let mut d = r.into_decoder().map_err(|e| e.to_string())?;
    let obrot = d.orientation().map_err(|e| e.to_string())?;
    let icc = d.icc_profile().ok().flatten();
    let mut img = DynamicImage::from_decoder(d).map_err(|e| e.to_string())?;
    img.apply_orientation(obrot);
    Ok((img, icc))
}

/// Nowy plik z samych pikseli: na stronę nie trafia EXIF, autor ani numer aparatu.
fn zapisz_jpeg(img: &DynamicImage, icc: Option<Vec<u8>>, bok: u32, jakosc: u8, cel: &Path) -> Result<(), String> {
    let maly =
        if img.width().max(img.height()) > bok { img.resize(bok, bok, image::imageops::FilterType::CatmullRom) } else { img.clone() };
    let rgb = maly.to_rgb8();
    let mut buf = Vec::new();
    let mut enc = JpegEncoder::new_with_quality(&mut buf, jakosc);
    if let Some(icc) = icc {
        let _ = enc.set_icc_profile(icc);
    }
    enc.write_image(&rgb, rgb.width(), rgb.height(), image::ExtendedColorType::Rgb8).map_err(|e| e.to_string())?;
    stan::zapisz_plik(cel, &buf)
}

fn exif_dane(bajty: &[u8]) -> (Option<Punkt>, Option<String>) {
    use exif::{In, Tag, Value};
    let Ok(e) = exif::Reader::new().read_from_container(&mut Cursor::new(bajty)) else { return (None, None) };
    let ascii = |tag| match e.get_field(tag, In::PRIMARY).map(|f| &f.value) {
        Some(Value::Ascii(v)) => v.first().map(|b| String::from_utf8_lossy(b).trim().to_string()),
        _ => None,
    };
    let stopnie = |tag, strona, ujemna: &str| {
        let Value::Rational(v) = &e.get_field(tag, In::PRIMARY)?.value else { return None };
        if v.is_empty() || v.iter().any(|r| r.denom == 0) {
            return None;
        }
        let x: f64 = v.iter().take(3).zip([1.0, 60.0, 3600.0]).map(|(r, d)| r.to_f64() / d).sum();
        let minus = ascii(strona)?.eq_ignore_ascii_case(ujemna);
        Some(if minus { -x } else { x })
    };
    let gps = stopnie(Tag::GPSLatitude, Tag::GPSLatitudeRef, "S")
        .zip(stopnie(Tag::GPSLongitude, Tag::GPSLongitudeRef, "W"))
        .and_then(|(a, b)| Punkt::poprawny(a, b));
    let czas = ascii(Tag::DateTimeOriginal).filter(|t| !t.is_empty());
    (gps, czas)
}

#[cfg(test)]
mod tests {
    use super::{exif_dane, kategorie, skanuj};
    use crate::stan;
    use std::fs;
    use std::path::Path;

    fn obrazek(p: &Path, kolor: u8) {
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        image::RgbImage::from_pixel(40, 30, image::Rgb([kolor, 0, 0])).save(p).unwrap();
    }

    #[test]
    fn skan_dokladanie_i_ochrona_mapy() {
        let t = std::env::temp_dir().join(format!("geo-mapa-test-{}", std::process::id()));
        let (a, b, mapa) = (t.join("a"), t.join("b"), t.join("mapa"));
        obrazek(&a.join("Ławki/1.jpg"), 10);
        fs::create_dir_all(a.join("__MACOSX")).unwrap();
        fs::write(a.join("__MACOSX/._1.jpg"), "x").unwrap();
        skanuj(&a, &mapa).unwrap();
        obrazek(&a.join("Ławki/Nowe/2.jpg"), 200);
        skanuj(&a, &mapa).unwrap();
        let mut s = stan::wczytaj(&mapa).unwrap();
        assert_eq!(s.zdjecia.len(), 2);

        // Bez pozycji nic nie trafia na stronę, po ustawieniu – tylko to jedno zdjęcie.
        let ile = || fs::read_dir(mapa.join("strona/zdjecia")).unwrap().count();
        assert_eq!(ile(), 0);
        let id = s.zdjecia[0].id.clone();
        s.ustaw(std::slice::from_ref(&id), stan::Punkt::poprawny(52.0, 21.0));
        stan::zapisz(&mapa, &s).unwrap();
        skanuj(&a, &mapa).unwrap();
        assert_eq!(ile(), 1);
        let gotowe = fs::read(mapa.join(format!("strona/zdjecia/{id}.jpg"))).unwrap();
        assert_eq!(exif_dane(&gotowe), (None, None));

        obrazek(&b.join("Inne/9.jpg"), 90);
        assert!(skanuj(&b, &mapa).is_err());
        assert!(skanuj(&a, &a.join("mapa")).is_err());
        assert_eq!(stan::wczytaj(&mapa).unwrap().zdjecia.len(), 2);
        fs::remove_dir_all(&t).unwrap();
    }

    #[test]
    fn foldery_na_kategorie() {
        let k = |s| {
            let (a, b) = kategorie(s);
            format!("{a}|{b}")
        };
        assert_eq!(k("a.jpg"), "Bez kategorii|");
        assert_eq!(k("Doniczki/a.jpg"), "Doniczki|");
        assert_eq!(k("Zieleń/Parki/a.jpg"), "Zieleń|Parki");
        assert_eq!(k("Zieleń/Parki/Duże/a.jpg"), "Zieleń|Parki / Duże");
    }
}
