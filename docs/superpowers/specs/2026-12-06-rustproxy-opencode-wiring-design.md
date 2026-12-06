# Wire rustproxy into opencode's boot path

## Intent / why

The original rustproxy design (2026-12-05) explicitly deferred wiring the Rust
proxy into opencode's boot path ("only wire it in if the user asks"). The user
has now asked. Goal: opencode actually uses `rustproxy` on `127.0.0.1:8080`
instead of `python3 proxy.py`, while keeping proxy.py as a safe fallback so a
broken rustproxy can never brick opencode.

## Current state

- `rustproxy` merged to `main` (PR #1, `f576836`). Release binary builds
  (`target/release/rustproxy`, ~332KB), zero deps, std-only.
- Smoke-tested: real `CONNECT example.com:443` through the binary returns
  `200 Connection Established` — the bionic-DNS crux works on the binary.
- opencode boot path (Termux):
  - `$PREFIX/bin/opencode` wrapper: exports `HTTP(S)_PROXY=http://127.0.0.1:8080`,
    starts `python3 $PREFIX/libexec/opencode/proxy.py` if 8080 is closed, and
    launches `proxy-watchdog.sh`.
  - `$PREFIX/libexec/opencode/proxy-watchdog.sh`: flock-single-instance, checks
    port 8080 every `WATCHDOG_INTERVAL` (60s), restarts the proxy with
    `pkill -fx "python3 proxy.py"` if down, logs to
    `$XDG_STATE_HOME/opencode/proxy-watchdog.log`.
  - `$PREFIX/libexec/opencode/proxy.py`: existing Python proxy (kept as fallback).

## Approaches considered

1. **Install script in the rustproxy repo + edit system files** (chosen). Add a
   version-controlled, idempotent `scripts/wire-into-opencode.sh` to the repo
   that (a) copies the release binary to `$PREFIX/libexec/opencode/rustproxy`,
   (b) patches the wrapper and watchdog to prefer rustproxy and fall back to
   proxy.py, always with timestamped backups. PR it, then run it to actually
   wire opencode. Reproducible, reviewable, reversible.
2. **Hand-edit system files only, no repo change.** Smaller, but not
   version-controlled and not reproducible on another device. Rejected.
3. **Replace proxy.py entirely / delete it.** No fallback; bricks opencode if
   rustproxy has an edge case the Python version handled. Rejected (user's
   requirement is a safe fallback).

Chosen: approach 1.

## Design

### Install target
- Binary installed to `$PREFIX/libexec/opencode/rustproxy` (next to proxy.py).

### Wrapper change (`$PREFIX/bin/opencode`)
- Prefer `rustproxy` if `$PREFIX/libexec/opencode/rustproxy` is executable;
  else fall back to `python3 $PREFIX/libexec/opencode/proxy.py`. Start logic is
  unchanged otherwise (if 8080 closed, start the chosen proxy, then the
  watchdog).

### Watchdog change (`proxy-watchdog.sh`)
- Restart the *chosen* proxy: if rustproxy binary exists, `pkill -fx` + relaunch
  `rustproxy`; else the existing proxy.py path. So a missing/broken rustproxy
  self-heals back to proxy.py.

### Script properties
- Idempotent (safe to run repeatedly).
- Backs up any file it edits to `*.bak.<timestamp>` in place.
- Reversible: a `--unwire` flag restores from the newest backup (optional,
  cheap to add — gives the user an off switch).
- Runs the merge gate before use (`cargo build --release` clean, `cargo test`).

### Verification after wiring
- Kill the running python proxy.py on 8080, relaunch opencode wrapper's proxy
  path (or start rustproxy manually), and confirm a `CONNECT example.com:443`
  through 8080 returns `200 Connection Established`.
- Confirm `$XDG_STATE_HOME/opencode/proxy.log` shows rustproxy tunnel entries.
- OpenCode still connects to its model API (observational; the log + CONNECT
  check are the objective gate).

## Non-goals
- No performance claim (rustproxy was never a speed play).
- No change to rustproxy's behavior; it already matches proxy.py's CONNECT
  contract.

## Anti-goals
- Deleting proxy.py (loses the fallback the user requires).
- Editing system files without a version-controlled, idempotent installer.
