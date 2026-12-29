//! Wysyłanie `strona/` do Firebase Hosting oficjalnym narzędziem `firebase-tools`.

use crate::stan;
use std::io::{BufRead, Write};
use std::path::Path;
use std::process::Command;

/// Trafia do adresu i do argumentów polecenia, więc tylko dozwolone znaki identyfikatora projektu Google.
fn poprawny_projekt(p: &str) -> bool {
    (6..=30).contains(&p.len())
        && p.starts_with(|c: char| c.is_ascii_lowercase())
        && p.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}

pub fn wyslij(mapa: &Path) -> Result<(), String> {
    let s = stan::wczytaj(mapa)?;
    let projekt = stan::ustawienia(mapa)?.projekt_firebase;
    if !poprawny_projekt(&projekt) {
        return Err(format!("wpisz identyfikator projektu jako projekt_firebase w {}", mapa.join("ustawienia.json").display()));
    }
    let ile = s.zdjecia.iter().filter(|z| s.pozycja(z).is_some()).count();
    if ile == 0 {
        print!("Na mapie nie ma żadnego zdjęcia. Wysłanie usunie zdjęcia z https://{projekt}.web.app. Wysłać pustą stronę? [t/N] ");
    } else {
        print!("Zdjęć: {ile}. Każdy zobaczy je pod https://{projekt}.web.app. Wysłać? [t/N] ");
    }
    std::io::stdout().flush().map_err(|e| e.to_string())?;
    let mut odp = String::new();
    std::io::stdin().lock().read_line(&mut odp).map_err(|e| e.to_string())?;
    if !matches!(odp.trim().to_lowercase().as_str(), "t" | "tak") {
        println!("Nic nie wysłano.");
        return Ok(());
    }

    crate::buduj(mapa)?;
    // Nazwy zdjęć zależą od treści, więc mogą długo zostać w przeglądarce; reszta ma być zawsze świeża.
    let ustawienia = serde_json::json!({ "hosting": {
        "public": "strona",
        "ignore": ["**/.*", "**/*.tmp"],
        "headers": [
            { "source": "**", "headers": [{ "key": "Cache-Control", "value": "no-cache" }] },
            { "source": "{miniatury,zdjecia}/*.jpg", "headers": [{ "key": "Cache-Control", "value": "public, max-age=604800" }] },
        ],
    }});
    stan::zapisz_plik(&mapa.join("firebase.json"), &serde_json::to_vec_pretty(&ustawienia).map_err(|e| e.to_string())?)?;
    let wynik = Command::new("npx")
        .args(["--yes", "firebase-tools@16", "deploy", "--only", "hosting", "--project", &projekt])
        .current_dir(mapa)
        .status()
        .map_err(|e| format!("npx: {e} – potrzebny jest Node.js"))?;
    if !wynik.success() {
        return Err("wysyłanie się nie udało. Jeśli to pierwszy raz, zaloguj się: npx firebase-tools@16 login".into());
    }
    println!("Gotowe: https://{projekt}.web.app");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::poprawny_projekt;

    #[test]
    fn identyfikator_projektu() {
        assert!(poprawny_projekt("geo-mapa-2027"));
        for zly in ["", "--force", "Geo-mapa", "a.b/c-dd", "geo mapa"] {
            assert!(!poprawny_projekt(zly), "{zly}");
        }
    }
}
