# rust-bbs

A retro-style bulletin board system you connect to over SSH.

## Running

```sh
cargo run
```

On first run this creates `config.toml`, `bbs.db` (SQLite), and an SSH host
key (`host_key.ed25519`) in the working directory, then listens on
`0.0.0.0:2222`.

## Connecting

```sh
ssh -p 2222 localhost
```

Any SSH credentials (or none at all) are accepted at the transport layer —
the BBS handles its own login inside the terminal session. At the username
prompt, type `NEW` to register an account.

## Configuration

Edit `config.toml` (created on first run):

```toml
bind_addr = "0.0.0.0"
port = 2222
db_path = "bbs.db"
host_key_path = "host_key.ed25519"
```
