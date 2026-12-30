//! Pliki folderu mapy: `stan.json` (zdjęcia, pozycje, kolory) i `ustawienia.json` (edytuje użytkownik).

use serde::{de::DeserializeOwned, Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Debug)]
pub struct Punkt {
    pub lat: f64,
    pub lng: f64,
}

impl Punkt {
    /// 0,0 zapisują aparaty bez sygnału GPS, więc to też brak pozycji.
    pub fn poprawny(lat: f64, lng: f64) -> Option<Self> {
        let ok = (-90.0..=90.0).contains(&lat) && (-180.0..=180.0).contains(&lng) && (lat, lng) != (0.0, 0.0);
        ok.then_some(Punkt { lat, lng })
    }
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct Zdjecie {
    /// Początek SHA-256 treści pliku.
    pub id: String,
    /// Ścieżka względem folderu zdjęć, zawsze z `/`.
    pub sciezka: String,
    pub kategoria: String,
    pub podkategoria: String,
    pub czas: Option<String>,
    pub gps: Option<Punkt>,
    pub rozmiar: u64,
    /// Nanosekundy od 1970 (wcześniej: ujemne). `None`: system nie podał czasu, plik zawsze czytamy od nowa.
    pub zmieniony: Option<i64>,
}

impl Zdjecie {
    pub fn nazwa(&self) -> &str {
        self.sciezka.rsplit('/').next().unwrap_or(&self.sciezka)
    }
    pub fn grupa(&self) -> String {
        format!("{}/{}", self.kategoria, self.podkategoria)
    }
}

/// To, co użytkownik wpisał sam: pozycja, nazwa i tekst. Zostaje także wtedy, gdy zdjęcia chwilowo nie ma w folderze.
#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct Reczna {
    pub id: String,
    pub sciezka: String,
    pub czas: Option<String>,
    pub punkt: Option<Punkt>,
    /// Pusta: pokazujemy nazwę pliku.
    #[serde(default)]
    pub nazwa: String,
    #[serde(default)]
    pub tekst: String,
}

#[derive(Serialize, Deserialize, Default)]
pub struct Stan {
    /// Pełna ścieżka folderu zdjęć, z którego powstała mapa. Nie trafia na stronę.
    #[serde(default)]
    pub zrodlo: Option<PathBuf>,
    pub zdjecia: Vec<Zdjecie>,
    pub reczne: Vec<Reczna>,
    /// Kolor grupy `kategoria/podkategoria`; raz nadany nie zmienia się po dołożeniu folderów.
    pub kolory: BTreeMap<String, String>,
}

impl Stan {
    /// Ręczna pozycja ma pierwszeństwo przed GPS. Po ponownym eksporcie z Lightrooma treść pliku jest inna,
    /// dlatego pasuje też ta sama ścieżka z tym samym czasem wykonania.
    pub fn pozycja(&self, z: &Zdjecie) -> Option<Punkt> {
        self.reczna(z).or(z.gps)
    }

    pub fn reczna(&self, z: &Zdjecie) -> Option<Punkt> {
        self.wpis(z)?.punkt
    }

    pub fn wpis(&self, z: &Zdjecie) -> Option<&Reczna> {
        self.reczne.iter().find(|r| r.id == z.id).or_else(|| self.reczne.iter().find(|r| pasuje_po_eksporcie(r, z)))
    }

    /// `None` cofa ręczną pozycję (zostaje GPS ze zdjęcia, jeśli jest).
    pub fn ustaw(&mut self, ids: &[String], punkt: Option<Punkt>) {
        for id in ids {
            self.zmien(id, |r| r.punkt = punkt);
        }
    }

    pub fn opisz(&mut self, id: &str, nazwa: &str, tekst: &str) {
        self.zmien(id, |r| {
            r.nazwa = nazwa.trim().into();
            r.tekst = tekst.trim().into();
        });
    }

    fn zmien(&mut self, id: &str, zmiana: impl FnOnce(&mut Reczna)) {
        let Some(z) = self.zdjecia.iter().find(|z| z.id == id).cloned() else { return };
        let stary = self.wpis(&z).cloned();
        self.reczne.retain(|r| r.id != z.id && !pasuje_po_eksporcie(r, &z));
        let (nazwa, tekst) = stary.as_ref().map_or_else(Default::default, |r| (r.nazwa.clone(), r.tekst.clone()));
        let mut r = Reczna { id: z.id, sciezka: z.sciezka, czas: z.czas, punkt: stary.and_then(|r| r.punkt), nazwa, tekst };
        zmiana(&mut r);
        if r.punkt.is_some() || !r.nazwa.is_empty() || !r.tekst.is_empty() {
            self.reczne.push(r);
        }
    }

    /// Nazwa do pokazania: wpisana albo nazwa pliku.
    pub fn nazwa<'a>(&'a self, z: &'a Zdjecie) -> &'a str {
        self.wpis(z).map(|r| r.nazwa.as_str()).filter(|n| !n.is_empty()).unwrap_or_else(|| z.nazwa())
    }

    pub fn tekst(&self, z: &Zdjecie) -> &str {
        self.wpis(z).map_or("", |r| &r.tekst)
    }

    /// Po skanie ręczne pozycje dostają bieżące `id` i ścieżkę, żeby przetrwały kolejne przeniesienie albo eksport.
    pub fn odswiez_reczne(&mut self) {
        for z in &self.zdjecia {
            let r = match self.reczne.iter().position(|r| r.id == z.id) {
                Some(i) => Some(i),
                None => self.reczne.iter().position(|r| pasuje_po_eksporcie(r, z) && !self.zdjecia.iter().any(|x| x.id == r.id)),
            };
            if let Some(i) = r {
                self.reczne[i].id = z.id.clone();
                self.reczne[i].sciezka = z.sciezka.clone();
            }
        }
    }

    pub fn nadaj_kolory(&mut self) {
        const PALETA: [&str; 12] = [
            "#2563eb", "#dc2626", "#16a34a", "#f59e0b", "#9333ea", "#0891b2", "#db2777", "#65a30d", "#ea580c", "#4f46e5", "#0d9488",
            "#a16207",
        ];
        for z in &self.zdjecia {
            let n = self.kolory.len();
            self.kolory.entry(z.grupa()).or_insert_with(|| PALETA[n % PALETA.len()].into());
        }
    }
}

fn pasuje_po_eksporcie(r: &Reczna, z: &Zdjecie) -> bool {
    r.czas.is_some() && r.czas == z.czas && r.sciezka == z.sciezka
}

#[derive(Serialize, Deserialize, Default)]
#[serde(default, deny_unknown_fields)]
pub struct Ustawienia {
    pub tytul: String,
    pub klucz_google: String,
    /// Adres, pod którym leży `strona`, np. `https://example.org/mapa`. Do linków w KML i CSV; pusty: adres Firebase.
    pub adres_strony: String,
    /// Identyfikator projektu Google, w którym działa Firebase Hosting.
    pub projekt_firebase: String,
}

fn czytaj<T: DeserializeOwned>(p: &Path) -> Result<T, String> {
    let t = fs::read(p).map_err(|e| format!("{}: {e}", p.display()))?;
    serde_json::from_slice(&t).map_err(|e| format!("{}: {e}", p.display()))
}

/// Zapis przez plik tymczasowy, żeby przerwanie nie zniszczyło ręcznie ustawionych pozycji.
pub fn zapisz_plik(p: &Path, tresc: &[u8]) -> Result<(), String> {
    // Osobny plik dla każdego zapisu: dwie kopie zdjęcia mogą równocześnie zapisywać ten sam wariant.
    static NUMER: AtomicU64 = AtomicU64::new(0);
    let tmp = p.with_extension(format!("{}-{}.tmp", std::process::id(), NUMER.fetch_add(1, Ordering::Relaxed)));
    fs::write(&tmp, tresc).and_then(|_| fs::rename(&tmp, p)).map_err(|e| {
        let _ = fs::remove_file(&tmp);
        format!("{}: {e}", p.display())
    })
}

/// Blokada mapy między procesami (skan i edytor) na czas odczytu, zmiany i zapisu. Zwalnia ją zamknięcie pliku.
pub fn zablokuj(mapa: &Path) -> Result<fs::File, String> {
    let p = mapa.join("blokada");
    let f = fs::File::create(&p).map_err(|e| format!("{}: {e}", p.display()))?;
    f.lock().map_err(|e| format!("{}: {e}", p.display()))?;
    Ok(f)
}

pub fn wczytaj(mapa: &Path) -> Result<Stan, String> {
    czytaj(&mapa.join("stan.json"))
}

pub fn zapisz(mapa: &Path, s: &Stan) -> Result<(), String> {
    zapisz_plik(&mapa.join("stan.json"), &serde_json::to_vec_pretty(s).map_err(|e| e.to_string())?)
}

pub fn ustawienia(mapa: &Path) -> Result<Ustawienia, String> {
    let p = mapa.join("ustawienia.json");
    if !p.exists() {
        let u = Ustawienia { tytul: "Mapa zdjęć".into(), ..Default::default() };
        zapisz_plik(&p, &serde_json::to_vec_pretty(&u).map_err(|e| e.to_string())?)?;
    }
    czytaj(&p)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn z(id: &str, sciezka: &str, czas: &str) -> Zdjecie {
        Zdjecie {
            id: id.into(),
            sciezka: sciezka.into(),
            kategoria: "A".into(),
            podkategoria: String::new(),
            czas: Some(czas.into()),
            gps: Punkt::poprawny(50.0, 19.0),
            rozmiar: 1,
            zmieniony: Some(1),
        }
    }

    #[test]
    fn reczna_pozycja_przetrwa_przeniesienie_i_ponowny_eksport() {
        let p = Punkt::poprawny(52.0, 21.0);
        let mut s = Stan { zdjecia: vec![z("1", "A/a.jpg", "t1")], ..Default::default() };
        s.ustaw(&["1".into()], p);
        assert_eq!(s.pozycja(&z("1", "B/inna.jpg", "t1")), p);
        assert_eq!(s.pozycja(&z("2", "A/a.jpg", "t1")), p);
        // Inne zdjęcie pod tą samą nazwą nie przejmuje pozycji.
        assert_eq!(s.pozycja(&z("3", "A/a.jpg", "t2")), Punkt::poprawny(50.0, 19.0));
        s.ustaw(&["1".into()], None);
        assert_eq!(s.pozycja(&z("1", "A/a.jpg", "t1")), Punkt::poprawny(50.0, 19.0));
    }

    #[test]
    fn reczna_pozycja_po_eksporcie_a_potem_przeniesieniu() {
        let p = Punkt::poprawny(52.0, 21.0);
        let mut s = Stan { zdjecia: vec![z("1", "A/a.jpg", "t")], ..Default::default() };
        s.ustaw(&["1".into()], p);
        for (id, sciezka) in [("2", "A/a.jpg"), ("2", "B/a.jpg"), ("3", "B/a.jpg")] {
            s.zdjecia = vec![z(id, sciezka, "t")];
            s.odswiez_reczne();
            assert_eq!(s.pozycja(&s.zdjecia[0]), p, "{id} {sciezka}");
        }
        assert_eq!(s.reczne.len(), 1);
    }

    #[test]
    fn opis_i_pozycja_nie_kasuja_sie_nawzajem() {
        let p = Punkt::poprawny(52.0, 21.0);
        let zd = z("1", "A/a.jpg", "t");
        let mut s = Stan { zdjecia: vec![zd.clone()], ..Default::default() };
        s.ustaw(&["1".into()], p);
        s.opisz("1", " Ławka ", "Przy wejściu");
        assert_eq!((s.pozycja(&zd), s.nazwa(&zd), s.tekst(&zd)), (p, "Ławka", "Przy wejściu"));
        s.ustaw(&["1".into()], None);
        assert_eq!((s.reczna(&zd), s.nazwa(&zd)), (None, "Ławka"));
        s.opisz("1", "", "");
        assert_eq!((s.nazwa(&zd), s.reczne.len()), ("a.jpg", 0));
        // Pliki sprzed dodania nazwy i tekstu wczytują się bez zmian.
        let stary: Reczna = serde_json::from_str(r#"{"id":"1","sciezka":"a","czas":null,"punkt":{"lat":1.0,"lng":2.0}}"#).unwrap();
        assert_eq!((stary.punkt, stary.nazwa), (Punkt::poprawny(1.0, 2.0), String::new()));
    }

    #[test]
    fn zle_wspolrzedne() {
        assert!(Punkt::poprawny(0.0, 0.0).is_none());
        assert!(Punkt::poprawny(91.0, 0.0).is_none());
        assert!(Punkt::poprawny(f64::NAN, 1.0).is_none());
    }

    #[test]
    fn kolory_zostaja_po_dolozeniu_folderu() {
        let mut s = Stan { zdjecia: vec![z("1", "M/a.jpg", "t")], ..Default::default() };
        s.nadaj_kolory();
        let przed = s.kolory["A/"].clone();
        let mut nowe = z("2", "0/a.jpg", "t");
        nowe.kategoria = "0".into();
        s.zdjecia.insert(0, nowe);
        s.nadaj_kolory();
        assert_eq!(s.kolory["A/"], przed);
        assert_ne!(s.kolory["0/"], przed);
    }
}
