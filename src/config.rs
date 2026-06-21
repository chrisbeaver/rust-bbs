use serde::{Deserialize, Serialize};
use std::path::Path;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Config {
    pub bind_addr: String,
    pub port: u16,
    pub db_path: String,
    pub host_key_path: String,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            bind_addr: "0.0.0.0".to_string(),
            port: 2222,
            db_path: "bbs.db".to_string(),
            host_key_path: "host_key.ed25519".to_string(),
        }
    }
}

impl Config {
    /// Loads `path` if it exists, otherwise writes out the defaults and returns them.
    pub fn load_or_create(path: &str) -> anyhow::Result<Self> {
        if Path::new(path).exists() {
            let text = std::fs::read_to_string(path)?;
            Ok(toml::from_str(&text)?)
        } else {
            let config = Config::default();
            std::fs::write(path, toml::to_string_pretty(&config)?)?;
            Ok(config)
        }
    }
}
