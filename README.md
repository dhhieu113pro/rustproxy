# rustproxy

A native Rust port of opencode's Termux proxy (`proxy.py`), which carries all
of opencode's outbound traffic on Android because opencode (Bun/musl) cannot
resolve DNS itself.

**This is NOT faster than the Python proxy.** It was written as an experiment
in a self-contained, dependency-free binary. It matches, not beats, `proxy.py`.

## What it does

Listens on `127.0.0.1:8080`. For each `CONNECT host:port` request it resolves
the host via libc `getaddrinfo` (the bionic/Android resolver — the thing
opencode can't do), opens the TCP connection, replies
`200 Connection Established`, and pipes bytes both ways. TLS stays end-to-end
between the client and the origin; the proxy never decrypts anything.

It does not cache, filter, authenticate, or terminate TLS. HTTPS absolute-URL
forwarding and the legacy fixed-target reverse proxy are answered `502`
(unsupported) — opencode never sends them.

## Build

```
cargo build --release
```

Pure `std`, zero dependencies.

## Run

```
./target/release/rustproxy
```

Logs go to `$XDG_STATE_HOME/opencode/proxy.log` (or
`$HOME/.local/state/opencode/proxy.log`) with the same format as `proxy.py`.

## Test

```
cargo test                     # unit + integration (no network needed)
cargo test -- --ignored        # real-network CONNECT smoke (needs DNS/network)
```

## Env vars (defaults match proxy.py)

| Var | Default |
|-----|---------|
| `PORT` | `8080` |
| `MAX_CONNECTIONS` | `256` |
| `CONNECT_TIMEOUT` | `30` (sec) |
| `IDLE_TIMEOUT` | `300` (sec) |

## Does it replace proxy.py?

No. opencode's boot path still runs the Python `proxy.py`. Wiring this binary
in is a separate, explicit step — this project only builds and tests it
standalone.
