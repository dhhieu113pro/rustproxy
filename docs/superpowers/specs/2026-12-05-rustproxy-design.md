# rustproxy — Rust port of opencode's Termux proxy.py

## Intent / why

opencode on Termux (Android) can't resolve DNS itself (Bun/musl networking),
so a small proxy on `127.0.0.1:8080` carries all its outbound traffic: it does
the `getaddrinfo` + TCP connect opencode can't, then tunnels bytes. The current
proxy is `python3 $PREFIX/libexec/opencode/proxy.py` (~318 lines, stdlib-only).

This project ports that proxy to native Rust. It is NOT a speed play (measured:
Python proxy is ~1.2% of one core; the bottleneck is DNS/TLS outside the proxy,
so a faster language saves nothing). The user wants a Rust version as an
experiment/learning exercise in a self-contained binary with zero runtime
dependency (no CPython).

## Goals

- Faithful, behavior-identical replacement for proxy.py's CONNECT tunneling.
- Pure `std::net`, thread-per-connection, zero cargo dependencies.
- Compiles with the installed toolchain: `rustc 1.100.1`, host
  `aarch64-linux-android`.
- Resource caps to match proxy.py: max concurrent connections, idle timeouts.
- Same logging contract (host, port, which side closed, errors) to
  `$HOME/.local/state/opencode/proxy.log`.

## Non-goals

- Not a performance improvement. Accept that it matches Python proxy speed.
- No TLS termination. TLS stays end-to-end opencode <-> server; the proxy only
  pipes bytes.
- No keep-alive / connection reuse (proxy.py answers `Connection: close`).
- No caching, filtering, or auth.
- Not replacing proxy.py in opencode's boot path yet. Build the binary, test it,
  and only wire it in if the user asks.

## Constraints

- Runs on Termux aarch64. No `/usr/bin/env` — but pure std means no shebang
  needed (it's a compiled binary).
- Target port 8080. It must not conflict with a running proxy.py — test on a
  different port first, then swap.
- Android's DNS must be reached through bionic (`getaddrinfo`). Rust `std::net`
  `TcpStream::connect` already calls libc `getaddrinfo`, so it inherits the same
  Android resolver that makes the Python proxy work. This is the crux: verify a
  Rust CONNECT tunnel actually resolves and connects on this device.

## Approaches considered

1. **Pure `std::net`, thread-per-connection** (chosen). Zero deps, mirrors
   proxy.py exactly (it already uses one thread per connection + `poll`).
   Smallest binary, no dependency tree, exact behavior match. Two copy threads
   per tunnel (client<->upstream) via blocking `io::copy`.
2. **tokio + hyper** — idiomatic async but pulls ~120+ crates, more code, and
   gains nothing: the proxy is I/O-bound passthrough, not CPU-bound. Rejected.
3. **tokio::net only (manual poll)** — middle ground, still a large dependency
   tree for no measurable benefit over std threads. Rejected.

Chosen: approach 1. Rationale: the whole point is a lean, self-contained
binary; adding tokio contradicts it, and thread-per-connection is exactly what
the proven Python version does.

## Design

Single binary `rustproxy`. Std only.

### Server
- `TcpListener::bind(("127.0.0.1", port))`, `set_nonblocking`? No — blocking
  accept loop, spawn a thread per accepted connection. Bound by
  `MAX_CONNECTIONS` (default 256): refuse with `503` when over (mirror
  proxy.py's `_reject`).
- Reads one HTTP request line + headers (up to a small cap) from the client.

### CONNECT tunnel (the critical path)
- Parse `CONNECT host:port`.
- `TcpStream::connect((host, port))` — this is the DNS+TCP step. Timeout 30s
  (proxy.py's `TUNNEL connect timeout`).
- Reply `HTTP/1.1 200 Connection Established\r\n\r\n`.
- Spawn two copy threads (client->upstream, upstream->client) with
  `io::copy`. On either side reaching EOF or error, shut the tunnel down and
  log which side closed.
- Idle timeout: if a tunnel sees no bytes for `TUNNEL_IDLE_TIMEOUT` (300s),
  close it (mirrors proxy.py's poll timeout teardown).

### Forward modes (legacy, lower priority)
- Absolute-URL forwarding (`GET https://...`): do an outbound `TcpStream` /
  plain HTTP forward. proxy.py used `urllib` (HTTPS-capable); pure-std Rust
  would need its own minimal HTTP client or hand to TLS. **Decision:** cover
  the `http://` absolute-forward with plain TCP (no TLS needed for the *proxy's
  own* hop? No — the proxy forwards HTTPS by opening a TLS client connection).
  To avoid pulling `native-tls`/`openssl` deps, keep this mode **out of scope
  for v1** and log a clear "unsupported forward" 502 if it appears. Rationale:
  opencode only ever uses CONNECT for HTTPS, and the absolute-URL HTTPS path
  would need a TLS client in the proxy, which std doesn't have. This is the one
  deliberate deviation; it is safe because opencode never triggers it.
- Fixed-target reverse proxy (`127.0.0.1:8080` in path): also out of v1 scope
  for the same TLS reason.

### Logging
- Append `host:port`, direction/side, and error text to
  `$HOME/.local/state/opencode/proxy.log` (durable path, same as fixed proxy.py),
  matching the `_log` format.

### Env / config
- `PORT` (8080), `MAX_CONNECTIONS` (256), `CONNECT_TIMEOUT` (30s),
  `IDLE_TIMEOUT` (300s) — read from env with the same defaults as proxy.py.

## What's left to the builder
- Exact thread-per-tunnel teardown: close both sockets when either copy thread
  ends (so an EOF on one side doesn't leak the other).
- Keep binary size down (std-only release build).
- Self-check: build, run on a test port, drive a real CONNECT tunnel through it,
  assert the log lines and that TLS succeeds end-to-end.

## Anti-goals (failure looks like)
- Adding cargo dependencies (contradicts the lean, dependency-free point).
- Breaking opencode's traffic in a way the Python proxy wouldn't.
- Claiming it's faster. It isn't, and shouldn't be presented as such.
