//! Mapa Google ze zdjęć w folderach. Oryginały są tylko czytane.

mod dostep;
mod hosting;
mod serwer;
mod skan;
mod stan;
mod strona;
mod wspolna;
mod wysylka;
mod zamaz;

use skan::Zgody;
use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode, Stdio};

const POMOC: &str = "\
geo-mapa                                       okno wyboru folderu, dalej jak niżej
geo-mapa <folder>                              najprościej: folder ze zdjęciami albo gotowa mapa;
                                               zrobi mapę w ~/Geo-mapa/<nazwa> i otworzy ją w przeglądarce

geo-mapa wyslij <folder-mapy>                  strona do internetu (Firebase Hosting), najpierw pyta o zgodę
geo-mapa wspolna <wiadro> [folder-mapy]         wspólna mapa kilku osób: udostępnia tę mapę albo dołącza do istniejącej
geo-mapa skanuj <folder-zdjęć> <folder-mapy>   nowe i zmienione zdjęcia trafiają na mapę
geo-mapa edytuj <folder-mapy> [port]           ustawianie pozycji w przeglądarce (domyślnie port 47400)
geo-mapa buduj  <folder-mapy>                  strona od nowa, np. po zmianie ustawienia.json
geo-mapa --version                             numer wersji programu

Do skanuj można dodać na końcu:
  --nowe-zrodlo   folder zdjęć został przeniesiony, mapa ma zostać ta sama
  --wyczysc       folder zdjęć jest pusty i mapa też ma być pusta

Folder zdjęć: każdy podfolder to kategoria, foldery w nim to podkategorie.
Zdjęcia leżące wprost w wybranym folderze dostają kategorię z jego nazwy.
Na serwer wysyłasz tylko <folder-mapy>/strona.";

const PORT: u16 = 47400;

/// Numer paczki, np. `v2027.1`. Każda paczka dla kogoś dostaje następny (`version` w Cargo.toml).
pub const WERSJA: &str = concat!("v", env!("CARGO_PKG_VERSION_MAJOR"), ".", env!("CARGO_PKG_VERSION_MINOR"));

/// Sam folder: gotową mapę otwiera, a z folderu zdjęć najpierw ją robi.
fn otworz(folder: &Path) -> Result<(), String> {
    if folder.join("stan.json").is_file() {
        return serwer::edytuj(folder, PORT, true);
    }
    if !folder.is_dir() {
        return Err(format!("nie ma folderu {} – podaj pełną ścieżkę albo uruchom sam program i wybierz folder w oknie", folder.display()));
    }
    let zdjecia = folder.canonicalize().map_err(|e| format!("{}: {e}", folder.display()))?;
    let nazwa = zdjecia.file_name().ok_or("wskaż folder ze zdjęciami")?;
    let dom = std::env::home_dir().ok_or("nie znam folderu domowego")?;
    let mapa = match wspolna_mapa()? {
        Some(m) => {
            println!("Zdjęcia trafią na wspólną mapę: {}", m.display());
            m
        }
        None => wolna_mapa(&dom.join("Geo-mapa"), &nazwa.to_string_lossy(), &zdjecia)?,
    };
    skan::skanuj(&zdjecia, &mapa, Zgody::default())?;
    println!("Strona na serwer: {}", mapa.join("strona").display());
    serwer::edytuj(&mapa, PORT, true)
}

/// Kto ma wspólną mapę, ten dokłada zdjęcia do niej, z dowolnego folderu.
fn wspolna_mapa() -> Result<Option<PathBuf>, String> {
    let mapy = std::env::home_dir().ok_or("nie znam folderu domowego")?.join("Geo-mapa");
    let foldery = std::fs::read_dir(&mapy).into_iter().flatten().flatten();
    let mut wspolne: Vec<PathBuf> = foldery.map(|f| f.path()).filter(|p| wspolna::jest(p)).collect();
    match wspolne.len() {
        0 => {
            // Nowy komputer z plikiem dostępu dołącza sam.
            let Some(d) = dostep::znajdz()? else { return Ok(None) };
            let mapa = mapy.join("Wspolna");
            println!("Pobieram wspólną mapę…");
            wspolna::dolacz(&mapa, &d.wiadro)?;
            Ok(Some(mapa))
        }
        1 => Ok(wspolne.pop()),
        _ => Err(format!("w {} jest kilka wspólnych map – otwórz folder jednej z nich", mapy.display())),
    }
}

/// Dwa foldery zdjęć o tej samej nazwie dostają osobne mapy: `Wakacje`, `Wakacje-2`…
fn wolna_mapa(mapy: &Path, nazwa: &str, zdjecia: &Path) -> Result<PathBuf, String> {
    let mut n = 1;
    loop {
        let mapa = mapy.join(if n == 1 { nazwa.to_string() } else { format!("{nazwa}-{n}") });
        if !mapa.join("stan.json").exists() {
            return Ok(mapa);
        }
        match stan::wczytaj(&mapa)?.zrodlo {
            Some(z) if z != zdjecia => println!("{} to mapa z innego folderu: {}", mapa.display(), z.display()),
            _ => return Ok(mapa),
        }
        n += 1;
    }
}

pub fn buduj(mapa: &Path) -> Result<(), String> {
    stan::wczytaj(mapa)?;
    let _blokada = stan::zablokuj(mapa)?;
    strona::buduj(mapa, &stan::wczytaj(mapa)?)
}

/// Systemowe okno wyboru folderu. `None`: anulowane albo brak programu, który je pokaże.
fn wybierz_folder(wspolna: bool) -> Option<PathBuf> {
    let tytul = if wspolna {
        "Dodaj folder ze zdjęciami. Anuluj otwiera mapę bez dodawania"
    } else {
        "Wybierz folder ze zdjęciami (podfoldery to kategorie)"
    };
    let dom = std::env::home_dir().unwrap_or_default();
    let mac = format!("POSIX path of (choose folder with prompt \"{tytul}\")");
    let okna: Vec<(&str, Vec<&OsStr>)> = if cfg!(target_os = "macos") {
        vec![("osascript", vec!["-e".as_ref(), mac.as_ref()])]
    } else {
        vec![
            ("kdialog", vec!["--title".as_ref(), tytul.as_ref(), "--getexistingdirectory".as_ref(), dom.as_ref()]),
            ("zenity", vec!["--file-selection".as_ref(), "--directory".as_ref(), "--title".as_ref(), tytul.as_ref()]),
        ]
    };
    // Następny program tylko wtedy, gdy poprzedniego nie ma; anulowanie kończy wybór.
    let wynik = okna.iter().find_map(|(program, args)| Command::new(program).args(args).stderr(Stdio::null()).output().ok())?;
    let folder = String::from_utf8(wynik.stdout).ok()?;
    let folder = folder.trim_end_matches(['\r', '\n']);
    (wynik.status.success() && !folder.is_empty()).then(|| folder.into())
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    println!("Geo-mapa {WERSJA}");
    let wynik = match args[..] {
        ["--version"] => Ok(()),
        ["skanuj", zdjecia, mapa, ref opcje @ ..] if opcje.iter().all(|o| ["--nowe-zrodlo", "--wyczysc"].contains(o)) => {
            let zgody = Zgody { nowe_zrodlo: opcje.contains(&"--nowe-zrodlo"), wyczysc: opcje.contains(&"--wyczysc") };
            skan::skanuj(Path::new(zdjecia), Path::new(mapa), zgody)
        }
        ["wspolna", wiadro, ref reszta @ ..] if reszta.len() < 2 => {
            let mapa = reszta.first().map(PathBuf::from).or_else(|| Some(std::env::home_dir()?.join("Geo-mapa/Wspolna")));
            mapa.ok_or("nie znam folderu domowego".into())
                .and_then(|m| wspolna::dolacz(&m, wiadro).map(|_| println!("Wspólna mapa jest gotowa: {}", m.display())))
        }
        ["wyslij", mapa] => wysylka::wyslij(Path::new(mapa)),
        ["buduj", mapa] => buduj(Path::new(mapa)),
        ["edytuj", mapa] => serwer::edytuj(Path::new(mapa), PORT, false),
        ["edytuj", mapa, port] => match port.parse() {
            Ok(p) => serwer::edytuj(Path::new(mapa), p, false),
            Err(_) => Err(format!("Zły numer portu: {port}")),
        },
        [folder] if !folder.starts_with('-') && !["skanuj", "edytuj", "buduj", "wyslij", "wspolna"].contains(&folder) => {
            otworz(Path::new(folder))
        }
        [] => match wspolna_mapa() {
            Err(e) => Err(e),
            Ok(wspolna) => match (wybierz_folder(wspolna.is_some()), wspolna) {
                (Some(folder), _) => otworz(&folder),
                (None, Some(mapa)) => {
                    println!("Nie dodano zdjęć, otwieram wspólną mapę.");
                    otworz(&mapa)
                }
                (None, None) => {
                    eprintln!("Nie wybrano folderu.\n\n{POMOC}");
                    return ExitCode::from(2);
                }
            },
        },
        _ => {
            eprintln!("{POMOC}");
            return ExitCode::from(2);
        }
    };
    match wynik {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("Błąd: {e}");
            ExitCode::FAILURE
        }
    }
}
