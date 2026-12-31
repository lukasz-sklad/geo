//! Plik dostępu (`dostep.json`): klucz konta technicznego, które widzi tylko wiadro wspólnej mapy i może podmienić stronę.
//! Dzięki niemu na komputerze nie trzeba ani programu gcloud, ani logowania.

use aws_lc_rs::{rand::SystemRandom, signature};
use base64::prelude::{Engine, BASE64_STANDARD, BASE64_URL_SAFE_NO_PAD};
use serde::Deserialize;
use std::path::PathBuf;
use std::process::Command;
use std::sync::Mutex;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

const MAKS_PLIK: u64 = 64 * 1024 * 1024;

const TOKENY: &str = "https://oauth2.googleapis.com/token";

#[derive(Deserialize)]
pub struct Dostep {
    pub wiadro: String,
    client_email: String,
    private_key_id: String,
    private_key: String,
}

/// Obok programu (tak przychodzi na nowy komputer) albo w `~/Geo-mapa/dostep`.
pub fn znajdz() -> Result<Option<Dostep>, String> {
    let obok = std::env::current_exe().ok().and_then(|p| p.canonicalize().ok()).map(|p| p.with_file_name("dostep.json"));
    let w_domu = std::env::home_dir().map(|d| d.join("Geo-mapa/dostep/dostep.json"));
    let Some(p) = [obok, w_domu].into_iter().flatten().find(|p: &PathBuf| p.is_file()) else { return Ok(None) };
    crate::stan::czytaj(&p).map(Some)
}

impl Dostep {
    /// Podpisana prośba o token ważny godzinę, tylko do Cloud Storage i Firebase.
    fn prosba(&self, teraz: u64) -> Result<String, String> {
        let zly = "plik dostępu jest uszkodzony";
        let der: String = self.private_key.lines().filter(|l| !l.starts_with("-----")).map(str::trim).collect();
        let klucz = signature::RsaKeyPair::from_pkcs8(&BASE64_STANDARD.decode(der).map_err(|_| zly)?).map_err(|_| zly)?;
        let naglowek = serde_json::json!({ "alg": "RS256", "typ": "JWT", "kid": self.private_key_id });
        let tresc = serde_json::json!({
            "iss": self.client_email, "scope": "https://www.googleapis.com/auth/devstorage.read_write https://www.googleapis.com/auth/firebase",
            "aud": TOKENY, "iat": teraz, "exp": teraz + 3600,
        });
        let b64 = |j: serde_json::Value| BASE64_URL_SAFE_NO_PAD.encode(j.to_string());
        let calosc = format!("{}.{}", b64(naglowek), b64(tresc));
        let mut podpis = vec![0; klucz.public_modulus_len()];
        klucz.sign(&signature::RSA_PKCS1_SHA256, &SystemRandom::new(), calosc.as_bytes(), &mut podpis).map_err(|_| zly)?;
        Ok(format!("{calosc}.{}", BASE64_URL_SAFE_NO_PAD.encode(podpis)))
    }

    pub fn token(&self, klient: &ureq::Agent) -> Result<String, String> {
        #[derive(Deserialize)]
        struct Odpowiedz {
            access_token: String,
        }
        let teraz = SystemTime::now().duration_since(UNIX_EPOCH).map_err(|e| e.to_string())?.as_secs();
        let prosba = self.prosba(teraz)?;
        let pola = [("grant_type", "urn:ietf:params:oauth:grant-type:jwt-bearer"), ("assertion", prosba.as_str())];
        let mut o = klient.post(TOKENY).send_form(pola).map_err(|e| format!("brak połączenia z Google ({e})"))?;
        if o.status() != 200 {
            return Err("Google nie przyjął pliku dostępu – mógł zostać unieważniony albo zegar komputera źle chodzi".into());
        }
        let t = o.body_mut().read_to_vec().map_err(|e| e.to_string())?;
        Ok(serde_json::from_slice::<Odpowiedz>(&t).map_err(|_| "nieznana odpowiedź Google")?.access_token)
    }
}

/// Token dostępu; `true` prosi o nowy, bo poprzedni wygasł.
pub type Token = Box<dyn Fn(bool) -> Result<String, String> + Send + Sync>;

pub fn token_google() -> Token {
    let klient = klient();
    let pamiec: Mutex<Option<String>> = Mutex::new(None);
    Box::new(move |nowy| {
        let mut p = pamiec.lock().map_err(|e| e.to_string())?;
        if nowy {
            *p = None;
        }
        if p.is_none() {
            *p = Some(match znajdz()? {
                Some(d) => d.token(&klient)?,
                None => token_gcloud()?,
            });
        }
        Ok(p.clone().unwrap_or_default())
    })
}

fn token_gcloud() -> Result<String, String> {
    let w = Command::new("gcloud")
        .args(["auth", "print-access-token"])
        .output()
        .map_err(|_| "ten komputer nie ma jeszcze dostępu – połóż plik dostep.json obok programu")?;
    if !w.status.success() {
        return Err("zaloguj się do wspólnej mapy: gcloud auth login".into());
    }
    Ok(String::from_utf8_lossy(&w.stdout).trim().to_string())
}

fn klient() -> ureq::Agent {
    ureq::Agent::config_builder().http_status_as_error(false).timeout_global(Some(Duration::from_secs(120))).build().into()
}

/// Zapytania do Google z tokenem odnawianym, gdy wygaśnie.
pub struct Google {
    klient: ureq::Agent,
    token: Token,
}

impl Google {
    pub fn nowe(token: Token) -> Self {
        Google { klient: klient(), token }
    }

    /// Kod odpowiedzi, numer wersji pliku (tylko Cloud Storage) i treść.
    pub fn zapytaj(&self, metoda: &str, adres: &str, typ: &str, tresc: &[u8]) -> Result<(u16, String, Vec<u8>), String> {
        let mut odnowiony = false;
        loop {
            let token = format!("Bearer {}", (self.token)(odnowiony)?);
            let odp = match metoda {
                "GET" => self.klient.get(adres).header("Authorization", &token).call(),
                "DELETE" => self.klient.delete(adres).header("Authorization", &token).call(),
                "PATCH" => self.klient.patch(adres).header("Authorization", &token).header("Content-Type", typ).send(tresc),
                _ => self.klient.post(adres).header("Authorization", &token).header("Content-Type", typ).send(tresc),
            };
            let mut odp = odp.map_err(|e| format!("brak połączenia z Google ({e})"))?;
            let kod = odp.status().as_u16();
            if kod == 401 && !odnowiony {
                odnowiony = true;
                continue;
            }
            if matches!(kod, 401 | 403) {
                return Err("Google odmówił: ten komputer nie ma do tego prawa".into());
            }
            let wersja = odp.headers().get("x-goog-generation").and_then(|w| w.to_str().ok()).unwrap_or("0").to_string();
            let t = odp.body_mut().with_config().limit(MAKS_PLIK).read_to_vec().map_err(|e| format!("przerwane pobieranie ({e})"))?;
            return Ok((kod, wersja, t));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::Dostep;

    #[test]
    fn uszkodzony_plik_daje_komunikat() {
        for klucz in ["", "-----BEGIN PRIVATE KEY-----\n!!!\n-----END PRIVATE KEY-----", "QUJD"] {
            let d = Dostep { wiadro: "w".into(), client_email: "a".into(), private_key_id: "b".into(), private_key: klucz.into() };
            assert_eq!(d.prosba(1).unwrap_err(), "plik dostępu jest uszkodzony");
        }
    }
}
