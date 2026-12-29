//! Mapa Google ze zdjęć w folderach. Oryginały są tylko czytane.

mod serwer;
mod skan;
mod stan;
mod strona;

use std::path::Path;
use std::process::ExitCode;

const POMOC: &str = "\
geo-mapa skanuj <folder-zdjęć> <folder-mapy>   nowe i zmienione zdjęcia trafiają na mapę
geo-mapa edytuj <folder-mapy> [port]           ustawianie pozycji w przeglądarce (domyślnie port 47400)
geo-mapa buduj  <folder-mapy>                  strona od nowa, np. po zmianie ustawienia.json

Folder zdjęć: każdy podfolder to kategoria, foldery w nim to podkategorie.
Na serwer wysyłasz tylko <folder-mapy>/strona.";

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    let wynik = match args[..] {
        ["skanuj", zdjecia, mapa] => skan::skanuj(Path::new(zdjecia), Path::new(mapa)),
        ["buduj", mapa] => stan::wczytaj(Path::new(mapa)).and_then(|s| strona::buduj(Path::new(mapa), &s)),
        ["edytuj", mapa] => serwer::edytuj(Path::new(mapa), 47400),
        ["edytuj", mapa, port] => match port.parse() {
            Ok(p) => serwer::edytuj(Path::new(mapa), p),
            Err(_) => Err(format!("Zły numer portu: {port}")),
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
