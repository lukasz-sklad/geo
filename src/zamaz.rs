//! Zamazywanie twarzy i tablic rejestracyjnych. Wykrywanie działa na tym komputerze.
//!
//! Zdjęcia bez zamazania zostają w `obrazy/`, a na stronę klienta idą kopie z `obrazy/zamazane/`.

use crate::skan::{self, obraz, WERSJE};
use crate::stan::{self, Pole, Stan};
use crate::{strona, wspolna};
use image::{imageops, RgbImage};
use rayon::prelude::*;
use std::collections::HashSet;
use std::io::Cursor;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};
use tract_onnx::prelude::*;

/// x1, y1, x2, y2 w pikselach i pewność.
type Ramka = [f32; 5];
type Model = Arc<TypedRunnableModel>;

const TWARZE: &[u8] = include_bytes!("../modele/twarze.onnx");
const TABLICE: &[u8] = include_bytes!("../modele/tablice.onnx");

struct Modele {
    /// Małe twarze w tle i duże z bliska: model widzi dobrze tylko twarze od ok. 10 do 300 punktów.
    twarze: [(u32, Model); 2],
    tablice: Model,
    watki: rayon::ThreadPool,
}

fn model(plik: &[u8], bok: u32) -> TractResult<Model> {
    let bok = bok as usize;
    let m = tract_onnx::onnx().model_for_read(&mut Cursor::new(plik))?;
    m.with_input_fact(0, f32::fact([1, 3, bok, bok]).into())?.into_optimized()?.into_runnable()
}

fn modele() -> Result<&'static Modele, String> {
    static MODELE: OnceLock<Result<Modele, String>> = OnceLock::new();
    let wczytaj = || {
        let rdzenie = std::thread::available_parallelism().map_or(2, |n| n.get());
        // Każde zdjęcie zajmuje kilkaset MB pamięci, a edytor ma w tym czasie działać.
        let watki = rayon::ThreadPoolBuilder::new().num_threads(rdzenie.saturating_sub(1).clamp(1, 6)).build();
        let m = |plik, bok| model(plik, bok).map_err(|e| format!("nie udało się wczytać modelu wykrywania: {e}"));
        Ok(Modele {
            twarze: [(1600, m(TWARZE, 1600)?), (640, m(TWARZE, 640)?)],
            tablice: m(TABLICE, 640)?,
            watki: watki.map_err(|e| e.to_string())?,
        })
    };
    MODELE.get_or_init(wczytaj).as_ref().map_err(Clone::clone)
}

/// Zmniejszony wycinek na tle `tlo`, kanały w kolejności `kanaly`, wartości pomnożone przez `razy`.
fn wejscie(img: &RgbImage, bok: u32, (dx, dy): (u32, u32), kanaly: [usize; 3], razy: f32, tlo: f32) -> Tensor {
    let mut t = tract_ndarray::Array4::from_elem((1, 3, bok as usize, bok as usize), tlo);
    for (x, y, p) in img.enumerate_pixels() {
        for (c, k) in kanaly.iter().enumerate() {
            t[[0, c, (y + dy) as usize, (x + dx) as usize]] = f32::from(p[*k]) * razy;
        }
    }
    t.into()
}

fn dopasuj(img: &RgbImage, bok: u32) -> (RgbImage, f32) {
    let skala = bok as f32 / img.width().max(img.height()) as f32;
    let d = |x: u32| ((x as f32 * skala).round() as u32).clamp(1, bok);
    (imageops::resize(img, d(img.width()), d(img.height()), imageops::FilterType::Triangle), skala)
}

fn twarze(m: &Model, img: &RgbImage, bok: u32) -> TractResult<Vec<Ramka>> {
    let (maly, skala) = dopasuj(img, bok);
    let o = m.run(tvec!(wejscie(&maly, bok, (0, 0), [2, 1, 0], 1.0, 0.0).into()))?;
    let mut v = Vec::new();
    for (i, krok) in [8u32, 16, 32].into_iter().enumerate() {
        let (klasa, obiekt, ramka) =
            (o[i].to_plain_array_view::<f32>()?, o[i + 3].to_plain_array_view::<f32>()?, o[i + 6].to_plain_array_view::<f32>()?);
        let (kolumny, krok) = ((bok / krok) as usize, krok as f32);
        for n in 0..klasa.shape()[1] {
            let pewnosc = (klasa[[0, n, 0]].clamp(0.0, 1.0) * obiekt[[0, n, 0]].clamp(0.0, 1.0)).sqrt();
            let r = |k: usize| ramka[[0, n, k]];
            let (x, y) = (((n % kolumny) as f32 + r(0)) * krok / skala, ((n / kolumny) as f32 + r(1)) * krok / skala);
            let (w, h) = (r(2).exp() * krok / skala, r(3).exp() * krok / skala);
            // Duże „twarze” z małą pewnością to zwykle bruk albo liście, a małe w tle bywają prawdziwe.
            let duza = w.max(h) >= 60.0;
            if pewnosc >= if duza { 0.6 } else { 0.4 } && (duza || bok == 1600) {
                v.push([x - w / 2.0, y - h / 2.0, x + w / 2.0, y + h / 2.0, pewnosc]);
            }
        }
    }
    Ok(v)
}

/// Początki wycinków długości `okno`, które zachodzą na siebie i pokrywają całość.
fn wycinki(calosc: u32, okno: u32) -> Vec<u32> {
    let reszta = calosc.saturating_sub(okno);
    let n = reszta.div_ceil(okno * 3 / 4);
    (0..=n).map(|i| reszta * i / n.max(1)).collect()
}

/// Po kawałku, bo na całym zdjęciu tablice dalszych samochodów są dla modelu za małe.
fn tablice(m: &Model, img: &RgbImage) -> TractResult<Vec<Ramka>> {
    const OKNO: u32 = 800;
    let mut v = Vec::new();
    for y0 in wycinki(img.height(), OKNO) {
        for x0 in wycinki(img.width(), OKNO) {
            let kawalek = imageops::crop_imm(img, x0, y0, OKNO, OKNO).to_image();
            let (maly, skala) = dopasuj(&kawalek, 640);
            let (dx, dy) = ((640 - maly.width()) / 2, (640 - maly.height()) / 2);
            let o = m.run(tvec!(wejscie(&maly, 640, (dx, dy), [0, 1, 2], 1.0 / 255.0, 114.0 / 255.0).into()))?;
            let wynik = o[0].to_plain_array_view::<f32>()?.into_dimensionality::<tract_ndarray::Ix2>()?;
            for w in wynik.rows() {
                let (x, y) = (|a: f32| (a - dx as f32) / skala + x0 as f32, |a: f32| (a - dy as f32) / skala + y0 as f32);
                let r = [x(w[1]), y(w[2]), x(w[3]), y(w[4]), w[6]];
                let pozioma = r[3] - r[1] <= 1.3 * (r[2] - r[0]);
                if r[4] >= 0.3 && pozioma {
                    v.push(r);
                }
            }
        }
    }
    Ok(v)
}

/// Z ramek leżących w większości na sobie zostaje najpewniejsza.
fn bez_powtorek(mut v: Vec<Ramka>) -> Vec<Ramka> {
    let pole = |r: &Ramka| (r[2] - r[0]).max(0.0) * (r[3] - r[1]).max(0.0);
    let wspolne = |a: &Ramka, b: &Ramka| pole(&[a[0].max(b[0]), a[1].max(b[1]), a[2].min(b[2]), a[3].min(b[3]), 0.0]);
    v.sort_by(|a, b| b[4].total_cmp(&a[4]));
    let mut zostaja: Vec<Ramka> = Vec::new();
    for r in v {
        // Porównanie z większą: mała tablica wewnątrz przypadkowej dużej ramki nie może jej usunąć.
        if zostaja.iter().all(|x| wspolne(x, &r) < 0.5 * pole(x).max(pole(&r))) {
            zostaja.push(r);
        }
    }
    zostaja
}

/// Ramka z zapasem, w dziesięciotysięcznych częściach zdjęcia.
fn na_pole(r: &Ramka, zapas: f32, (w, h): (u32, u32)) -> Option<Pole> {
    let (zx, zy) = ((r[2] - r[0]) * zapas, (r[3] - r[1]) * zapas);
    let d = |a: f32, calosc: u32| (a / calosc as f32 * 10_000.0).clamp(0.0, 10_000.0);
    let (x1, y1) = (d(r[0] - zx, w).floor() as u16, d(r[1] - zy, h).floor() as u16);
    let (x2, y2) = (d(r[2] + zx, w).ceil() as u16, d(r[3] + zy, h).ceil() as u16);
    (x2 > x1 && y2 > y1).then(|| Pole { x: x1, y: y1, w: x2 - x1, h: y2 - y1 })
}

fn wczytaj(p: &Path) -> Result<(RgbImage, Option<Vec<u8>>), String> {
    let t = std::fs::read(p).map_err(|e| format!("{}: {e}", p.display()))?;
    let (img, icc) = skan::dekoduj(&t).map_err(|e| format!("{}: {e}", p.display()))?;
    Ok((img.to_rgb8(), icc))
}

/// Twarze i tablice na zdjęciu.
pub fn wykryj(mapa: &Path, id: &str) -> Result<Vec<Pole>, String> {
    let m = modele()?;
    let (img, _) = wczytaj(&obraz(mapa, id, "zdjecia"))?;
    let szukaj = || -> TractResult<Vec<Pole>> {
        let mut t = Vec::new();
        for (bok, model) in &m.twarze {
            t.extend(twarze(model, &img, *bok)?);
        }
        let r = tablice(&m.tablice, &img)?;
        let rozmiar = img.dimensions();
        let pola = |v, zapas| bez_powtorek(v).into_iter().filter_map(move |r| na_pole(&r, zapas, rozmiar));
        Ok(pola(t, 0.2).chain(pola(r, 0.1)).collect())
    };
    szukaj().map_err(|e| format!("wykrywanie na zdjęciu {id} się nie udało: {e}"))
}

/// Zastępuje każde pole kilkoma uśrednionymi plamami, z których nie da się odtworzyć twarzy ani numeru.
fn zamaz(img: &mut RgbImage, pola: &[Pole]) {
    let (w, h) = img.dimensions();
    for p in pola {
        let d = |a: u16, calosc: u32| u32::from(a) * calosc / 10_000;
        let g = |a: u16, calosc: u32| (u32::from(a) * calosc).div_ceil(10_000).min(calosc);
        let (x1, y1, x2, y2) = (d(p.x, w), d(p.y, h), g(p.x + p.w, w), g(p.y + p.h, h));
        if x2 <= x1 || y2 <= y1 {
            continue;
        }
        let (pw, ph) = (x2 - x1, y2 - y1);
        let plama = pw.max(ph).div_ceil(6).max(4);
        let kawalek = imageops::crop_imm(img, x1, y1, pw, ph).to_image();
        let plamy = imageops::resize(&kawalek, (pw / plama).max(1), (ph / plama).max(1), imageops::FilterType::Triangle);
        imageops::replace(img, &imageops::resize(&plamy, pw, ph, imageops::FilterType::Triangle), x1.into(), y1.into());
    }
}

pub fn folder(mapa: &Path, wersja: &str) -> PathBuf {
    mapa.join("obrazy/zamazane").join(wersja)
}

/// Robi zamazane kopie zdjęcia pod `nazwa`, jeśli ich jeszcze nie ma.
pub fn przygotuj_kopie(mapa: &Path, id: &str, nazwa: &str, pola: &[Pole]) -> Result<(), String> {
    for (w, bok, jakosc) in WERSJE {
        let cel = folder(mapa, w).join(format!("{nazwa}.jpg"));
        if cel.exists() {
            continue;
        }
        std::fs::create_dir_all(folder(mapa, w)).map_err(|e| e.to_string())?;
        let (mut img, icc) = wczytaj(&obraz(mapa, id, w))?;
        zamaz(&mut img, pola);
        skan::zapisz_jpeg(&img.into(), icc, bok, jakosc, &cel)?;
    }
    Ok(())
}

/// Sprawdza wszystkie zdjęcia, które mają być zamazane, a jeszcze nie były sprawdzone. Zapisuje po kilka, żeby
/// przerwanie programu nie zmarnowało pracy.
pub fn wykryj_brakujace(mapa: &Path) -> Result<(), String> {
    static JEDNO: Mutex<()> = Mutex::new(()); // edytor i przygotowanie strony nie robią tego samego dwa razy
    let _jedno = JEDNO.lock().unwrap_or_else(|e| e.into_inner());
    let mut nieudane: HashSet<String> = HashSet::new();
    let mut blad = None;
    loop {
        let mut ids = stan::wczytaj(mapa)?.do_sprawdzenia();
        ids.retain(|id| !nieudane.contains(id));
        if ids.is_empty() {
            return blad.map_or(Ok(()), Err);
        }
        let m = modele()?;
        ids.truncate(2 * m.watki.current_num_threads());
        let wyniki: Vec<(String, Result<Vec<Pole>, String>)> = m.watki.install(|| {
            let jedno = |id: String| {
                let w = wykryj(mapa, &id).and_then(|p| {
                    if let Some(n) = Stan::nazwa_zamazanego(&id, &p) {
                        przygotuj_kopie(mapa, &id, &n, &p)?;
                    }
                    Ok(p)
                });
                (id, w)
            };
            ids.into_par_iter().map(jedno).collect()
        });
        let _blokada = stan::zablokuj(mapa)?;
        let mut s = wspolna::stan_do_zmiany(mapa)?;
        for (id, w) in wyniki {
            match w {
                Ok(pola) => s.wykryte(&id, pola),
                Err(e) => {
                    nieudane.insert(id);
                    blad = Some(e);
                }
            }
        }
        stan::zapisz(mapa, &s)?;
        strona::buduj(mapa, &s)?;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn modele_dzialaja_i_nie_widza_twarzy_na_gladkim_tle() {
        let m = modele().unwrap();
        let img = RgbImage::from_pixel(900, 600, image::Rgb([120, 130, 125]));
        for (bok, t) in &m.twarze {
            assert!(twarze(t, &img, *bok).unwrap().is_empty());
        }
        assert!(tablice(&m.tablice, &img).unwrap().is_empty());
    }

    #[test]
    fn wycinki_pokrywaja_cale_zdjecie() {
        assert_eq!(wycinki(600, 800), [0]);
        for calosc in [801, 1067, 1600, 5000] {
            let w = wycinki(calosc, 800);
            assert_eq!((w[0], w[w.len() - 1] + 800), (0, calosc));
            assert!(w.windows(2).all(|p| p[1] - p[0] <= 600));
        }
    }

    #[test]
    fn zamazuje_tylko_pole() {
        // Drobna szachownica: po zamazaniu nie zostają z niej żadne kontrasty.
        let szachownica = |x: u32, y: u32| image::Rgb([if (x / 3 + y / 3).is_multiple_of(2) { 0 } else { 255 }; 3]);
        let przed = RgbImage::from_fn(200, 100, szachownica);
        let mut po = przed.clone();
        zamaz(&mut po, &[Pole { x: 5000, y: 0, w: 5000, h: 5000 }]);
        for (x, y, p) in po.enumerate_pixels() {
            if x >= 100 && y < 50 {
                assert!((90..=165).contains(&p[0]), "{x},{y}: {}", p[0]);
            } else {
                assert_eq!(p, przed.get_pixel(x, y));
            }
        }
        // Pole przy samej krawędzi i mniejsze niż punkt.
        zamaz(&mut po, &[Pole { x: 9999, y: 9999, w: 1, h: 1 }]);
    }

    #[test]
    fn powtorki_ramek() {
        let v = bez_powtorek(vec![[0.0, 0.0, 10.0, 10.0, 0.5], [1.0, 0.0, 11.0, 10.0, 0.9], [2.0, 2.0, 5.0, 4.0, 0.4]]);
        assert_eq!(v.iter().map(|r| r[4]).collect::<Vec<_>>(), [0.9, 0.4]);
        assert_eq!(na_pole(&[-5.0, 0.0, 50.0, 20.0, 1.0], 0.0, (100, 100)), Some(Pole { x: 0, y: 0, w: 5000, h: 2000 }));
    }
}
