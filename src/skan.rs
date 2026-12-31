//! Przegląd folderów, odczyt EXIF i miniatury.

use crate::stan::{self, Punkt, Stan, Zdjecie};
use crate::{strona, wspolna};
use image::codecs::jpeg::JpegEncoder;
use image::{DynamicImage, ImageDecoder, ImageEncoder, ImageReader};
use rayon::prelude::*;
use sha2::{Digest, Sha256};
use std::collections::{BTreeSet, HashMap};
use std::ffi::OsStr;
use std::fs;
use std::io::Cursor;
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

/// Podfolder w `obrazy` i na stronie, dłuższy bok, jakość JPEG.
pub const WERSJE: [(&str, u32, u8); 2] = [("miniatury", 320, 78), ("zdjecia", 1600, 82)];

/// Zdjęcie i czy jest nowe na mapie.
type Wynik = Result<(Zdjecie, bool), String>;

/// Zgody, których skan nie zakłada sam.
#[derive(Default, Clone, Copy)]
pub struct Zgody {
    /// Mapa ma przejść na inny folder zdjęć.
    pub nowe_zrodlo: bool,
    /// Pusty folder ma wyczyścić mapę (bez tego mógłby to być np. niepodłączony dysk).
    pub wyczysc: bool,
}

pub fn skanuj(zdjecia: &Path, mapa: &Path, zgody: Zgody) -> Result<(), String> {
    let zrodlo = zdjecia.canonicalize().map_err(|e| format!("{}: {e}", zdjecia.display()))?;
    fs::create_dir_all(mapa).map_err(|e| format!("{}: {e}", mapa.display()))?;
    // W drugą stronę też: porządkowanie strony usunęłoby oryginały leżące w folderze mapy.
    let cel = mapa.canonicalize().map_err(|e| format!("{}: {e}", mapa.display()))?;
    if cel.starts_with(&zrodlo) || zrodlo.starts_with(&cel) {
        return Err("folder zdjęć i folder mapy nie mogą leżeć jeden w drugim".into());
    }
    let mut s = if mapa.join("stan.json").exists() { stan::wczytaj(mapa)? } else { Stan::default() };

    let wspolna = wspolna::jest(mapa); // każdy dokłada ze swojego folderu, a nawet z kilku po kolei
    if let Some(stare) = s.zrodlo.as_ref().filter(|z| !wspolna && **z != zrodlo && !zgody.nowe_zrodlo) {
        return Err(format!(
            "mapa {} powstała z folderu {}. Podaj inny folder mapy, a jeśli zdjęcia zostały przeniesione, dodaj --nowe-zrodlo",
            mapa.display(),
            stare.display()
        ));
    }

    let mut pliki = Vec::new();
    zbierz(&zrodlo, &mut pliki)?;
    pliki.sort();
    if pliki.is_empty() && (wspolna || !zgody.wyczysc) {
        return Err(format!(
            "brak zdjęć JPG, PNG ani WebP w {} – mapa bez zmian. Żeby ją wyczyścić, użyj skanuj z --wyczysc",
            zrodlo.display()
        ));
    }
    for (w, ..) in WERSJE {
        fs::create_dir_all(mapa.join("obrazy").join(w)).map_err(|e| e.to_string())?;
    }

    // Inny folder może mieć plik o tej samej nazwie, rozmiarze i czasie, więc jego zdjęcia czytamy od nowa.
    // Usunięte też są znane, więc ponowny skan nie liczy ich jako nowe. Pierwsze, żeby nie zasłoniły zdjęcia z mapy.
    let to_samo_zrodlo = s.zrodlo.as_ref().is_none_or(|z| *z == zrodlo);
    let nazwa_folderu = zrodlo.file_name().filter(|_| to_samo_zrodlo || !wspolna).map(|n| n.to_string_lossy().into_owned());
    if let Some(n) = &nazwa_folderu {
        s.dopisz_folder(n, wspolna);
    }
    let tutejsze: Vec<Zdjecie> = if wspolna { z_tego_komputera(&s) } else { s.usuniete.iter().chain(&s.zdjecia).cloned().collect() };
    let znane: HashMap<&str, &Zdjecie> = tutejsze.iter().filter(|_| to_samo_zrodlo).map(|z| (z.sciezka.as_str(), z)).collect();
    let wyniki: Vec<(PathBuf, Wynik)> = pliki.par_iter().map(|p| (p.clone(), przetworz(&zrodlo, p, mapa, &znane, &s.skasowane))).collect();

    let mut nowe = 0;
    let mut bledy = 0;
    let mut pominiete = 0;
    let mut lista: Vec<Zdjecie> = Vec::new();
    let mut widziane: HashMap<String, String> = HashMap::new();
    for (plik, w) in wyniki {
        match w {
            Err(e) => {
                bledy += 1;
                // Uszkodzona kopia nie usuwa z mapy zdjęcia, które już na niej było.
                let stare = sciezka_wzgledna(&zrodlo, &plik).ok().and_then(|p| znane.get(p.as_str()).copied());
                match stare.filter(|z| gotowe(mapa, &z.id) && !widziane.contains_key(&z.id)) {
                    Some(z) => {
                        eprintln!("Błąd {}: {e} – zostaje poprzednia wersja", plik.display());
                        widziane.insert(z.id.clone(), z.sciezka.clone());
                        lista.push(z.clone());
                    }
                    None => eprintln!("Pominięte {}: {e}", plik.display()),
                }
            }
            Ok((z, _)) if s.skasowane.contains(&z.id) => pominiete += 1,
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
    if lista.is_empty() && bledy > 0 {
        return Err(format!("nie udało się odczytać żadnego zdjęcia (błędy: {bledy}) – mapa bez zmian"));
    }
    let ubylo = s.zdjecia.iter().filter(|z| !widziane.contains_key(&z.id)).count();
    // Stan jeszcze raz z dysku: w trakcie przetwarzania edytor mógł zapisać nowe pozycje.
    let _blokada = stan::zablokuj(mapa)?;
    let mut s = if mapa.join("stan.json").exists() { wspolna::stan_do_zmiany(mapa)? } else { Stan::default() };
    if let Some(n) = &nazwa_folderu {
        s.dopisz_folder(n, wspolna);
    }
    let mut ubylo = ubylo;
    if wspolna {
        let w_koszu;
        (nowe, w_koszu) = s.doloz(&zrodlo, lista);
        pominiete += w_koszu;
        ubylo = 0;
    } else {
        lista.retain(|z| !s.skasowane.contains(&z.id) && !s.usuniete.iter().any(|u| u.id == z.id));
        lista.sort_by(|a, b| a.sciezka.cmp(&b.sciezka));
        s.zdjecia = lista;
        let stary = s.zrodlo.as_ref().filter(|z| **z != zrodlo).and_then(|z| z.file_name()).map(|n| n.to_string_lossy().into_owned());
        let (tak, nie): (Vec<_>, Vec<_>) = s.zdjecia.iter().partition(|z| z_podfolderu(&zrodlo, &z.sciezka));
        let ids = |v: Vec<&Zdjecie>| v.iter().map(|z| z.id.clone()).collect::<BTreeSet<_>>();
        let (z_podfolderu, inne) = (ids(tak), ids(nie));
        if let (Some(stary), Some(nowy)) = (stary, &nazwa_folderu) {
            s.zmien_folder(&stary, nowy, &z_podfolderu);
        }
        // Zdjęcia, których chwilowo nie ma, zostają na liście, bo ich opis też czeka.
        s.z_podfolderu.retain(|id| !inne.contains(id));
        s.z_podfolderu.extend(z_podfolderu);
    }
    if pominiete > 0 {
        println!("Pominięte, bo wcześniej usunięte z mapy: {pominiete}");
    }
    s.zrodlo = Some(zrodlo);
    s.odswiez_reczne();
    s.nadaj_kolory();
    stan::zapisz(mapa, &s)?;
    posprzataj(mapa, &s)?; // edytor mógł skasować zdjęcie, którego kopię skan właśnie zapisał
    strona::buduj(mapa, &s)?;

    let bez = s.zdjecia.iter().filter(|z| s.pozycja(z).is_none()).count();
    println!("Zdjęcia: {} (nowe: {nowe}, ubyło: {ubylo}, błędy: {bledy})", s.zdjecia.len());
    println!("Na mapie: {}, bez pozycji: {bez}", s.zdjecia.len() - bez);
    if bez > 0 {
        println!("Pozycje ustawisz przez: geo-mapa edytuj {}", mapa.display());
    }
    Ok(())
}

/// Zdjęcia z folderu tego komputera, tak jak widział je poprzedni skan.
fn z_tego_komputera(s: &Stan) -> Vec<Zdjecie> {
    let na_mapie: HashMap<&str, &Zdjecie> = s.usuniete.iter().chain(&s.zdjecia).map(|z| (z.id.as_str(), z)).collect();
    let mut lista = Vec::new();
    for (sciezka, l) in &s.tutaj {
        let Some(z) = na_mapie.get(l.id.as_str()) else { continue };
        let (kategoria, podkategoria) = kategorie(sciezka);
        let (sciezka, rozmiar, zmieniony) = (sciezka.clone(), l.rozmiar, l.zmieniony);
        lista.push(Zdjecie { sciezka, kategoria, podkategoria, rozmiar, zmieniony, ..(*z).clone() });
    }
    lista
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
pub fn kategorie(sciezka: &str) -> (String, String) {
    let mut f: Vec<&str> = sciezka.split('/').collect();
    f.pop();
    match f.split_first() {
        None => ("Bez kategorii".into(), String::new()),
        Some((k, reszta)) => (k.to_string(), reszta.join(" / ")),
    }
}

/// Zdjęcie leżące wprost w wybranym folderze dostaje jego nazwę, tak jakby wybrano folder wyżej.
fn sciezka_wzgledna(zrodlo: &Path, plik: &Path) -> Result<String, String> {
    let p = plik.strip_prefix(zrodlo).map_err(|e| e.to_string())?;
    // `lukasz/1.jpg` w folderze `lukasz`, w którym jest też `1.jpg`: bez drugiej nazwy oba miałyby tę samą ścieżkę.
    // Tak samo głębiej, dopóki zajęte są wszystkie płytsze miejsca.
    let foldery: Vec<&OsStr> = p.parent().into_iter().flatten().collect();
    let zajete = |ile: usize| p.file_name().is_some_and(|n| zrodlo.join(foldery[..ile].iter().collect::<PathBuf>()).join(n).exists());
    let folder = zrodlo.file_name().filter(|f| foldery.iter().enumerate().all(|(i, x)| x == f && zajete(i)));
    Ok(folder.into_iter().chain(p).map(|c| c.to_string_lossy()).collect::<Vec<_>>().join("/"))
}

/// Czy `folder/plik` to plik z podfolderu o nazwie wybranego, a nie leżący wprost. Gdy są oba, ten z podfolderu
/// ma dłuższą ścieżkę, patrz `sciezka_wzgledna`.
fn z_podfolderu(zrodlo: &Path, sciezka: &str) -> bool {
    let plik = zrodlo.file_name().and_then(|f| Path::new(sciezka).strip_prefix(f).ok());
    plik.is_some_and(|p| p.iter().count() == 1 && !zrodlo.join(p).exists())
}

/// Czy plik o ścieżce z `sciezka_wzgledna` nadal jest w folderze.
pub fn jest_plik(zrodlo: &Path, sciezka: &str) -> bool {
    let bez_folderu = sciezka.split_once('/').map(|(_, p)| p);
    let ten = |p: &str| zrodlo.join(p).exists() && sciezka_wzgledna(zrodlo, &zrodlo.join(p)).is_ok_and(|s| s == sciezka);
    ten(sciezka) || bez_folderu.is_some_and(ten)
}

pub fn obraz(mapa: &Path, id: &str, wersja: &str) -> PathBuf {
    mapa.join("obrazy").join(wersja).join(format!("{id}.jpg"))
}

/// Kasuje zmniejszone kopie zdjęcia usuniętego na zawsze. Oryginału nie rusza.
pub fn skasuj_obrazy(mapa: &Path, id: &str) -> Result<(), String> {
    for p in WERSJE.map(|(w, ..)| obraz(mapa, id, w)) {
        match fs::remove_file(&p) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(format!("{}: {e}", p.display())),
            _ => {}
        }
    }
    Ok(())
}

/// Dokańcza kasowanie na mapie tylko z tego komputera, np. po przerwaniu. Na wspólnej robi to synchronizacja,
/// bo najpierw musi skasować kopie w wiadrze. Ze strony i z zamazanych znikają od razu na każdej.
pub fn posprzataj(mapa: &Path, s: &Stan) -> Result<(), String> {
    strona::usun_kopie(mapa, &s.skasowane)?;
    if wspolna::jest(mapa) {
        return Ok(());
    }
    s.skasowane.iter().try_for_each(|id| skasuj_obrazy(mapa, id))
}

pub fn gotowe(mapa: &Path, id: &str) -> bool {
    WERSJE.iter().all(|(w, ..)| obraz(mapa, id, w).exists())
}

fn przetworz(zrodlo: &Path, plik: &Path, mapa: &Path, znane: &HashMap<&str, &Zdjecie>, skasowane: &BTreeSet<String>) -> Wynik {
    let sciezka = sciezka_wzgledna(zrodlo, plik)?;
    let meta = fs::metadata(plik).map_err(|e| e.to_string())?;
    let zmieniony = meta.modified().ok().and_then(|t| match t.duration_since(UNIX_EPOCH) {
        Ok(d) => i64::try_from(d.as_nanos()).ok(),
        Err(e) => i64::try_from(e.duration().as_nanos()).ok().map(|n| -n),
    });

    if let Some(z) = znane.get(sciezka.as_str()) {
        // Przy podfolderze o nazwie wybranego ta sama ścieżka mogła należeć do innego pliku, więc czytamy treść.
        let pewna = !zrodlo.file_name().is_some_and(|f| Path::new(&sciezka).starts_with(f) && zrodlo.join(f).is_dir());
        if pewna && z.rozmiar == meta.len() && zmieniony.is_some() && z.zmieniony == zmieniony && gotowe(mapa, &z.id) {
            return Ok((Zdjecie { odcisk: z.odcisk.or_else(|| odcisk(mapa, &z.id)), ..(*z).clone() }, false));
        }
    }

    let bajty = fs::read(plik).map_err(|e| e.to_string())?;
    let id: String = Sha256::digest(&bajty).iter().take(10).map(|b| format!("{b:02x}")).collect();
    let nowe = !znane.values().any(|z| z.id == id);
    if !gotowe(mapa, &id) && !skasowane.contains(&id) {
        let (img, icc) = dekoduj(&bajty)?;
        for (w, bok, jakosc) in WERSJE {
            zapisz_jpeg(&img, icc.clone(), bok, jakosc, &obraz(mapa, &id, w))?;
        }
    }
    let (gps, czas) = exif_dane(&bajty);
    let (kategoria, podkategoria) = kategorie(&sciezka);
    let odcisk = odcisk(mapa, &id);
    Ok((Zdjecie { id, sciezka, kategoria, podkategoria, czas, gps, rozmiar: meta.len(), zmieniony, odcisk }, nowe))
}

/// dHash: czy kolejne punkty obrazka 9×8 w szarości jaśnieją. Zmiana rozmiaru i jakości prawie go nie rusza.
fn odcisk(mapa: &Path, id: &str) -> Option<u64> {
    let maly = image::open(obraz(mapa, id, "miniatury")).ok()?.resize_exact(9, 8, image::imageops::FilterType::Triangle).to_luma8();
    let bity = (0..8).flat_map(|y| (0..8).map(move |x| (x, y)));
    Some(bity.fold(0, |o, (x, y)| (o << 1) | u64::from(maly.get_pixel(x, y)[0] < maly.get_pixel(x + 1, y)[0])))
}

pub fn dekoduj(bajty: &[u8]) -> Result<(DynamicImage, Option<Vec<u8>>), String> {
    let r = ImageReader::new(Cursor::new(bajty)).with_guessed_format().map_err(|e| e.to_string())?;
    let mut d = r.into_decoder().map_err(|e| e.to_string())?;
    let obrot = d.orientation().map_err(|e| e.to_string())?;
    let icc = d.icc_profile().ok().flatten();
    let mut img = DynamicImage::from_decoder(d).map_err(|e| e.to_string())?;
    img.apply_orientation(obrot);
    Ok((img, icc))
}

/// Nowy plik z samych pikseli: na stronę nie trafia EXIF, autor ani numer aparatu.
pub fn zapisz_jpeg(img: &DynamicImage, icc: Option<Vec<u8>>, bok: u32, jakosc: u8, cel: &Path) -> Result<(), String> {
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
    use super::{exif_dane, jest_plik, kategorie, Zgody};
    use crate::stan;
    use std::fs;
    use std::path::Path;

    fn skanuj(zdjecia: &Path, mapa: &Path) -> Result<(), String> {
        super::skanuj(zdjecia, mapa, Zgody::default())
    }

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

        // Inny folder z plikiem o tej samej nazwie nie zastępuje mapy bez zgody.
        obrazek(&b.join("Ławki/1.jpg"), 90);
        assert!(skanuj(&b, &mapa).is_err());
        // Źródło w folderze mapy: oryginał musi przetrwać.
        let oryginal = mapa.join("strona/zdjecia/wakacje.jpg");
        obrazek(&oryginal, 5);
        assert!(skanuj(&mapa.join("strona/zdjecia"), &mapa).is_err());
        assert!(oryginal.exists());
        assert!(skanuj(&a, &a.join("mapa")).is_err());
        assert_eq!(stan::wczytaj(&mapa).unwrap().zdjecia.len(), 2);

        // Uszkodzona kopia nie zdejmuje zdjęcia z mapy.
        let dobre = fs::read(a.join("Ławki/1.jpg")).unwrap();
        fs::write(a.join("Ławki/1.jpg"), "uszkodzone").unwrap();
        skanuj(&a, &mapa).unwrap();
        assert_eq!((stan::wczytaj(&mapa).unwrap().zdjecia.len(), ile()), (2, 1));
        fs::write(a.join("Ławki/1.jpg"), dobre).unwrap();

        // Usunięte zdjęcie zastąpione innym pod tą samą nazwą: uszkodzenie nowego pliku też go nie zdejmuje.
        let c = (t.join("c"), t.join("mapa-c"));
        obrazek(&c.0.join("A/x.jpg"), 30);
        skanuj(&c.0, &c.1).unwrap();
        let mut s = stan::wczytaj(&c.1).unwrap();
        s.usun(&[s.zdjecia[0].id.clone()], true);
        stan::zapisz(&c.1, &s).unwrap();
        obrazek(&c.0.join("A/x.jpg"), 220);
        obrazek(&c.0.join("A/y.jpg"), 120);
        skanuj(&c.0, &c.1).unwrap();
        fs::write(c.0.join("A/x.jpg"), "uszkodzone").unwrap();
        skanuj(&c.0, &c.1).unwrap();
        assert_eq!(stan::wczytaj(&c.1).unwrap().zdjecia.len(), 2);

        // Ta sama nazwa, rozmiar i czas w innym folderze to nadal inne zdjęcie.
        let czas = std::time::SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(1);
        for f in [a.join("Ławki/1.jpg"), b.join("Ławki/1.jpg")] {
            let plik = fs::File::options().write(true).open(f).unwrap();
            plik.set_len(2000).unwrap(); // zera za końcem JPEG nie przeszkadzają
            plik.set_modified(czas).unwrap();
        }
        let rozmiar = |f: &Path| fs::metadata(f.join("Ławki/1.jpg")).unwrap().len();
        assert_eq!(rozmiar(&a), rozmiar(&b));
        skanuj(&a, &mapa).unwrap();
        let z_a = stan::wczytaj(&mapa).unwrap().zdjecia[0].id.clone();
        super::skanuj(&b, &mapa, Zgody { nowe_zrodlo: true, ..Default::default() }).unwrap();
        assert!(stan::wczytaj(&mapa).unwrap().zdjecia.iter().all(|z| z.id != z_a));
        fs::remove_dir_all(b.join("Ławki")).unwrap();
        assert!(skanuj(&b, &mapa).is_err());
        super::skanuj(&b, &mapa, Zgody { wyczysc: true, ..Default::default() }).unwrap();
        assert_eq!(ile(), 0);
        fs::remove_dir_all(&t).unwrap();
    }

    #[test]
    fn zdjecia_wprost_w_wybranym_folderze() {
        let t = std::env::temp_dir().join(format!("geo-mapa-wprost-{}", std::process::id()));
        let (f, mapa) = (t.join("lukasz"), t.join("mapa"));
        obrazek(&f.join("1.jpg"), 10);
        obrazek(&f.join("Parki/2.jpg"), 200);
        skanuj(&f, &mapa).unwrap();
        let grupy = || stan::wczytaj(&mapa).unwrap().zdjecia.iter().map(|z| format!("{} {}", z.grupa(), z.sciezka)).collect::<Vec<_>>();
        assert_eq!(grupy(), ["Parki/ Parki/2.jpg", "lukasz/ lukasz/1.jpg"]);
        let zrodlo = f.canonicalize().unwrap();
        assert!(jest_plik(&zrodlo, "lukasz/1.jpg") && jest_plik(&zrodlo, "Parki/2.jpg"));
        assert!(!jest_plik(&zrodlo, "lukasz/2.jpg") && !jest_plik(&zrodlo, "inny/1.jpg"));

        // Wpis sprzed v2027.6 dostaje folder także wtedy, gdy pliku nie da się już odczytać.
        let mut s = stan::wczytaj(&mapa).unwrap();
        let z = s.zdjecia.iter_mut().find(|z| z.kategoria == "lukasz").unwrap();
        (z.sciezka, z.kategoria) = ("1.jpg".into(), "Bez kategorii".into());
        stan::zapisz(&mapa, &s).unwrap();
        fs::write(f.join("1.jpg"), "uszkodzone").unwrap();
        skanuj(&f, &mapa).unwrap();
        assert_eq!(grupy(), ["Parki/ Parki/2.jpg", "lukasz/ lukasz/1.jpg"]);
        // Ten sam plik wprost i w podfolderze o nazwie wybranego: dwa zdjęcia, także przy tym samym rozmiarze i czasie.
        obrazek(&f.join("1.jpg"), 60);
        obrazek(&f.join("lukasz/1.jpg"), 120);
        for p in ["1.jpg", "lukasz/1.jpg"] {
            let plik = fs::File::options().write(true).open(f.join(p)).unwrap();
            plik.set_len(3000).unwrap();
            plik.set_modified(std::time::SystemTime::UNIX_EPOCH).unwrap();
        }
        for _ in 0..2 {
            skanuj(&f, &mapa).unwrap();
            assert_eq!(grupy(), ["Parki/ Parki/2.jpg", "lukasz/ lukasz/1.jpg", "lukasz/lukasz lukasz/lukasz/1.jpg"]);
        }
        assert!(jest_plik(&zrodlo, "lukasz/1.jpg") && jest_plik(&zrodlo, "lukasz/lukasz/1.jpg"));
        // Trzeci poziom też ma własną ścieżkę.
        obrazek(&f.join("lukasz/lukasz/1.jpg"), 170);
        skanuj(&f, &mapa).unwrap();
        assert_eq!(grupy()[3], "lukasz/lukasz / lukasz lukasz/lukasz/lukasz/1.jpg");
        assert!(jest_plik(&zrodlo, "lukasz/lukasz/lukasz/1.jpg"));
        fs::remove_dir_all(f.join("lukasz/lukasz")).unwrap();
        skanuj(&f, &mapa).unwrap();
        // Bez pliku wprost drugi przejmuje jego ścieżkę, ale nie jego zdjęcie. Po powrocie pliku znów są oba.
        let ids = || stan::wczytaj(&mapa).unwrap().zdjecia.iter().map(|z| z.id.clone()).collect::<Vec<_>>();
        let oba = ids();
        fs::rename(f.join("1.jpg"), t.join("1.jpg")).unwrap();
        assert!(jest_plik(&zrodlo, "lukasz/1.jpg") && !jest_plik(&zrodlo, "lukasz/lukasz/1.jpg"));
        skanuj(&f, &mapa).unwrap();
        assert_eq!(ids(), [oba[0].clone(), oba[2].clone()]);
        fs::rename(t.join("1.jpg"), f.join("1.jpg")).unwrap();
        skanuj(&f, &mapa).unwrap();
        assert_eq!(ids(), oba);

        // Kopie zdjęcia skasowanego na zawsze, które zostały po przerwaniu, znikają przy następnym skanie.
        let mut s = stan::wczytaj(&mapa).unwrap();
        let id = s.zdjecia[0].id.clone();
        s.usun(std::slice::from_ref(&id), true);
        s.skasuj(std::slice::from_ref(&id));
        stan::zapisz(&mapa, &s).unwrap();
        assert!(super::gotowe(&mapa, &id));
        let reszta = [crate::zamaz::folder(&mapa, "zdjecia"), mapa.join("strona/miniatury")].map(|f| f.join(format!("{id}-0a.jpg")));
        for p in &reszta {
            fs::create_dir_all(p.parent().unwrap()).unwrap();
            fs::write(p, "x").unwrap();
        }
        let obca = reszta[1].with_file_name("ff-0a.jpg");
        fs::write(&obca, "x").unwrap();
        super::posprzataj(&mapa, &s).unwrap();
        assert!(obca.exists() && reszta.iter().all(|p| !p.exists()));
        skanuj(&f, &mapa).unwrap();
        assert!(super::WERSJE.iter().all(|(w, ..)| !super::obraz(&mapa, &id, w).exists()));
        fs::remove_dir_all(&t).unwrap();
    }

    #[test]
    fn opisy_po_przeniesieniu_folderu_i_ponownym_eksporcie() {
        let t = std::env::temp_dir().join(format!("geo-mapa-przeniesienie-{}", std::process::id()));
        // JPEG z samą datą wykonania w EXIF.
        let zdjecie_z = |p: &Path, kolor: u8, dzien: &str| {
            obrazek(p, kolor);
            let mut tiff = b"II*\0\x08\0\0\0\x01\0\x69\x87\x04\0\x01\0\0\0\x1a\0\0\0\0\0\0\0".to_vec();
            tiff.extend(b"\x01\0\x03\x90\x02\0\x14\0\0\0\x2c\0\0\0\0\0\0\0");
            tiff.extend(format!("2026:05:{dzien} 10:00:00\0").bytes());
            let mut nowy = b"\xff\xd8\xff\xe1".to_vec();
            nowy.extend((tiff.len() as u16 + 8).to_be_bytes());
            nowy.extend(b"Exif\0\0");
            nowy.extend(tiff);
            nowy.extend(&fs::read(p).unwrap()[2..]);
            fs::write(p, nowy).unwrap();
        };
        let zdjecie = |p: &Path, kolor: u8| zdjecie_z(p, kolor, "01");
        for sprzed_v6 in [true, false] {
            let (f, g, mapa) = (t.join("stary"), t.join("nowy"), t.join("mapa"));
            zdjecie(&f.join("a.jpg"), 10);
            skanuj(&f, &mapa).unwrap();
            let mut s = stan::wczytaj(&mapa).unwrap();
            assert!(s.zdjecia[0].czas.is_some());
            if sprzed_v6 {
                (s.zdjecia[0].sciezka, s.zdjecia[0].kategoria) = ("a.jpg".into(), "Bez kategorii".into());
            }
            let id = s.zdjecia[0].id.clone();
            s.opisz(&id, "Ławka", "");
            stan::zapisz(&mapa, &s).unwrap();
            zdjecie(&g.join("a.jpg"), 200);
            super::skanuj(&g, &mapa, Zgody { nowe_zrodlo: true, ..Default::default() }).unwrap();
            let s = stan::wczytaj(&mapa).unwrap();
            assert_ne!(s.zdjecia[0].id, id);
            assert_eq!((s.zdjecia[0].sciezka.as_str(), s.nazwa(&s.zdjecia[0])), ("nowy/a.jpg", "Ławka"));
            fs::remove_dir_all(&t).unwrap();
        }
        // Plik z prawdziwego podfolderu o nazwie wybranego to inne zdjęcie, choć ścieżka i czas wyglądają tak samo.
        for (stare, nowe) in [("stary/a.jpg", "nowy/a.jpg"), ("stary/a.jpg", "a.jpg"), ("a.jpg", "nowy/a.jpg")] {
            let (f, g, mapa) = (t.join("stary"), t.join("nowy"), t.join("mapa"));
            zdjecie(&f.join(stare), 10);
            skanuj(&f, &mapa).unwrap();
            let mut s = stan::wczytaj(&mapa).unwrap();
            assert_eq!(s.zdjecia[0].sciezka, "stary/a.jpg");
            let id = s.zdjecia[0].id.clone();
            s.opisz(&id, "Ławka", "");
            stan::zapisz(&mapa, &s).unwrap();
            zdjecie(&g.join(nowe), 200);
            super::skanuj(&g, &mapa, Zgody { nowe_zrodlo: true, ..Default::default() }).unwrap();
            let s = stan::wczytaj(&mapa).unwrap();
            assert_eq!((s.zdjecia[0].sciezka.as_str(), s.nazwa(&s.zdjecia[0])), ("nowy/a.jpg", "a.jpg"));
            assert_eq!((s.reczne[0].id.as_str(), s.reczne[0].nazwa.as_str()), (id.as_str(), "Ławka"));
            fs::remove_dir_all(&t).unwrap();
        }
        // Inne zdjęcie, które przez chwilę miało tę samą ścieżkę z podfolderu, nie odbiera opisu temu leżącemu wprost.
        let (f, g, mapa) = (t.join("stary"), t.join("nowy"), t.join("mapa"));
        zdjecie(&f.join("a.jpg"), 10);
        skanuj(&f, &mapa).unwrap();
        let mut s = stan::wczytaj(&mapa).unwrap();
        s.opisz(&s.zdjecia[0].id.clone(), "Ławka", "");
        stan::zapisz(&mapa, &s).unwrap();
        fs::remove_file(f.join("a.jpg")).unwrap();
        zdjecie_z(&f.join("stary/a.jpg"), 90, "02");
        skanuj(&f, &mapa).unwrap();
        let s = stan::wczytaj(&mapa).unwrap();
        assert_eq!((s.zdjecia[0].sciezka.as_str(), s.nazwa(&s.zdjecia[0]), s.z_podfolderu.len()), ("stary/a.jpg", "a.jpg", 1));
        zdjecie(&g.join("a.jpg"), 200);
        super::skanuj(&g, &mapa, Zgody { nowe_zrodlo: true, ..Default::default() }).unwrap();
        let s = stan::wczytaj(&mapa).unwrap();
        assert_eq!((s.zdjecia[0].sciezka.as_str(), s.nazwa(&s.zdjecia[0])), ("nowy/a.jpg", "Ławka"));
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
