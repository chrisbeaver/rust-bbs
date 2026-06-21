---
name: run-rust-bbs
description: Build, run, and drive the rust-bbs SSH bulletin board server. Use when asked to run/start/build/test rust-bbs, smoke-test it end-to-end, or interactively explore its menus (register, post, read, logoff) over SSH.
---

rust-bbs is a Tokio/`russh` SSH server with no real PTY layer — the app
echoes/handles every keystroke itself (see CLAUDE.md "No real PTY"). That
also means it can be driven over a **plain, non-PTY SSH subprocess** with
piped stdin/stdout — no tmux, no paramiko, no pexpect needed. The driver
for this is `.claude/skills/run-rust-bbs/driver.py` (stdlib-only Python).
Paths below are relative to the repo root.

## Prerequisites

Already satisfied in this repo's dev environment: `cargo`/`rustc`, an
`ssh` client, and `python3` (driver uses only the standard library — no
pip installs).

## Build

```sh
cargo build
```

First run of the binary (not the build) creates `config.toml`, `bbs.db`
(SQLite, migrated via `migrations/0001_init.sql`, seeded with two boards:
General, Tech Talk), and `host_key.ed25519` in the working directory. All
three are gitignored and persist across restarts — delete `bbs.db` to
reset all BBS data, delete `host_key.ed25519` to mint a new SSH host key.

## Run (agent path)

**Check nothing else already owns port 2222 first** — see Gotchas.

Start the server in the background and wait for it to be listening:

```sh
RUST_LOG=info ./target/debug/rust-bbs > /tmp/rust-bbs-server.log 2>&1 &
disown
timeout 10 bash -c 'until grep -q "listening on" /tmp/rust-bbs-server.log 2>/dev/null; do sleep 0.2; done'
```

Run the scripted end-to-end flow (register → list boards → open a board →
post → read it back → back → logoff → reconnect → log back in → logoff).
It's idempotent against a non-empty/persistent DB — it locates its own
post by a unique subject rather than assuming post #1 or an empty board:

```sh
python3 .claude/skills/run-rust-bbs/driver.py smoke
```

Expected: 17 `PASS` lines and `17/17 steps passed`, exit code 0.

For free-form exploration beyond the canned flow, pipe BBS commands in
(one per line) and get the decoded transcript on stdout — the session
starts right after the banner, at the username prompt, so the first
line(s) need to drive login/register same as a human would:

```sh
printf 'new\nalice\nsecret123\nsecret123\nm\n1\np\nHello\nbody text\n.\nb\nb\nl\n' \
  | python3 .claude/skills/run-rust-bbs/driver.py repl
```

`repl` waits out a 2s quiet period per line (see Gotchas), so it's slow —
budget roughly `2s * number of lines` if you wrap it in a `timeout`.

Stop the server when done:

```sh
pkill -f target/debug/rust-bbs
```

## Run (human path)

```sh
cargo run
```

In another terminal: `ssh -p 2222 localhost`. At the username prompt type
`NEW` to register. `Ctrl-C` the server to stop it.

## Direct invocation (fastest path for session/menu-logic changes)

`BbsSession::handle_line` (`src/session.rs`) is deliberately free of
networking/PTY concerns and has its own `:memory:`-SQLite test suite. If a
change is confined to menu/state-machine logic, **don't reach for the SSH
driver at all** — `cargo test` is faster and is what the existing tests
(`register_login_post_and_read_flow`, `rejects_duplicate_username`) already
cover. Reach for `driver.py smoke`/`repl` when the change touches the SSH
transport layer (`src/ssh.rs`), auth wiring, or you want to verify the real
end-to-end wire behavior.

## Gotchas

- **Send `\n`, never `\r\n`.** `BbsHandler::data()` in `src/ssh.rs` treats
  `\r` and `\n` as two *independent* line terminators, not one CRLF
  sequence. Sending `"line\r\n"` submits `"line"` **and then a second,
  empty line** (visible as a spurious "Username must be 3-20 characters."
  or similar empty-input error right after a real response). `driver.py`'s
  `send()` already does this correctly — don't "fix" it to add `\r`.
- **Zero-interaction auth is intentional, not a workaround.** `auth_none`
  in `src/ssh.rs` unconditionally accepts, and OpenSSH's client tries the
  `none` method first — so
  `ssh -o PreferredAuthentications=none -o BatchMode=yes -o StrictHostKeyChecking=no -o UserKnownHostsFile=<scratch file> -p 2222 localhost`
  connects straight into the BBS's own login screen with no password
  prompt at all. `driver.py` builds exactly this command.
- **No PTY is requested or needed.** Piped (non-tty) stdin makes the local
  `ssh` skip `pty_request`; the server doesn't care either way (see
  CLAUDE.md). Don't add `-tt` or wrap in `tmux`/`script` — it's unnecessary
  complexity for a transcript that's pure text with no cursor-addressed
  redraws (the only screen clear is the one-time startup banner).
- **argon2 hashing is slow and variable in a debug build** (observed
  0.5-1.5s+ for register/login in `cargo build` without `--release`).
  `driver.py smoke` waits for an explicit text pattern per step so this
  doesn't matter; `repl` mode instead waits for a **quiet period**
  (default 2.0s) and a too-short window will misattribute a delayed
  response to the next line in the transcript. If a transcript looks
  shuffled, that's the cause — don't shorten `drain()`'s `settle` below 2s
  on a debug build.
- **The DB is real and persists across runs.** `bbs.db` isn't reset
  between invocations, so boards accumulate posts from prior `smoke`/`repl`
  runs (and from manual testing). Never assume a board is empty or that a
  freshly-posted message is `#1` — `smoke` finds its own post by matching
  its unique subject in the post-create listing, since `boards.rs` always
  lists posts ordered by `id` (oldest first), so a new post is always the
  *last* line.
- **Output has ANSI color codes** (`src/terminal.rs`: cyan banner,
  green/yellow/red status text). `driver.py` strips them (`ANSI_RE`) before
  pattern-matching or printing; match on plain substrings, not on
  raw bytes.
- **Check for a pre-existing server before launching one.** This is a
  long-running dev box; a prior `cargo run`/binary invocation may already
  hold port 2222. Check first:
  ```sh
  ss -ltnp 2>/dev/null | grep 2222
  ```
  If something's there and you don't know what it is or whether it has
  in-flight connections, ask before killing it — don't blindly `pkill`.

## Troubleshooting

- `Error: Address already in use (os error 98)` on startup — another
  process already has port 2222 (see Gotchas). `ss -ltnp | grep 2222` to
  find the pid.
- `Host key verification failed` / `REMOTE HOST IDENTIFICATION HAS
  CHANGED` from `ssh` — the scratch known-hosts file
  (`/tmp/rust-bbs-known-hosts` by default) has a stale entry from a
  previous server instance that used a different `host_key.ed25519` (e.g.
  after deleting and letting it regenerate). Fix: `rm
  /tmp/rust-bbs-known-hosts` (or pass `--known-hosts <other-path>`) and
  reconnect — it gets recreated and trusted on the next connection.
- `driver.py smoke` times out on a step with `TimeoutError: ... received so
  far: b''` — the server isn't running or isn't listening on the
  host/port the driver used (defaults `localhost:2222`; override with
  `--host`/`--port`). Check `/tmp/rust-bbs-server.log`.
- A `repl` transcript shows a response appearing one or two lines later
  than the command that triggered it — not a bug in the app, see the
  argon2/`settle` Gotcha above.
