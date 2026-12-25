# rustproxy

A native Rust port of opencode's Termux proxy (`proxy.py`), which carries all
of opencode's outbound traffic on Android because opencode (Bun/musl) cannot
resolve DNS itself.

## What it does

By default, rustproxy listens on `127.0.0.1:8080`. For each `CONNECT host:port` request it resolves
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

The default build includes IPLocate support. On Termux it uses OpenSSL
and pkg-config at build time and `curl` to download the list. For the
standalone direct proxy with only Rust's standard library, run
`cargo build --release --no-default-features`.

## Run

```
./target/release/rustproxy
```

Logs go to `$XDG_STATE_HOME/opencode/proxy.log` (or
`$HOME/.local/state/opencode/proxy.log`) with the same format as `proxy.py`.

## Check public proxies

From `target/release/`, run one of these commands. The default protocol
selection is `auto`. You can also specify `http`, `https`, `socks4` or `socks5`.

```sh
./rustproxy --check           # list verified URLs and elapsed times once
./rustproxy --watch           # repeat the list every five minutes
./rustproxy --check socks5    # check only SOCKS5 proxies
PORT=8081 ./rustproxy --iplocate https
```

Checks download [IPLocate's combined list](https://github.com/iplocate/free-proxy-list)
directly over HTTPS. Only unique public IPv4 endpoints are eligible. Each pass
tries up to six per protocol in auto mode or 16 for a specific protocol, one
at a time. Each probe has five seconds to establish the tunnel, verify TLS
to `api.iplocate.io` and receive HTTP 200 for `HEAD /ip`. HTTPS proxies also
need a trusted certificate for their own IP. SOCKS4 uses local IPv4 resolution.
SOCKS5 can resolve names remotely.

`--check` exits unsuccessfully if the sample has no matches. `--watch` downloads
the feed every five minutes and advances to another sample after an empty
result. Status goes to stderr and verified rows go to stdout.

`--iplocate` starts the local HTTP CONNECT server. Wait for `IPLocate verified`
before using the listener. For the example above, test in another terminal with
`curl -x http://127.0.0.1:8081 https://api.iplocate.io/ip`. The server rechecks
its selected upstream every five minutes. If it fails, the server downloads
a new sample and looks for a replacement. While no upstream is verified, new
requests get 502. Existing tunnels stay on their original connection.

A successful check is specific to the test endpoint and time. Public proxies
can see destination addresses and traffic patterns. Keep certificate checks
enabled and avoid sending sensitive traffic through untrusted proxies.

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

Building rustproxy does not change the OpenCode launcher. Starting the binary
without arguments keeps the direct connection behavior. Public proxy use
requires an explicit command-line option.
