# CLAUDE.md

This file provides guidance to Claude Code (claude.ai/code) when working with code in this repository.

## What this is

`rust-bbs` is a retro bulletin board system served over SSH, built with
Tokio, `russh`, and SQLite (`sqlx`). Connect with any SSH client; the BBS
runs its own login/registration screen inside the terminal session rather
than relying on SSH-layer authentication (see "SSH auth model" below).

## Commands

```sh
cargo build              # build
cargo run                # run the server (binds 0.0.0.0:2222 by default)
cargo test                # run all tests (unit tests live next to the code they test)
cargo test session::tests::register_login_post_and_read_flow   # run a single test
cargo clippy --all-targets   # lint
cargo fmt                 # format
```

First run creates `config.toml`, `bbs.db`, and `host_key.ed25519` in the
working directory (all gitignored). Delete `bbs.db` to reset all data;
delete `host_key.ed25519` to mint a new SSH host key.

Manual smoke test: run the server, then `ssh -p 2222 localhost` from another
terminal and walk through `NEW` → register → `[M]` boards → pick a board →
`[P]ost` (end body with a lone `.`) → `[R]<num>` to read it back → `[B]ack` →
`[L]ogoff`.

## Architecture

### SSH auth model
`auth_none` / `auth_password` / `auth_publickey` in `src/ssh.rs` all
unconditionally `Accept` — this is the standard pattern for public SSH BBSes
and MUDs. SSH-layer auth is not mapped to BBS accounts at all; instead, once
the channel/shell is open, the BBS presents its own username/password
prompts (`src/session.rs`) backed by `users` table + argon2 hashes
(`src/auth.rs`). This is why there is no SSH→user mapping anywhere in the
code, and why `auth_*` handlers look like they "accept everything" — that's
intentional, not a stub left unfinished.

### No real PTY — we drive the terminal by hand
`russh` gives us a `pty_request`/`shell_request` notification but does not
allocate a kernel PTY with its own line discipline. `BbsHandler::data()` in
`src/ssh.rs` receives raw bytes per keystroke and is responsible for:
- character echo (and `*` masking while `BbsSession::is_password_state()`
  is true),
- backspace handling (`0x7f`/`0x08` → erase via `\x08 \x08`),
- buffering until CR/LF, then handing the complete line to
  `BbsSession::handle_line()`.

Only printable ASCII (`0x20..=0x7e`) plus CR/LF/backspace/Ctrl-C are
handled; arrow keys and other escape sequences are ignored. Extending input
handling (e.g. line history, arrow-key editing) means touching `data()`'s
match arms, not `session.rs`.

### Session state machine (`src/session.rs`)
`BbsSession` is the entire BBS application layer, and is deliberately kept
free of any networking/PTY concerns — `handle_line(&mut self, line: &str) ->
Vec<u8>` takes a line of input and returns the bytes to write back. This is
why the tests in this file drive `BbsSession` directly (with a `:memory:`
SQLite pool) instead of going through a real SSH connection.

The state machine is a private `enum State` with variants like
`AwaitUsername`, `ComposeBody { board_id, subject, body }`, etc. Numbered
list selections (board list, post list) are **not** cached between renders —
selecting "item 3" re-queries the DB and indexes into the fresh result set.
This keeps state small and data always current, at the cost of a redundant
query on every selection; fine at BBS scale.

Logoff is only reachable from `MainMenu`; setting `self.closing = true` is
the signal `src/ssh.rs` checks after each line to close the SSH channel.

### Data layer (`src/db/`)
Plain `sqlx::query_as` with hand-written SQL (no `query!` compile-time
macro, so building does not require a live `DATABASE_URL`). Schema lives in
`migrations/0001_init.sql` (three tables: `users`, `boards`, `posts`) and is
applied via `sqlx::migrate!` on every startup (`src/db/mod.rs`). Post
listings/reads join against `users` for the author's name
(`PostSummary`/`PostDetail` in `src/db/models.rs`) rather than carrying a
separate `Post` model.

### Host key persistence
`main.rs` generates an Ed25519 host key on first run and writes it to
`host_key_path` (OpenSSH format) so restarts don't mint a new key — clients
would otherwise get a "host key changed" warning every time the server
restarts.

## Scope notes

Intentionally out of scope (no code for these exists; do not assume
otherwise): private messages, who's-online, file areas/doors, sysop/admin
tools, multi-line ANSI art beyond the static welcome banner. These are the
natural next features if asked to extend the BBS — they'd plug into the
`State` enum and `handle_line` match arms in `src/session.rs` the same way
the existing boards flow does.
