//! Einstellungen aus der Umgebung (`.env`). Nur der Server braucht die Geheimnisse; Import und Healthcheck nicht.

pub struct Config {
    pub jwt_secret: String,
    pub encryption_key: String,
    /// Cookie nur über HTTPS senden, wenn die App unter https:// erreichbar ist
    pub secure_cookies: bool,
    /// Hinter einem Reverse-Proxy: Adresse des Besuchers aus `X-Forwarded-For` lesen
    pub trust_proxy: bool,
    pub tz: String,
}

pub struct Admin {
    pub email: String,
    pub password: String,
    pub name: String,
}

fn var(name: &str) -> String {
    std::env::var(name).unwrap_or_default()
}

fn secret(name: &str) -> anyhow::Result<String> {
    let value = var(name);
    anyhow::ensure!(value.len() >= 32, "{name} fehlt oder ist kürzer als 32 Zeichen (siehe .env.example)");
    Ok(value)
}

impl Config {
    pub fn from_env() -> anyhow::Result<Self> {
        let tz = var("TZ");
        Ok(Self {
            jwt_secret: secret("JWT_SECRET")?,
            encryption_key: secret("ENCRYPTION_KEY")?,
            secure_cookies: var("APP_URL").starts_with("https://"),
            trust_proxy: var("TRUST_PROXY") == "true",
            tz: if tz.is_empty() { "Europe/Berlin".into() } else { tz },
        })
    }
}

impl Admin {
    pub fn from_env() -> Option<Self> {
        let (email, password, name) = (var("ADMIN_EMAIL"), var("ADMIN_PASSWORD"), var("ADMIN_NAME"));
        let name = if name.is_empty() { "Administrator".into() } else { name };
        (!email.is_empty() && !password.is_empty()).then_some(Self { email, password, name })
    }
}
