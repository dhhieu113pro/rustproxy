# Plan: wire rustproxy into opencode's boot path

Reference: `docs/superpowers/specs/2026-12-06-rustproxy-opencode-wiring-design.md`.

## Task 1 — Add `scripts/wire-into-opencode.sh`

Idempotent installer in the rustproxy repo:

1. Build `cargo build --release` if `target/release/rustproxy` is missing or
   stale; install a copy to `$PREFIX/libexec/opencode/rustproxy` (chmod 755).
   Never run outside Termux-like env without `PREFIX`.
2. Patch `$PREFIX/bin/opencode`: replace the "start python3 proxy.py" block so
   it prefers `$PREFIX/libexec/opencode/rustproxy` (if executable) and falls
   back to `python3 proxy.py`. Back up each file to `*.bak.<ts>` first.
3. Patch `$PREFIX/libexec/opencode/proxy-watchdog.sh`: restart the *chosen*
   proxy (rustproxy if present, else proxy.py).
4. `--unwire`: restore the newest `*.bak.<ts>` backups and remove the installed
   rustproxy binary.

**Expected checks**
- `bash -n` on the script passes.
- Re-running is a no-op (no backup churn on 2nd run).
- `cargo build --release` clean (no warnings); `cargo test` green (existing 13
  unit + 3 server tests).

## Task 2 — Run the script on this device

Run `scripts/wire-into-opencode.sh` to actually switch opencode to rustproxy.

**Expected checks**
- `$PREFIX/libexec/opencode/rustproxy` exists and is executable.
- `$PREFIX/bin/opencode` and `proxy-watchdog.sh` now reference rustproxy with
  a proxy.py fallback.
- A `CONNECT example.com:443` through `127.0.0.1:8080` returns `200`.

## Task 3 — Verify opencode still works

Restart the proxy on 8080 via the wrapper's proxy path (stop the old python
proxy first). Confirm the proxy log shows rustproxy tunnel entries and a real
CONNECT returns `200 Connection Established`.

**Expected checks**
- `$XDG_STATE_HOME/opencode/proxy.log` shows rustproxy entries after a CONNECT.
- No proxy.py fallback triggered.

## Merge gate
- `cargo build --release` (no warnings), `cargo test` (all green).
- Push `feat/wire-into-opencode`, open PR, review, squash-merge.
