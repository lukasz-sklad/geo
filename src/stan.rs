//! Pliki folderu mapy: `stan.json` (zdjęcia, pozycje, kolory) i `ustawienia.json` (edytuje użytkownik).

use serde::{de::DeserializeOwned, Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use crate::skan::{jest_plik, kategorie};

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

#[derive(Serialize, Deserialize, Clone, PartialEq, Debug)]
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
    /// Skrót wyglądu: podobny dla tego samego zdjęcia w innym rozmiarze albo jakości.
    #[serde(default)]
    pub odcisk: Option<u64>,
}

/// Prostokąt do zamazania w dziesięciotysięcznych częściach zdjęcia, więc pasuje do każdego rozmiaru.
#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Debug)]
pub struct Pole {
    pub x: u16,
    pub y: u16,
    pub w: u16,
    pub h: u16,
}

impl Pole {
    pub fn poprawne(&self) -> bool {
        let miesci = |a: u16, d: u16| d > 0 && u32::from(a) + u32::from(d) <= 10_000;
        miesci(self.x, self.w) && miesci(self.y, self.h)
    }

    fn zawiera_srodek(&self, p: &Pole) -> bool {
        let w = |a: u16, d: u16, b: u16, e: u16| {
            let srodek = 2 * u32::from(b) + u32::from(e);
            (2 * u32::from(a)..=2 * (u32::from(a) + u32::from(d))).contains(&srodek)
        };
        w(self.x, self.w, p.x, p.w) && w(self.y, self.h, p.y, p.h)
    }
}

#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Default, Debug)]
#[serde(rename_all = "lowercase")]
pub enum Tryb {
    /// Tak jak ustawiono dla wszystkich zdjęć.
    #[default]
    Ogolny,
    Tak,
    Nie,
}

#[derive(Serialize, Deserialize, Clone, PartialEq, Default, Debug)]
pub struct Zamazanie {
    /// `None`: zdjęcie nie było jeszcze sprawdzone.
    pub pola: Option<Vec<Pole>>,
    pub tryb: Tryb,
    /// Pola poprawione przez człowieka; samo wykrywanie już ich nie zmienia.
    pub reczne: bool,
}

/// Poprawka człowieka przy jednym zdjęciu. Zmiany, a nie cała lista: okno edytora może nie znać pól, które
/// w międzyczasie znalazł program albo dodała druga osoba, i nie może ich skasować.
#[derive(Deserialize, Default)]
#[serde(default)]
pub struct Poprawka {
    pub dodaj: Vec<Pole>,
    pub usun: Vec<Pole>,
    /// Dodać też to, co znajdzie program.
    pub szukaj: bool,
    pub tryb: Option<Tryb>,
    /// Wynik wykrywania. Potrzebny przy `szukaj` i przy zdjęciu, które nie było jeszcze sprawdzone.
    #[serde(skip)]
    pub wykryte: Option<Vec<Pole>>,
}

impl Poprawka {
    pub fn zmienia_pola(&self) -> bool {
        self.szukaj || !self.dodaj.is_empty() || !self.usun.is_empty()
    }

    /// Limit dotyczy tylko dodawania: po scaleniu zmian dwóch osób pól może być więcej i trzeba móc je zdjąć.
    pub fn za_duzo(&self, jest: usize) -> bool {
        !self.dodaj.is_empty() && jest + self.dodaj.len() > 300
    }
}

/// Plik z folderu na tym komputerze (wspólna mapa ma też zdjęcia, których tu nie ma).
#[derive(Serialize, Deserialize, Clone, PartialEq, Debug)]
pub struct Lokalny {
    pub id: String,
    pub rozmiar: u64,
    pub zmieniony: Option<i64>,
}

impl Lokalny {
    pub fn wpis(z: &Zdjecie) -> (String, Self) {
        (z.sciezka.clone(), Lokalny { id: z.id.clone(), rozmiar: z.rozmiar, zmieniony: z.zmieniony })
    }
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
#[derive(Serialize, Deserialize, Clone, PartialEq, Debug)]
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

impl Reczna {
    pub fn pusta(&self) -> bool {
        self.punkt.is_none() && self.nazwa.is_empty() && self.tekst.is_empty()
    }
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
    /// Usunięte przyciskiem w edytorze; kolejny skan ich nie przywraca.
    #[serde(default)]
    pub usuniete: Vec<Zdjecie>,
    /// Usunięte na zawsze. Zostaje samo `id`, żeby zdjęcie nie wróciło z folderu ani z drugiego komputera.
    #[serde(default)]
    pub skasowane: BTreeSet<String>,
    /// Zamazywanie twarzy i tablic na wszystkich zdjęciach.
    #[serde(default)]
    pub zamazuj: bool,
    #[serde(default)]
    pub zamazane: BTreeMap<String, Zamazanie>,
    /// Wspólna mapa: ścieżka w folderze zdjęć na tym komputerze i plik, który tam był.
    #[serde(default)]
    pub tutaj: BTreeMap<String, Lokalny>,
    /// Mapa z jednego komputera: `id` zdjęć z prawdziwego podfolderu o nazwie wybranego folderu. Ich ścieżka wygląda
    /// jak ścieżka pliku leżącego wprost, a tylko takie wolno przepisać po zmianie nazwy folderu.
    #[serde(default)]
    pub z_podfolderu: BTreeSet<String>,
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
        if !r.pusta() {
            self.reczne.push(r);
        }
    }

    pub fn usun(&mut self, ids: &[String], usun: bool) {
        let (z, na) = if usun { (&mut self.zdjecia, &mut self.usuniete) } else { (&mut self.usuniete, &mut self.zdjecia) };
        let (przeniesione, zostaja) = std::mem::take(z).into_iter().partition(|x| ids.contains(&x.id));
        *z = zostaja;
        na.extend::<Vec<_>>(przeniesione);
        self.zdjecia.sort_by(|a, b| a.sciezka.cmp(&b.sciezka));
    }

    /// Usuwa na zawsze zdjęcia z kosza, razem z opisem i pozycją. Pliki z `obrazy` kasuje wołający.
    pub fn skasuj(&mut self, ids: &[String]) {
        let (kosz, zostaja): (Vec<_>, Vec<_>) = std::mem::take(&mut self.usuniete).into_iter().partition(|z| ids.contains(&z.id));
        self.usuniete = zostaja;
        self.skasowane.extend(kosz.into_iter().map(|z| z.id));
        self.reczne.retain(|r| !self.skasowane.contains(&r.id));
        self.zamazane.retain(|id, _| !self.skasowane.contains(id));
    }

    pub fn zamazuje(&self, id: &str) -> bool {
        match self.zamazane.get(id).map(|z| z.tryb).unwrap_or_default() {
            Tryb::Ogolny => self.zamazuj,
            Tryb::Tak => true,
            Tryb::Nie => false,
        }
    }

    /// Pola do zamazania na stronie. `None`: zdjęcie czeka na sprawdzenie i klient nie może go jeszcze zobaczyć.
    pub fn pola(&self, id: &str) -> Option<&[Pole]> {
        if self.zamazuje(id) {
            self.zamazane.get(id)?.pola.as_deref()
        } else {
            Some(&[])
        }
    }

    /// Nazwa kopii zależy od pól, bo przeglądarki pamiętają zdjęcia przez tydzień i pokazałyby poprzednią.
    pub fn nazwa_zamazanego(id: &str, pola: &[Pole]) -> Option<String> {
        const WERSJA: &str = "1"; // zmienić razem ze sposobem zamazywania
        if pola.is_empty() {
            return None;
        }
        let t = serde_json::to_string(pola).unwrap_or_default();
        let skrot = Sha256::digest(format!("{WERSJA}{t}"));
        Some(format!("{id}-{}", skrot.iter().take(5).map(|b| format!("{b:02x}")).collect::<String>()))
    }

    /// Nazwa pliku zdjęcia na stronie, bez rozszerzenia. `None`: jeszcze nie na stronę.
    pub fn obraz(&self, id: &str) -> Option<String> {
        let pola = self.pola(id)?;
        Some(Self::nazwa_zamazanego(id, pola).unwrap_or_else(|| id.into()))
    }

    pub fn do_sprawdzenia(&self) -> Vec<String> {
        self.zdjecia.iter().filter(|z| self.pola(&z.id).is_none()).map(|z| z.id.clone()).collect()
    }

    pub fn wykryte(&mut self, id: &str, pola: Vec<Pole>) {
        if self.skasowane.contains(id) {
            return; // usunięte na zawsze w trakcie wykrywania
        }
        let z = self.zamazane.entry(id.into()).or_default();
        if z.pola.is_none() {
            z.pola = Some(pola); // w trakcie wykrywania ktoś mógł zaznaczyć pola sam
        }
    }

    /// Poprawki człowieka. Zaznaczenie pola włącza zamazywanie także wtedy, gdy ogólnie jest wyłączone.
    /// Zwraca, ile miejsc doszło z wykrywania.
    pub fn popraw_zamazanie(&mut self, id: &str, p: Poprawka) -> usize {
        let bylo = self.zamazuje(id);
        let z = self.zamazane.entry(id.into()).or_default();
        let mut znalezione = 0;
        if p.zmienia_pola() {
            // Niesprawdzone zdjęcie po dodaniu ręcznego pola uchodziłoby za sprawdzone, więc dostaje też wykryte.
            let szukaj = p.szukaj || z.pola.is_none();
            let mut pola = z.pola.take().unwrap_or_default();
            for w in p.wykryte.into_iter().flatten().filter(|_| szukaj) {
                if !pola.iter().any(|x| x.zawiera_srodek(&w)) {
                    pola.push(w);
                    znalezione += 1;
                }
            }
            pola.retain(|x| !p.usun.contains(x));
            if !bylo && (!p.dodaj.is_empty() || znalezione > 0) {
                z.tryb = Tryb::Tak;
            }
            for d in p.dodaj {
                if !pola.contains(&d) {
                    pola.push(d);
                }
            }
            (z.pola, z.reczne) = (Some(pola), true);
        }
        z.tryb = p.tryb.unwrap_or(z.tryb);
        znalezione
    }

    /// Pary, które wyglądają na to samo zdjęcie w innym rozmiarze lub jakości. Tylko podpowiedź dla człowieka.
    pub fn powtorki(&self) -> Vec<[&str; 2]> {
        let z: Vec<_> = self.zdjecia.iter().filter_map(|z| Some((z, z.odcisk?))).collect();
        let inny_czas = |a: &Zdjecie, b: &Zdjecie| a.czas.is_some() && b.czas.is_some() && a.czas != b.czas;
        let mut pary = Vec::new();
        for (i, (a, x)) in z.iter().enumerate() {
            pary.extend(z[i + 1..].iter().filter(|(b, y)| (x ^ y).count_ones() <= 3 && !inny_czas(a, b)).map(|(b, _)| [&*a.id, &*b.id]));
        }
        pary
    }

    /// Do v2027.5 zdjęcia leżące wprost w wybranym folderze były zapisane bez jego nazwy. Razem z opisami, bo te po
    /// ponownym eksporcie rozpoznaje się po ścieżce. We wspólnej mapie tylko zdjęcia z folderu tego komputera.
    pub fn dopisz_folder(&mut self, folder: &str, wspolna: bool) {
        let mapa = self.zdjecia.iter().chain(&self.usuniete).filter(|_| !wspolna).map(|z| &z.sciezka);
        let sciezki: HashSet<String> = mapa.chain(self.tutaj.keys()).cloned().collect();
        // Plik z podfolderu o tej samej nazwie też dostaje folder, żeby dwa zdjęcia nie miały jednej ścieżki. Głębsze
        // też, jeśli zajęte są wszystkie płytsze, tak jak w `sciezka_wzgledna`.
        let bez = |p: &str| {
            let mut ostatnia = p;
            while let Some(p) = ostatnia.strip_prefix(folder).and_then(|p| p.strip_prefix('/')).filter(|p| sciezki.contains(*p)) {
                ostatnia = p;
            }
            !ostatnia.contains('/') && sciezki.contains(ostatnia)
        };
        let nasze: HashSet<String> = self.tutaj.iter().filter(|(p, _)| bez(p)).map(|(_, l)| l.id.clone()).collect();
        let zmien = |id: &str, sciezka: &mut String| {
            let tak = bez(sciezka) && (!wspolna || nasze.contains(id));
            if tak {
                *sciezka = format!("{folder}/{sciezka}");
            }
            tak
        };
        for z in self.zdjecia.iter_mut().chain(&mut self.usuniete) {
            if zmien(&z.id, &mut z.sciezka) {
                (z.kategoria, z.podkategoria) = kategorie(&z.sciezka);
            }
        }
        for r in &mut self.reczne {
            zmien(&r.id, &mut r.sciezka);
        }
        let tutaj = std::mem::take(&mut self.tutaj).into_iter();
        self.tutaj = tutaj.map(|(p, l)| (if bez(&p) { format!("{folder}/{p}") } else { p }, l)).collect();
    }

    /// Po przeniesieniu zdjęć do folderu o innej nazwie. Dotyczy tylko plików leżących wprost w folderze:
    /// `z_podfolderu` ma jeszcze zdjęcia ze starego, a `nowe_z_podfolderu` z nowego.
    pub fn zmien_folder(&mut self, stary: &str, nowy: &str, nowe_z_podfolderu: &BTreeSet<String>) {
        for r in &mut self.reczne {
            let Some(plik) = r.sciezka.strip_prefix(stary).and_then(|p| p.strip_prefix('/')).filter(|p| !p.contains('/')) else { continue };
            let sciezka = format!("{nowy}/{plik}");
            let jest = |x: &Zdjecie| x.id == r.id || x.sciezka == r.sciezka;
            let nowe = |x: &Zdjecie| x.sciezka == sciezka && x.czas.is_some() && x.czas == r.czas && !nowe_z_podfolderu.contains(&x.id);
            if !self.z_podfolderu.contains(&r.id) && !self.zdjecia.iter().any(jest) && self.zdjecia.iter().any(nowe) {
                r.sciezka = sciezka;
            }
        }
    }

    /// Wspólna mapa: skan dokłada zdjęcia z folderu tego komputera i niczego nie usuwa. Zwraca liczbę nowych i pominiętych.
    pub fn doloz(&mut self, zrodlo: &Path, lista: Vec<Zdjecie>) -> (usize, usize) {
        let (mut nowe, mut pominiete) = (0, 0);
        let to_samo_zrodlo = self.zrodlo.as_ref().is_none_or(|z| z == zrodlo);
        let tutaj = lista.iter().map(Lokalny::wpis).collect();
        let w_folderze: HashSet<String> = lista.iter().map(|z| z.id.clone()).collect();
        for z in lista {
            if self.skasowane.contains(&z.id) || self.usuniete.iter().any(|x| x.id == z.id) {
                pominiete += 1;
            } else if let Some(x) = self.zdjecia.iter_mut().find(|x| x.id == z.id) {
                x.odcisk = x.odcisk.or(z.odcisk);
                // Kategorię zmienia tylko przeniesienie pliku tam, skąd zdjęcie trafiło na mapę.
                let stad = to_samo_zrodlo && self.tutaj.get(&x.sciezka).is_some_and(|l| l.id == z.id);
                // Do v2027.5 zdjęcia leżące wprost w wybranym folderze trafiały do „Bez kategorii”.
                let bez_folderu = !x.sciezka.contains('/');
                if x.sciezka != z.sciezka && (bez_folderu || stad && !jest_plik(zrodlo, &x.sciezka)) {
                    *x = Zdjecie { odcisk: x.odcisk, ..z };
                }
            } else {
                // Ten sam plik zapisany od nowa, np. po poprawkach w Lightroomie, zastępuje poprzednią wersję.
                // Tylko nasz: ta sama ścieżka i czas na innym komputerze to może być inne zdjęcie.
                let nasza = |x: &Zdjecie| to_samo_zrodlo && self.tutaj.get(&x.sciezka).is_some_and(|l| l.id == x.id);
                let ta_sama = |x: &Zdjecie| x.sciezka == z.sciezka && x.czas.is_some() && x.czas == z.czas;
                let stara = |x: &&Zdjecie| ta_sama(x) && nasza(x) && !w_folderze.contains(&x.id);
                if let Some(id) = self.zdjecia.iter().find(stara).map(|x| x.id.clone()) {
                    self.usun(&[id], true);
                } else {
                    nowe += 1;
                }
                self.zdjecia.push(z);
            }
        }
        self.tutaj = tutaj;
        self.zdjecia.sort_by(|a, b| a.sciezka.cmp(&b.sciezka));
        (nowe, pominiete)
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

#[derive(Serialize, Deserialize, Default, Clone, PartialEq, Debug)]
#[serde(default, deny_unknown_fields)]
pub struct Ustawienia {
    pub tytul: String,
    pub klucz_google: String,
    /// Adres, pod którym leży `strona`, np. `https://example.org/mapa`. Do linków w KML i CSV; pusty: adres Firebase.
    pub adres_strony: String,
    /// Identyfikator projektu Google, w którym działa Firebase Hosting.
    pub projekt_firebase: String,
}

pub fn czytaj<T: DeserializeOwned>(p: &Path) -> Result<T, String> {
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

pub fn zapisz_ustawienia(mapa: &Path, u: &Ustawienia) -> Result<(), String> {
    zapisz_plik(&mapa.join("ustawienia.json"), &serde_json::to_vec_pretty(u).map_err(|e| e.to_string())?)
}

pub fn ustawienia(mapa: &Path) -> Result<Ustawienia, String> {
    let p = mapa.join("ustawienia.json");
    if !p.exists() {
        let u = Ustawienia { tytul: "Mapa zdjęć".into(), ..Default::default() };
        zapisz_ustawienia(mapa, &u)?;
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
            odcisk: None,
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
    fn zdjecie_bez_folderu_dostaje_go_przy_ponownym_dodaniu() {
        let p = Punkt::poprawny(52.0, 21.0);
        let mut s = Stan { zdjecia: vec![z("1", "a.jpg", "t")], ..Default::default() };
        s.ustaw(&["1".into()], p);
        s.opisz("1", "Ławka", "opis");
        // Także z innego folderu niż poprzednio, np. wyższego.
        s.zrodlo = Some("/inny".into());
        assert_eq!(s.doloz(Path::new("/lukasz"), vec![z("1", "lukasz/a.jpg", "t")]), (0, 0));
        s.odswiez_reczne();
        let x = s.zdjecia[0].clone();
        assert_eq!((x.sciezka.as_str(), s.pozycja(&x), s.nazwa(&x), s.tekst(&x)), ("lukasz/a.jpg", p, "Ławka", "opis"));
        // Zdjęcie, które ma już folder, zostaje w nim.
        s.doloz(Path::new("/drugi"), vec![z("1", "drugi/a.jpg", "t")]);
        assert_eq!(s.zdjecia[0].sciezka, "lukasz/a.jpg");
    }

    #[test]
    fn zamazywanie_ogolne_i_przy_zdjeciu() {
        let p = vec![Pole { x: 1, y: 2, w: 3, h: 4 }];
        let mut s = Stan { zdjecia: vec![z("a1", "a.jpg", "t"), z("a2", "b.jpg", "t")], ..Default::default() };
        assert_eq!((s.obraz("a1"), s.do_sprawdzenia().len()), (Some("a1".into()), 0));
        // Włączone: dopóki zdjęcie nie jest sprawdzone, nie ma go na stronie.
        s.zamazuj = true;
        assert_eq!((s.obraz("a1"), s.do_sprawdzenia().len()), (None, 2));
        s.wykryte("a1", p.clone());
        s.wykryte("a2", vec![]);
        let nazwa = s.obraz("a1").unwrap();
        assert!(nazwa.starts_with("a1-") && s.obraz("a2").unwrap() == "a2" && s.do_sprawdzenia().is_empty());
        let tryb = |t| Poprawka { tryb: Some(t), ..Default::default() };
        s.popraw_zamazanie("a1", tryb(Tryb::Nie));
        assert_eq!(s.obraz("a1").unwrap(), "a1");
        // Ręczne pole działa bez ustawienia ogólnego, a wykrywanie go nie zastąpi.
        s.zamazuj = false;
        s.popraw_zamazanie("a2", Poprawka { dodaj: p.clone(), ..Default::default() });
        s.wykryte("a2", vec![]);
        assert_eq!((s.zamazane["a2"].tryb, s.pola("a2")), (Tryb::Tak, Some(&p[..])));
        // Inne pola to inna nazwa pliku.
        s.popraw_zamazanie("a1", Poprawka { dodaj: vec![Pole { x: 2, ..p[0] }], usun: p.clone(), ..tryb(Tryb::Tak) });
        assert_eq!(s.pola("a1").unwrap(), [Pole { x: 2, ..p[0] }]);
        assert_ne!(s.obraz("a1").unwrap(), nazwa);
        assert!(!Pole { x: 9000, y: 0, w: 1001, h: 1 }.poprawne() && !Pole { x: 0, y: 0, w: 0, h: 1 }.poprawne());
    }

    #[test]
    fn reczne_pole_nie_kasuje_wykrytych() {
        let pole = |x| Pole { x, y: 0, w: 100, h: 100 };
        let dodaj = |x| Poprawka { dodaj: vec![pole(x)], ..Default::default() };
        let mut s = Stan { zdjecia: vec![z("a1", "a.jpg", "t"), z("a2", "b.jpg", "t")], zamazuj: true, ..Default::default() };
        assert!(dodaj(1).za_duzo(300) && !dodaj(1).za_duzo(299));
        assert!(!Poprawka { usun: vec![pole(1)], tryb: Some(Tryb::Nie), ..Default::default() }.za_duzo(400));
        // Program skończył szukać, gdy okno było już otwarte bez ramek.
        s.wykryte("a1", vec![pole(1000), pole(2000)]);
        assert_eq!(s.popraw_zamazanie("a1", dodaj(5000)), 0);
        assert_eq!(s.pola("a1").unwrap(), [pole(1000), pole(2000), pole(5000)]);
        // Zdjęcie jeszcze niesprawdzone: razem z ręcznym polem dostaje wykryte.
        let p = Poprawka { wykryte: Some(vec![pole(1000)]), ..dodaj(5000) };
        assert_eq!((s.popraw_zamazanie("a2", p), s.pola("a2").unwrap()), (1, &[pole(1000), pole(5000)][..]));
        // Ponowne szukanie nie powtarza zaznaczonych miejsc, a zdjęte pole wraca tylko na życzenie.
        s.popraw_zamazanie("a2", Poprawka { usun: vec![pole(1000)], wykryte: Some(vec![pole(1000)]), ..Default::default() });
        assert_eq!(s.pola("a2").unwrap(), [pole(5000)]);
        let szukaj = Poprawka { szukaj: true, wykryte: Some(vec![pole(1000), pole(5010)]), ..Default::default() };
        assert_eq!((s.popraw_zamazanie("a2", szukaj), s.pola("a2").unwrap()), (1, &[pole(5000), pole(1000)][..]));
        // Wykrywanie, które skończyło się po usunięciu na zawsze, niczego nie zapisuje.
        s.usun(&["a1".into()], true);
        s.skasuj(&["a1".into()]);
        s.wykryte("a1", vec![pole(1)]);
        assert!(!s.zamazane.contains_key("a1"));
    }

    #[test]
    fn dopisany_folder_na_kilku_poziomach() {
        let sciezki = |s: &Stan| s.zdjecia.iter().map(|z| z.sciezka.clone()).collect::<Vec<_>>();
        let mapa =
            |p: &[&str]| Stan { zdjecia: p.iter().enumerate().map(|(i, p)| z(&i.to_string(), p, "t")).collect(), ..Default::default() };
        let mut s = mapa(&["a.jpg", "f/a.jpg", "f/f/a.jpg", "f/f/f/f/a.jpg"]);
        for _ in 0..2 {
            s.dopisz_folder("f", false);
            assert_eq!(sciezki(&s), ["f/a.jpg", "f/f/a.jpg", "f/f/f/a.jpg", "f/f/f/f/a.jpg"]);
        }
        let mut s = mapa(&["a.jpg", "f/f/a.jpg"]);
        s.dopisz_folder("f", false);
        assert_eq!(sciezki(&s), ["f/a.jpg", "f/f/a.jpg"]);
    }

    #[test]
    fn dopisany_folder_i_ponowny_eksport_naraz() {
        for wspolna in [false, true] {
            let mut s = Stan { zdjecia: vec![z("1", "a.jpg", "t"), z("2", "b.jpg", "t2")], ..Default::default() };
            s.zrodlo = Some("/lukasz".into());
            s.tutaj = [Lokalny::wpis(&s.zdjecia[0])].into();
            s.opisz("1", "Ławka", "");
            s.opisz("2", "Cudza", "");
            s.dopisz_folder("lukasz", wspolna);
            // We wspólnej mapie zdjęcie z innego komputera zostaje bez zmian.
            let sciezki: Vec<_> = s.zdjecia.iter().chain(&s.usuniete).map(|z| z.sciezka.as_str()).collect();
            assert_eq!(sciezki, ["lukasz/a.jpg", if wspolna { "b.jpg" } else { "lukasz/b.jpg" }]);
            assert_eq!((s.zdjecia[0].kategoria.as_str(), s.tutaj.contains_key("lukasz/a.jpg")), ("lukasz", true));
            // Nowy eksport tego samego pliku zastępuje stary i przejmuje opis.
            let nowy = z("3", "lukasz/a.jpg", "t");
            s.doloz(Path::new("/lukasz"), vec![nowy.clone()]);
            s.odswiez_reczne();
            assert_eq!((s.nazwa(&nowy), s.zdjecia.len(), s.usuniete[0].id.as_str()), ("Ławka", 2, "1"));
        }
    }

    #[test]
    fn dopisany_folder_nie_laczy_dwoch_zdjec() {
        let mut s =
            Stan { zdjecia: vec![z("1", "a.jpg", "t"), z("2", "lukasz/a.jpg", "t"), z("3", "lukasz/b.jpg", "t")], ..Default::default() };
        s.tutaj = s.zdjecia.iter().map(Lokalny::wpis).collect();
        s.opisz("2", "Druga", "");
        for _ in 0..2 {
            s.dopisz_folder("lukasz", false);
            let sciezki: Vec<_> = s.zdjecia.iter().map(|z| z.sciezka.as_str()).collect();
            assert_eq!(sciezki, ["lukasz/a.jpg", "lukasz/lukasz/a.jpg", "lukasz/b.jpg"]);
            assert_eq!((s.tutaj.len(), s.reczne[0].sciezka.as_str()), (3, "lukasz/lukasz/a.jpg"));
        }
    }

    #[test]
    fn zmiana_nazwy_folderu_nie_rusza_podfolderu() {
        let opis = |id: &str| Reczna {
            id: id.into(),
            sciezka: "stary/a.jpg".into(),
            czas: Some("t".into()),
            punkt: None,
            nazwa: "x".into(),
            tekst: String::new(),
        };
        let po = |zdjecia: Vec<Zdjecie>| {
            let mut s = Stan { zdjecia, reczne: vec![opis("1")], ..Default::default() };
            s.zmien_folder("stary", "nowy", &BTreeSet::new());
            s.reczne[0].sciezka.clone()
        };
        assert_eq!(po(vec![z("2", "nowy/a.jpg", "t")]), "nowy/a.jpg");
        assert_eq!(po(vec![z("2", "nowy/a.jpg", "inny")]), "stary/a.jpg");
        assert_eq!(po(vec![z("2", "nowy/a.jpg", "t"), z("3", "stary/a.jpg", "t")]), "stary/a.jpg");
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
