//! Mapa Google ze zdjęć w folderach. Oryginały są tylko czytane.

mod serwer;
mod skan;
mod stan;
mod strona;

use std::path::Path;
use std::process::ExitCode;

const POMOC: &str = "\
geo-mapa <folder>                              najprościej: folder ze zdjęciami albo gotowa mapa;
                                               zrobi mapę w ~/Geo-mapa/<nazwa> i otworzy ją w przeglądarce

geo-mapa skanuj <folder-zdjęć> <folder-mapy>   nowe i zmienione zdjęcia trafiają na mapę
geo-mapa edytuj <folder-mapy> [port]           ustawianie pozycji w przeglądarce (domyślnie port 47400)
geo-mapa buduj  <folder-mapy>                  strona od nowa, np. po zmianie ustawienia.json

Folder zdjęć: każdy podfolder to kategoria, foldery w nim to podkategorie.
Na serwer wysyłasz tylko <folder-mapy>/strona.";

const PORT: u16 = 47400;

/// Sam folder: gotową mapę otwiera, a z folderu zdjęć najpierw ją robi.
fn otworz(folder: &Path) -> Result<(), String> {
    if folder.join("stan.json").is_file() {
        return serwer::edytuj(folder, PORT, true);
    }
    let zdjecia = folder.canonicalize().map_err(|e| format!("{}: {e}", folder.display()))?;
    let nazwa = zdjecia.file_name().ok_or("wskaż folder ze zdjęciami")?;
    let dom = std::env::home_dir().ok_or("nie znam folderu domowego")?;
    let mapa = dom.join("Geo-mapa").join(nazwa);
    skan::skanuj(&zdjecia, &mapa)?;
    println!("Strona na serwer: {}", mapa.join("strona").display());
    serwer::edytuj(&mapa, PORT, true)
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    let wynik = match args[..] {
        ["skanuj", zdjecia, mapa] => skan::skanuj(Path::new(zdjecia), Path::new(mapa)),
        ["buduj", mapa] => stan::wczytaj(Path::new(mapa)).and_then(|s| strona::buduj(Path::new(mapa), &s)),
        ["edytuj", mapa] => serwer::edytuj(Path::new(mapa), PORT, false),
        ["edytuj", mapa, port] => match port.parse() {
            Ok(p) => serwer::edytuj(Path::new(mapa), p, false),
            Err(_) => Err(format!("Zły numer portu: {port}")),
        },
        [folder] if !folder.starts_with('-') && !["skanuj", "edytuj", "buduj"].contains(&folder) => otworz(Path::new(folder)),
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
