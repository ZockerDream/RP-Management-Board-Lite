//! Passwörter, Tokens und 2FA – kompatibel zum großen Board (dort `apps/api/src/security.js`),
//! damit umgezogene Konten ihr Passwort, ihre Authenticator-App und ihre Wiederherstellungscodes behalten.

use std::{sync::OnceLock, time::SystemTime};

use aes_gcm::{Aes256Gcm, KeyInit, Nonce, aead::Aead};
use argon2::{Algorithm, Argon2, Params, PasswordHasher, PasswordVerifier, Version, password_hash::phc::PasswordHash};
use base64::{Engine, engine::general_purpose::STANDARD, engine::general_purpose::URL_SAFE_NO_PAD};
use hmac::{Hmac, Mac};
use sha1::Sha1;
use sha2::{Digest, Sha256};
use tokio::sync::Semaphore;

pub fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

pub fn sha256_hex(text: &str) -> String {
    hex(&Sha256::digest(text.as_bytes()))
}

pub fn unix_now() -> u64 {
    SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

pub fn random_token() -> anyhow::Result<String> {
    let mut bytes = [0u8; 48];
    getrandom::fill(&mut bytes).map_err(|e| anyhow::anyhow!("Kein Zufall verfügbar: {e}"))?;
    Ok(URL_SAFE_NO_PAD.encode(bytes))
}

/* ---------- Signierte Kurzzeit-Tokens (Access und 2FA) ---------- */

fn mac(secret: &str, data: &[u8]) -> Hmac<Sha256> {
    let mut mac = Hmac::<Sha256>::new_from_slice(secret.as_bytes()).expect("HMAC nimmt jede Schlüssellänge");
    mac.update(data);
    mac
}

/// `typ|benutzer|sitzung|ablauf`, mit HMAC-SHA-256 unterschrieben. Für den Browser ist das Token undurchsichtig.
pub fn sign(secret: &str, typ: &str, user: &str, session: &str, ttl: u64) -> String {
    let body = URL_SAFE_NO_PAD.encode(format!("{typ}|{user}|{session}|{}", unix_now() + ttl));
    let tag = URL_SAFE_NO_PAD.encode(mac(secret, body.as_bytes()).finalize().into_bytes());
    format!("{body}.{tag}")
}

/// Liefert Benutzer und Sitzung, wenn Unterschrift, Art und Ablauf stimmen.
pub fn verify(secret: &str, typ: &str, token: &str) -> Option<(String, String)> {
    let (body, tag) = token.split_once('.')?;
    mac(secret, body.as_bytes()).verify_slice(&URL_SAFE_NO_PAD.decode(tag).ok()?).ok()?;
    let text = String::from_utf8(URL_SAFE_NO_PAD.decode(body).ok()?).ok()?;
    let mut parts = text.split('|');
    let (kind, user, session, expires) = (parts.next()?, parts.next()?, parts.next()?, parts.next()?);
    (kind == typ && expires.parse::<u64>().ok()? > unix_now()).then(|| (user.to_owned(), session.to_owned()))
}

/* ---------- Passwörter ---------- */

// Jede Prüfung braucht rund 19 MB; mehr als zwei gleichzeitig soll der kleine Server nicht rechnen
static ARGON_SLOTS: Semaphore = Semaphore::const_new(2);

fn argon2() -> Argon2<'static> {
    let params = Params::new(19456, 2, 1, None).expect("gültige Argon2-Werte");
    Argon2::new(Algorithm::Argon2id, Version::V0x13, params)
}

fn hash_blocking(password: &str) -> anyhow::Result<String> {
    Ok(argon2().hash_password(password.as_bytes()).map_err(|e| anyhow::anyhow!("Argon2: {e}"))?.to_string())
}

fn verify_blocking(password: &str, hash: &str) -> bool {
    PasswordHash::new(hash).is_ok_and(|parsed| argon2().verify_password(password.as_bytes(), &parsed).is_ok())
}

pub async fn hash_password(password: String) -> anyhow::Result<String> {
    let _slot = ARGON_SLOTS.acquire().await?;
    tokio::task::spawn_blocking(move || hash_blocking(&password)).await?
}

/// Ohne Hash (unbekanntes Konto) wird trotzdem gerechnet, damit die Antwortzeit nichts verrät.
pub async fn verify_password(password: String, hash: Option<String>) -> anyhow::Result<bool> {
    static DUMMY: OnceLock<String> = OnceLock::new();
    let _slot = ARGON_SLOTS.acquire().await?;
    Ok(tokio::task::spawn_blocking(move || match hash {
        Some(hash) => verify_blocking(&password, &hash),
        None => {
            let dummy = DUMMY.get_or_init(|| hash_blocking("dummy-password-for-timing").unwrap_or_default());
            verify_blocking(&password, dummy);
            false
        }
    })
    .await?)
}

pub fn password_problem(password: &str, min: usize) -> Option<String> {
    let length = password.chars().count();
    if length < min {
        return Some(format!("Passwort muss mindestens {min} Zeichen lang sein"));
    }
    if length > 200 {
        return Some("Passwort ist zu lang".into());
    }
    let classes = [
        password.chars().any(|c| c.is_ascii_lowercase()),
        password.chars().any(|c| c.is_ascii_uppercase()),
        password.chars().any(|c| c.is_ascii_digit()),
        password.chars().any(|c| !c.is_ascii_alphanumeric()),
    ];
    (classes.into_iter().filter(|x| *x).count() < 3)
        .then(|| "Passwort braucht mindestens 3 von 4: Kleinbuchstaben, Großbuchstaben, Ziffern, Sonderzeichen".into())
}

/* ---------- 2FA ---------- */

/// Format des großen Boards: base64(IV 12 Byte | Prüfmarke 16 Byte | Daten), Schlüssel = SHA-256(ENCRYPTION_KEY).
pub fn decrypt(key: &str, encoded: &str) -> Option<String> {
    let raw = STANDARD.decode(encoded).ok()?;
    if raw.len() < 28 {
        return None;
    }
    let cipher = Aes256Gcm::new_from_slice(&Sha256::digest(key.as_bytes())).ok()?;
    let nonce = Nonce::try_from(&raw[..12]).ok()?;
    // Die Bibliothek erwartet die Prüfmarke hinter den Daten
    let data = [&raw[28..], &raw[12..28]].concat();
    String::from_utf8(cipher.decrypt(&nonce, data.as_slice()).ok()?).ok()
}

fn base32(text: &str) -> Option<Vec<u8>> {
    let (mut buffer, mut bits, mut out) = (0u32, 0, Vec::new());
    for c in text.chars().filter(|c| !c.is_whitespace() && *c != '=') {
        let value = match c.to_ascii_uppercase() {
            c @ 'A'..='Z' => c as u32 - 'A' as u32,
            c @ '2'..='7' => c as u32 - '2' as u32 + 26,
            _ => return None,
        };
        buffer = (buffer << 5) | value;
        bits += 5;
        if bits >= 8 {
            bits -= 8;
            out.push((buffer >> bits) as u8);
        }
    }
    (!out.is_empty()).then_some(out)
}

fn hotp(key: &[u8], counter: u64) -> u32 {
    let mut mac = Hmac::<Sha1>::new_from_slice(key).expect("HMAC nimmt jede Schlüssellänge");
    mac.update(&counter.to_be_bytes());
    let digest = mac.finalize().into_bytes();
    let offset = (digest[19] & 0x0f) as usize;
    let number = u32::from_be_bytes([digest[offset], digest[offset + 1], digest[offset + 2], digest[offset + 3]]);
    (number & 0x7fff_ffff) % 1_000_000
}

/// TOTP nach RFC 6238 (6 Stellen, 30 Sekunden, ein Schritt Spielraum) wie im großen Board.
pub fn totp_valid(secret: &str, code: &str, now: u64) -> bool {
    let code: String = code.chars().filter(|c| !c.is_whitespace()).collect();
    let Some(key) = base32(secret) else { return false };
    if code.len() != 6 || !code.bytes().all(|b| b.is_ascii_digit()) {
        return false;
    }
    let step = now / 30;
    [step.saturating_sub(1), step, step + 1].iter().any(|s| format!("{:06}", hotp(&key, *s)) == code)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn totp_rfc_6238() {
        // Geheimnis "12345678901234567890", letzte 6 Stellen der RFC-Werte
        let secret = "GEZDGNBVGY3TQOJQGEZDGNBVGY3TQOJQ";
        assert!(totp_valid(secret, "287082", 59));
        assert!(totp_valid(secret, "081804", 1111111109));
        assert!(totp_valid(secret, "081 804", 1111111109 + 30));
        assert!(!totp_valid(secret, "081804", 1111111109 + 90));
    }

    /// `tests/node-2fa.txt` stammt aus den Bibliotheken des großen Boards (Schlüssel und Werte sind erfunden).
    #[test]
    fn liest_2fa_des_grossen_boards() {
        let lines: Vec<&str> = include_str!("../tests/node-2fa.txt").lines().collect();
        let [key, encrypted, secret, time, code, recovery, recovery_hash] = lines[..] else { panic!("7 Zeilen") };
        assert_eq!(decrypt(key, encrypted).as_deref(), Some(secret));
        assert_eq!(decrypt("ein anderer Schlüssel mit 32 Zeichen!", encrypted), None);
        assert!(totp_valid(secret, code, time.parse().unwrap()));
        assert_eq!(sha256_hex(&recovery.trim().to_lowercase()), recovery_hash);
    }

    #[test]
    fn token_art_ablauf_und_unterschrift() {
        let secret = "0123456789012345678901234567890123456789";
        let token = sign(secret, "access", "u", "s", 60);
        assert_eq!(verify(secret, "access", &token), Some(("u".into(), "s".into())));
        assert_eq!(verify(secret, "mfa", &token), None);
        assert_eq!(verify("anderes-geheimnis-mit-genug-zeichen!!", "access", &token), None);
        assert_eq!(verify(secret, "access", &sign(secret, "access", "u", "s", 0)), None);
        assert_eq!(verify(secret, "access", &format!("x{token}")), None);
    }

    #[test]
    fn passwortregeln() {
        assert!(password_problem("Abcd5678!", 10).is_some());
        assert!(password_problem("Abcd5678!", 8).is_none());
        assert!(password_problem("nurkleinbuchstaben", 10).is_some());
        let hash = hash_blocking("Richtig-123!").unwrap();
        assert!(hash.starts_with("$argon2id$v=19$m=19456,t=2,p=1$"));
        assert!(verify_blocking("Richtig-123!", &hash));
        assert!(!verify_blocking("falsch", &hash));
    }
}
