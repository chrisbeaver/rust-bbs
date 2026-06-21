#!/usr/bin/env python3
"""Drive a running rust-bbs server over a real SSH connection (no PTY needed).

rust-bbs accepts auth at the transport layer unconditionally (see
CLAUDE.md "SSH auth model"), and `ssh.rs` echoes/handles input byte-by-byte
itself rather than relying on a kernel PTY -- so a plain (non-PTY) ssh
subprocess with piped stdin/stdout is enough to drive the whole app. No
paramiko/pexpect/tmux required.

Two subcommands:
  smoke  - scripted register -> post -> read -> relogin -> logoff flow with
           assertions. Exits 0 on pass, 1 on first failure.
  repl   - pipe BBS commands in on stdin (one per line), get the decoded
           transcript on stdout. For free-form exploration beyond the
           canned smoke flow.

IMPORTANT: send lines with a single "\n". Sending "\r\n" submits the line
TWICE -- the server's data() handler treats CR and LF as two independent
line terminators, not one CRLF sequence, so a trailing \r\n is read as
[line] + [empty line]. See Gotchas in SKILL.md.
"""
import argparse
import re
import select
import subprocess
import sys
import time

ANSI_RE = re.compile(rb"\x1b\[[0-9;]*[A-Za-z]")


def strip_ansi(data: bytes) -> bytes:
    return ANSI_RE.sub(b"", data)


class BbsClient:
    def __init__(self, host: str, port: int, known_hosts: str):
        self.proc = subprocess.Popen(
            [
                "ssh",
                "-p", str(port),
                "-o", "StrictHostKeyChecking=no",
                "-o", f"UserKnownHostsFile={known_hosts}",
                "-o", "PreferredAuthentications=none",
                "-o", "BatchMode=yes",
                host,
            ],
            stdin=subprocess.PIPE,
            stdout=subprocess.PIPE,
            stderr=subprocess.DEVNULL,
            bufsize=0,
        )
        self._buf = b""

    def send(self, line: str) -> None:
        self.proc.stdin.write((line + "\n").encode())
        self.proc.stdin.flush()

    def read_until(self, pattern: str, timeout: float = 5.0) -> str:
        """Read until `pattern` (regex) appears in the ANSI-stripped stream.

        Returns everything read so far (decoded, ANSI stripped) and resets
        the internal buffer. Raises TimeoutError with whatever was
        received so far if the pattern never shows up.
        """
        deadline = time.time() + timeout
        while True:
            clean = strip_ansi(self._buf)
            if re.search(pattern.encode(), clean):
                out = clean.decode(errors="replace")
                self._buf = b""
                return out
            remaining = deadline - time.time()
            if remaining <= 0:
                raise TimeoutError(
                    f"timeout waiting for {pattern!r}; received so far: {clean!r}"
                )
            r, _, _ = select.select([self.proc.stdout], [], [], min(0.2, remaining))
            if r:
                chunk = self.proc.stdout.read(65536)
                if not chunk:
                    raise TimeoutError(
                        f"ssh closed the connection waiting for {pattern!r}; "
                        f"received so far: {clean!r}"
                    )
                self._buf += chunk

    def drain(self, settle: float = 2.0) -> str:
        """Read whatever arrives within `settle` seconds of quiet. Used by
        repl mode, which doesn't know the next prompt's exact text.

        settle defaults to a generous 2.0s rather than something snappier
        because argon2 password hashing in an unoptimized `cargo build`
        (debug) binary is slow and varies (observed 0.5-1.5s+) -- too short
        a window returns before the register/login response has landed,
        which then shows up misattributed to the *next* line in the
        transcript. Prefer `smoke` (which waits for an explicit pattern,
        not a quiet period) when timing matters.
        """
        while True:
            r, _, _ = select.select([self.proc.stdout], [], [], settle)
            if not r:
                break
            chunk = self.proc.stdout.read(65536)
            if not chunk:
                break
            self._buf += chunk
        out = strip_ansi(self._buf).decode(errors="replace")
        self._buf = b""
        return out

    def close(self) -> None:
        try:
            self.proc.terminate()
            self.proc.wait(timeout=3)
        except Exception:
            self.proc.kill()


def cmd_smoke(args: argparse.Namespace) -> int:
    user = f"smoke{int(time.time()) % 1000000}"
    password = "smokepass1"
    steps = []

    def step(name, fn):
        try:
            fn()
            steps.append((name, True, ""))
            print(f"PASS  {name}")
        except Exception as e:
            steps.append((name, False, str(e)))
            print(f"FAIL  {name}: {e}")

    c = BbsClient(args.host, args.port, args.known_hosts)
    try:
        step("connect + banner", lambda: c.read_until("Username"))
        step("register: NEW", lambda: (c.send("new"), c.read_until("Choose a username"))[1])
        step("register: username", lambda: (c.send(user), c.read_until("Choose a password"))[1])
        step("register: password", lambda: (c.send(password), c.read_until("Confirm password"))[1])

        def confirm():
            c.send(password)
            out = c.read_until("Main Menu")
            assert "Account created" in out, out
            assert user in out, out

        step("register: confirm -> main menu", confirm)

        step("menu: M -> board list", lambda: (c.send("m"), c.read_until(r"\[B\] to go back"))[1])

        step("boards: open board 1", lambda: (c.send("1"), c.read_until(r"\[B\]ack"))[1])

        subject = f"Smoke test post {user}"
        step("post: P -> subject prompt", lambda: (c.send("p"), c.read_until("Subject"))[1])
        step(
            "post: subject -> body prompt",
            lambda: (c.send(subject), c.read_until("Enter your message"))[1],
        )

        # The board is shared/persistent state -- other runs may have posted
        # to it already, so the new post is not necessarily #1. Find its
        # number by matching the unique subject in the post-create listing
        # (posts are always listed oldest-first, so ours is the last line).
        post_num = {}

        def post_body():
            c.send("line one of the body")
            c.send(".")
            out = c.read_until("Posted")
            assert subject in out, out
            m = re.search(r"(\d+)\. " + re.escape(subject), out)
            assert m, f"couldn't find posted subject's number in: {out!r}"
            post_num["n"] = int(m.group(1))

        step("post: body + '.' -> Posted", post_body)

        def read_back():
            c.send(f"r{post_num['n']}")
            out = c.read_until(r"\[B\]ack")
            assert subject in out, out
            assert "line one of the body" in out, out
            assert user in out, out

        step("read: rN shows posted content", read_back)

        step("nav: back to main menu", lambda: (c.send("b"), c.read_until("Main Menu"))[1])

        def logoff():
            c.send("l")
            out = c.read_until("Goodbye")
            assert "Goodbye" in out, out

        step("logoff: L -> goodbye + disconnect", logoff)
    finally:
        c.close()

    c2 = BbsClient(args.host, args.port, args.known_hosts)
    try:
        step("relogin: banner", lambda: c2.read_until("Username"))
        step("relogin: existing username -> password prompt", lambda: (c2.send(user), c2.read_until("Password"))[1])

        def relogin_confirm():
            c2.send(password)
            out = c2.read_until("Main Menu")
            assert "Welcome back" in out, out

        step("relogin: correct password -> main menu", relogin_confirm)
        step("relogin: logoff", lambda: (c2.send("l"), c2.read_until("Goodbye"))[1])
    finally:
        c2.close()

    failed = [s for s in steps if not s[1]]
    print(f"\n{len(steps) - len(failed)}/{len(steps)} steps passed")
    return 1 if failed else 0


def cmd_repl(args: argparse.Namespace) -> int:
    c = BbsClient(args.host, args.port, args.known_hosts)
    try:
        sys.stdout.write(c.drain(settle=1.0))
        sys.stdout.flush()
        for line in sys.stdin:
            line = line.rstrip("\n")
            c.send(line)
            sys.stdout.write(f"\n>>> {line}\n")
            sys.stdout.write(c.drain())
            sys.stdout.flush()
    finally:
        c.close()
    return 0


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--host", default="localhost")
    parser.add_argument("--port", type=int, default=2222)
    parser.add_argument("--known-hosts", default="/tmp/rust-bbs-known-hosts")
    sub = parser.add_subparsers(dest="cmd", required=True)
    sub.add_parser("smoke", help="run the scripted end-to-end flow")
    sub.add_parser("repl", help="pipe BBS commands in on stdin, get the transcript on stdout")
    args = parser.parse_args()

    if args.cmd == "smoke":
        return cmd_smoke(args)
    elif args.cmd == "repl":
        return cmd_repl(args)
    return 1


if __name__ == "__main__":
    sys.exit(main())
