mod auth;
mod config;
mod db;
mod session;
mod ssh;
mod terminal;

use std::path::Path;
use std::sync::Arc;

use config::Config;
use russh::keys::{Algorithm, PrivateKey};
use russh::server::Server as _;

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    tracing_subscriber::fmt::init();

    let config = Config::load_or_create("config.toml")?;
    let pool = db::init_pool(&config.db_path).await?;
    let host_key = load_or_create_host_key(&config.host_key_path)?;

    let russh_config = Arc::new(russh::server::Config {
        keys: vec![host_key],
        ..Default::default()
    });

    let mut server = ssh::BbsServer::new(pool);
    let socket = tokio::net::TcpListener::bind((config.bind_addr.as_str(), config.port)).await?;
    tracing::info!("rust-bbs listening on {}:{}", config.bind_addr, config.port);
    server.run_on_socket(russh_config, &socket).await?;
    Ok(())
}

/// Loads the persisted SSH host key, generating and saving a new one on first run.
/// Without persistence, every restart would mint a new key and clients would see
/// "host key changed" warnings.
fn load_or_create_host_key(path: &str) -> anyhow::Result<PrivateKey> {
    if Path::new(path).exists() {
        Ok(PrivateKey::read_openssh_file(Path::new(path))?)
    } else {
        let key = PrivateKey::random(&mut rand::rng(), Algorithm::Ed25519)?;
        key.write_openssh_file(Path::new(path), russh::keys::ssh_key::LineEnding::LF)?;
        Ok(key)
    }
}
