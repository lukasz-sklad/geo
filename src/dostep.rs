//! Plik dostępu do wspólnej mapy (`dostep.json`): klucz konta technicznego, które widzi tylko jedno wiadro.
//! Dzięki niemu na komputerze nie trzeba ani programu gcloud, ani logowania.

use aws_lc_rs::{rand::SystemRandom, signature};
use base64::prelude::{Engine, BASE64_STANDARD, BASE64_URL_SAFE_NO_PAD};
use serde::Deserialize;
use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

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
    /// Podpisana prośba o token ważny godzinę, tylko do danych w Cloud Storage.
    fn prosba(&self, teraz: u64) -> Result<String, String> {
        let zly = "plik dostępu jest uszkodzony";
        let der: String = self.private_key.lines().filter(|l| !l.starts_with("-----")).map(str::trim).collect();
        let klucz = signature::RsaKeyPair::from_pkcs8(&BASE64_STANDARD.decode(der).map_err(|_| zly)?).map_err(|_| zly)?;
        let naglowek = serde_json::json!({ "alg": "RS256", "typ": "JWT", "kid": self.private_key_id });
        let tresc = serde_json::json!({
            "iss": self.client_email, "scope": "https://www.googleapis.com/auth/devstorage.read_write",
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
