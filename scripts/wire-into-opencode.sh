#!/data/data/com.termux/files/usr/bin/sh
# wire-into-opencode.sh — install rustproxy as opencode's local HTTPS proxy,
# with proxy.py as a safe fallback. Idempotent; backs up every file it edits.
#
# Usage:
#   wire-into-opencode.sh            wire opencode to use rustproxy
#   wire-into-opencode.sh --unwire   restore from backups, remove rustproxy binary
#
# Only meaningful on Termux (Android). PREFIX defaults to the Termux prefix.

set -e
PREFIX="${PREFIX:-/data/data/com.termux/files/usr}"
OPDIR="$PREFIX/libexec/opencode"
RUSTPROXY="$OPDIR/rustproxy"
WRAPPER="$PREFIX/bin/opencode"
WATCHDOG="$OPDIR/proxy-watchdog.sh"
PROXY_PY="$OPDIR/proxy.py"
REPO_DIR="$(cd "$(dirname "$0")/.." && pwd -P)"

ts() { date '+%Y%m%d-%H%M%S'; }

# Back up a file before wiring, but only once and never back up an already-wired
# file (so --unwire always restores the true original). Call backup() only when
# the file is NOT yet wired.
backup() {
  f="$1"
  [ -f "$f" ] || return 0
  # Never capture an already-wired file: --unwire must restore the true original.
  if grep -q '__PROXY=' "$f" 2>/dev/null; then
    echo "  $f already wired; no backup made"
    return 0
  fi
  if ls "$f".bak.* >/dev/null 2>&1; then
    echo "  backup exists for $f; skipping"
    return 0
  fi
  b="$f.bak.$(ts)"
  cp -p "$f" "$b"
  echo "  backup $f -> $b"
}

# --- unwire: restore newest backups, drop binary -----------------------------
if [ "$1" = "--unwire" ]; then
  for f in "$WRAPPER" "$WATCHDOG"; do
    newest="$(ls -t "$f".bak.* 2>/dev/null | head -1 || true)"
    if [ -n "$newest" ]; then
      cp -p "$newest" "$f"
      echo "  restored $f <- $newest"
    fi
  done
  rm -f "$RUSTPROXY"
  echo "  removed $RUSTPROXY"
  echo "done: opencode uses proxy.py again. Run without --unwire to re-wire."
  exit 0
fi

echo "== wiring opencode to use rustproxy (fallback proxy.py) =="

# --- 1. build + install binary ----------------------------------------------
if [ ! -x "$RUSTPROXY" ] || [ "$REPO_DIR/target/release/rustproxy" -nt "$RUSTPROXY" ]; then
  echo "-- building rustproxy (release)"
  ( cd "$REPO_DIR" && cargo build --release 2>&1 | tail -1 )
fi
install -m 0755 "$REPO_DIR/target/release/rustproxy" "$RUSTPROXY"
echo "-- installed $RUSTPROXY ($(wc -c < "$RUSTPROXY") bytes)"

# --- 2. patch wrapper ---------------------------------------------------------
backup "$WRAPPER"

# Choose the proxy binary: rustproxy if present, else proxy.py. Both wrapper
# and watchdog apply the same rule, so they never disagree on which to run.
# Absolute paths only: the wrapper does not define OPDIR.
WRAPPER_CHOOSE='__PROXY="/data/data/com.termux/files/usr/libexec/opencode/rustproxy"
[ -x "$__PROXY" ] || __PROXY="/data/data/com.termux/files/usr/libexec/opencode/proxy.py"'

# New start block: prefer the chosen proxy; keep the watchdog.
NEW_WRAPPER_BLOCK='if [ -f "/data/data/com.termux/files/usr/libexec/opencode/proxy.py" ] || [ -x "/data/data/com.termux/files/usr/libexec/opencode/rustproxy" ]; then
  if ! python3 -c '\''import socket; s = socket.socket(); s.settimeout(1); s.connect(("127.0.0.1", 8080)); s.close()'\'' 2>/dev/null; then
    PROXY_DEBUG=1 nohup "$__PROXY" >/dev/null 2>&1 &
    sleep 0.3
  fi
  # Keep the proxy watchdog alive. flock inside makes it single-instance,
  # so launching it on every wrapper invocation is safe.
  if [ -x "/data/data/com.termux/files/usr/libexec/opencode/proxy-watchdog.sh" ]; then
    nohup "/data/data/com.termux/files/usr/libexec/opencode/proxy-watchdog.sh" >/dev/null 2>&1 &
  fi
fi'

python3 - "$WRAPPER" "$WRAPPER_CHOOSE" "$NEW_WRAPPER_BLOCK" <<'PY'
import re, sys
path, choose, block = sys.argv[1], sys.argv[2], sys.argv[3]
src = open(path).read()
if "__PROXY=" in src:
    print("  wrapper already wired; leaving unchanged")
    sys.exit(0)
anchor = "# Start the Python proxy if it isn't listening"
assert anchor in src, "wrapper comment anchor not found"
# Replace the whole old proxy-start block (comment through its closing fi)
# with the chooser + new block. Match to the STANDALONE=1 marker so we never
# overshoot into unrelated code.
pat = re.compile(re.escape(anchor) + r".*?\nfi\n(?=STANDALONE=1)", re.S)
m = pat.search(src)
assert m, "wrapper proxy block not found"
src = src[:m.start()] + anchor + "\n" + choose + "\n\n" + block + "\n" + src[m.end():]
open(path, "w").write(src)
print("  patched", path)
PY

# --- 3. patch watchdog ---------------------------------------------------------
backup "$WATCHDOG"
python3 - "$WATCHDOG" "$RUSTPROXY" "$PROXY_PY" <<'PY'
import sys
path, rp, pp = sys.argv[1], sys.argv[2], sys.argv[3]
src = open(path).read()
if "__PROXY=" in src:
    print("  watchdog already wired; leaving unchanged")
    sys.exit(0)
# Introduce a chooser + start/stop commands keyed on the binary.
old_proxy = 'PROXY_PY="/data/data/com.termux/files/usr/libexec/opencode/proxy.py"'
assert old_proxy in src, "watchdog PROXY_PY anchor not found"
choose = '__RUSTPROXY="%s"\n__PROXY_PY="%s"\n__PROXY="$__RUSTPROXY"\n[ -x "$__RUSTPROXY" ] || __PROXY="$__PROXY_PY"' % (rp, pp)
src = src.replace(old_proxy, choose)

# start_proxy: kill by the chosen binary's basename, launch the chosen binary.
old_kill = 'pkill -fx "python3 ${PROXY_PY}" 2>/dev/null'
new_kill = 'pkill -fx "${__PROXY}" 2>/dev/null\n  [ "$__PROXY" != "$__PROXY_PY" ] && pkill -fx "python3 ${__PROXY_PY}" 2>/dev/null'
assert old_kill in src, "watchdog kill anchor not found"
src = src.replace(old_kill, new_kill)

old_launch = 'PROXY_DEBUG=1 nohup python3 "${PROXY_PY}" >/dev/null 2>&1 9>&- &'
new_launch = 'PROXY_DEBUG=1 nohup "${__PROXY}" >/dev/null 2>&1 9>&- &'
assert old_launch in src, "watchdog launch anchor not found"
src = src.replace(old_launch, new_launch)

# Log lines that say proxy.py — cosmetic, keep them accurate.
src = src.replace('restarting proxy.py', 'restarting proxy').replace('proxy.py restarted OK', 'proxy restarted OK').replace('proxy.py restart FAILED', 'proxy restart FAILED')
open(path, "w").write(src)
print("  patched", path)
PY

echo "== done =="
echo "  opencode now starts: $RUSTPROXY (falls back to $PROXY_PY)"
