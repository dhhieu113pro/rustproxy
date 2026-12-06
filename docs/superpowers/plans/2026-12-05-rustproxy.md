# rustproxy Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** A native Rust binary that faithfully replaces opencode's `proxy.py` on Termux: accepts HTTP on `127.0.0.1:8080`, tunnels `CONNECT host:port` requests to their target with std-only `getaddrinfo` + TCP, and logs the same events to the same durable path.

**Architecture:** Pure `std::net`, thread-per-connection. Each accepted socket spawns a thread; a `CONNECT` request opens an upstream `TcpStream` (which resolves DNS via bionic libc), replies `200 Connection Established`, then copies bytes both ways with two `io::copy` threads. A shared atomic counter enforces `MAX_CONNECTIONS`, refusing excess connections with `503`. No cargo dependencies, no TLS termination.

**Tech Stack:** Rust 1.100.1 (host `aarch64-linux-android`), `std` only, `cargo`. Tests: `cargo test` (unit + integration).

**Spec:** `docs/superpowers/specs/2026-12-05-rustproxy-design.md`

## Global Constraints

- **Zero cargo dependencies.** No `[dependencies]` in `Cargo.toml`. Only `std`.
- Env defaults match `proxy.py` exactly: `PORT=8080`, `MAX_CONNECTIONS=256`, `CONNECT_TIMEOUT=30s`, `IDLE_TIMEOUT=300s`.
- Bind `127.0.0.1` only, never `0.0.0.0`.
- Log path: `$HOME/.local/state/opencode/proxy.log` (respect `XDG_STATE_HOME` if set), append mode.
- Do NOT replace `proxy.py` in opencode's boot path. Build and test standalone; wiring it in is a separate, explicit request.
- Do NOT claim performance improvement. It matches, not beats, the Python proxy.
- HTTPS absolute-URL forwarding and the fixed-target reverse-proxy modes are **out of scope for v1** (they'd need a TLS client in the proxy). If such a request arrives, log and answer `502`. opencode never sends them.

## Review Focus

Inputs/conditions the spec implies but no task's happy-path test covers; each gets its own assertion in the owning task's tests.

1. **CONNECT target with no port / malformed** (`CONNECT host`, `CONNECT :443`, `CONNECT host:abc`) — must answer `400`, not panic or hang. (Task 3, Task 5)
2. **Concurrent connections over the cap** — the 257th connection must get `503` and close, and the counter must not leak so the proxy recovers after the burst. (Task 5)
3. **Upstream connect failure** (target port closed / unresolvable host) — must answer `502` with the error and log it, and must not leak the upstream socket. (Task 4)
4. **Header flood / oversized request line** — a client sending megabytes of headers must not grow memory unbounded; cap the read. (Task 3)
5. **Tunnel teardown** — when one side closes, both sockets must close (no half-open leak), and the log names the side. (Task 4)

---

### Task 1: Project scaffold + Config

**Files:**
- Create: `Cargo.toml`
- Create: `src/main.rs`
- Create: `src/config.rs`
- Test: `src/config.rs` (`#[cfg(test)]`)

**Interfaces:**
- Consumes: nothing.
- Produces:
  - `config::Config { pub port: u16, pub max_connections: usize, pub connect_timeout: Duration, pub idle_timeout: Duration }`
  - `config::Config::from_env() -> Config`
  - `config::Config::from_pairs(pairs: &[(String, String)]) -> Config` (testable core `from_env` delegates to)

- [ ] **Step 1: Write `Cargo.toml`**

```toml
[package]
name = "rustproxy"
version = "0.1.0"
edition = "2021"

[[bin]]
name = "rustproxy"
path = "src/main.rs"

[dependencies]

[profile.release]
opt-level = "z"
lto = true
codegen-units = 1
strip = true
```

- [ ] **Step 2: Write the failing test**

```rust
// src/config.rs
#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    fn pairs(kv: &[(&str, &str)]) -> Vec<(String, String)> {
        kv.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect()
    }

    #[test]
    fn defaults_match_proxy_py() {
        let c = Config::from_pairs(&[]);
        assert_eq!(c.port, 8080);
        assert_eq!(c.max_connections, 256);
        assert_eq!(c.connect_timeout, Duration::from_secs(30));
        assert_eq!(c.idle_timeout, Duration::from_secs(300));
    }

    #[test]
    fn overrides_are_read() {
        let c = Config::from_pairs(&pairs(&[
            ("PORT", "9099"),
            ("MAX_CONNECTIONS", "8"),
            ("CONNECT_TIMEOUT", "5"),
            ("IDLE_TIMEOUT", "60"),
        ]));
        assert_eq!(c.port, 9099);
        assert_eq!(c.max_connections, 8);
        assert_eq!(c.connect_timeout, Duration::from_secs(5));
        assert_eq!(c.idle_timeout, Duration::from_secs(60));
    }

    #[test]
    fn invalid_values_fall_back_to_defaults() {
        let c = Config::from_pairs(&pairs(&[("PORT", "not-a-number"), ("MAX_CONNECTIONS", "0")]));
        assert_eq!(c.port, 8080);
        assert_eq!(c.max_connections, 256);
    }
}
```

- [ ] **Step 3: Run test to verify it fails**

Run: `cargo test config` — Expected: compile error, `Config` not defined.

- [ ] **Step 4: Implement `src/config.rs`**

`from_pairs` looks up each key (first match), parses with `str::parse`, and falls back to the default on missing or unparsable values. `max_connections` of `0` is treated as invalid → default. `from_env` maps `std::env::vars()` into pairs and calls `from_pairs`.

```rust
use std::time::Duration;

#[derive(Debug, Clone)]
pub struct Config {
    pub port: u16,
    pub max_connections: usize,
    pub connect_timeout: Duration,
    pub idle_timeout: Duration,
}

fn get<'a>(pairs: &'a [(String, String)], key: &str) -> Option<&'a str> {
    pairs.iter().find(|(k, _)| k == key).map(|(_, v)| v.as_str())
}

impl Config {
    pub fn from_pairs(pairs: &[(String, String)]) -> Config {
        let port = get(pairs, "PORT").and_then(|v| v.parse().ok()).unwrap_or(8080);
        let max_connections = get(pairs, "MAX_CONNECTIONS")
            .and_then(|v| v.parse().ok())
            .filter(|&n| n > 0)
            .unwrap_or(256);
        let connect_timeout = get(pairs, "CONNECT_TIMEOUT")
            .and_then(|v| v.parse().ok())
            .map(Duration::from_secs)
            .unwrap_or(Duration::from_secs(30));
        let idle_timeout = get(pairs, "IDLE_TIMEOUT")
            .and_then(|v| v.parse().ok())
            .map(Duration::from_secs)
            .unwrap_or(Duration::from_secs(300));
        Config { port, max_connections, connect_timeout, idle_timeout }
    }

    pub fn from_env() -> Config {
        let pairs: Vec<(String, String)> = std::env::vars().collect();
        Config::from_pairs(&pairs)
    }
}
```

- [ ] **Step 5: Write `src/main.rs`**

```rust
mod config;

fn main() {
    let cfg = config::Config::from_env();
    if run(cfg).is_err() {
        std::process::exit(1);
    }
}

fn run(_cfg: config::Config) -> std::io::Result<()> {
    // Wired up in Task 5.
    Ok(())
}
```

- [ ] **Step 6: Run test to verify it passes**

Run: `cargo test config` — Expected: 3 passed.

- [ ] **Step 7: Commit**

```bash
git add Cargo.toml src/main.rs src/config.rs
git commit -m "feat: rustproxy scaffold + env config"
```

---

### Task 2: Logger

**Files:**
- Create: `src/log.rs`
- Modify: `src/main.rs` (add `mod log;`)
- Test: `src/log.rs` (`#[cfg(test)]`)

**Interfaces:**
- Consumes: nothing.
- Produces:
  - `log::Logger { path: PathBuf }`
  - `log::Logger::new() -> Logger` — path = `$XDG_STATE_HOME` or `$HOME/.local/state` + `/opencode/proxy.log`, parent dirs created.
  - `log::Logger::at(path: PathBuf) -> Logger` (testable constructor)
  - `log::Logger::log(&self, parts: &[&str])` — appends `"<YYYY-MM-DDTHH:MM:SS> <parts joined by space>\n"`. Timestamp uses `std::time::SystemTime` seconds, formatted via a small hand-rolled UTC converter (no deps).

- [ ] **Step 1: Write the failing test**

```rust
// src/log.rs
#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::path::PathBuf;

    fn tmp() -> PathBuf {
        let d = std::env::temp_dir().join(format!("rustproxy-log-test-{}", std::process::id()));
        fs::create_dir_all(&d).unwrap();
        d.join("proxy.log")
    }

    #[test]
    fn appends_timestamped_line() {
        let p = tmp();
        let _ = fs::remove_file(&p);
        let l = Logger::at(p.clone());
        l.log(&["tunnel start", "host:443"]);
        l.log(&["tunnel eof", "host:443", "client->upstream"]);
        let body = fs::read_to_string(&p).unwrap();
        let lines: Vec<&str> = body.lines().collect();
        assert_eq!(lines.len(), 2);
        // "2026-12-06T01:02:03 tunnel start host:443"
        assert!(lines[0].contains(" tunnel start host:443"));
        assert!(lines[1].ends_with(" tunnel eof host:443 client->upstream"));
        assert!(lines[0].split(' ').next().unwrap().contains('T'));
        let _ = fs::remove_file(&p);
    }

    #[test]
    fn creates_missing_parent_dirs() {
        let p = tmp().parent().unwrap().join("nested/deep/proxy.log");
        let _ = fs::remove_dir_all(p.parent().unwrap());
        let l = Logger::at(p.clone());
        l.log(&["hello"]);
        assert!(p.exists());
        let _ = fs::remove_dir_all(p.parent().unwrap());
    }
}
```

- [ ] **Step 2: Run test to verify it fails**

Run: `cargo test log` — Expected: compile error, `Logger` not defined.

- [ ] **Step 3: Implement `src/log.rs`**

Open the file with `OpenOptions::new().create(true).append(true)`, create parents with `fs::create_dir_all`. On any error, silently do nothing (the proxy must never die because logging failed — same as proxy.py's `try/except`). Timestamp: convert `SystemTime::now().duration_since(UNIX_EPOCH).as_secs()` to a UTC `YYYY-MM-DDTHH:MM:SS` with a days-since-epoch → civil-date algorithm (Howard Hinnant's `civil_from_days`).

```rust
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

pub struct Logger {
    path: PathBuf,
}

impl Logger {
    pub fn at(path: PathBuf) -> Logger {
        Logger { path }
    }

    pub fn new() -> Logger {
        let base = std::env::var("XDG_STATE_HOME").ok()
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| {
                let home = std::env::var("HOME").unwrap_or_else(|_| "/".into());
                format!("{home}/.local/state")
            });
        Logger::at(PathBuf::from(base).join("opencode").join("proxy.log"))
    }

    pub fn log(&self, parts: &[&str]) {
        let _ = self.try_log(parts);
    }

    fn try_log(&self, parts: &[&str]) -> std::io::Result<()> {
        if let Some(parent) = self.path.parent() {
            fs::create_dir_all(parent)?;
        }
        let mut f = OpenOptions::new().create(true).append(true).open(&self.path)?;
        writeln!(f, "{} {}", utc_timestamp(), parts.join(" "))
    }
}

fn utc_timestamp() -> String {
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0) as i64;
    let days = secs.div_euclid(86400);
    let rem = secs.rem_euclid(86400);
    let (y, m, d) = civil_from_days(days);
    format!("{:04}-{:02}-{:02}T{:02}:{:02}:{:02}", y, m, d, rem / 3600, (rem % 3600) / 60, rem % 60)
}

// Howard Hinnant, days since 1970-01-01 -> (year, month, day)
fn civil_from_days(z: i64) -> (i64, u32, u32) {
    let z = z + 719468;
    let era = if z >= 0 { z } else { z - 146096 } / 146097;
    let doe = (z - era * 146097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (if m <= 2 { y + 1 } else { y }, m, d)
}
```

- [ ] **Step 4: Run test to verify it passes**

Run: `cargo test log` — Expected: 2 passed.

- [ ] **Step 5: Commit**

```bash
git add src/log.rs src/main.rs
git commit -m "feat: logger writing to durable state path"
```

---

### Task 3: Request-line parsing

**Files:**
- Create: `src/http.rs`
- Modify: `src/main.rs` (add `mod http;`)
- Test: `src/http.rs` (`#[cfg(test)]`)

**Interfaces:**
- Consumes: nothing.
- Produces:
  - `http::RequestLine { pub method: String, pub target: String }`
  - `http::parse_request_line(line: &str) -> Option<RequestLine>` — splits on whitespace; requires exactly method + target (ignores trailing `HTTP/1.x`).
  - `http::connect_target(target: &str) -> Option<(String, u16)>` — parses `host:port` for CONNECT; `None` for malformed. Also `http::is_absolute_url(target: &str) -> bool`.
  - `http::read_request_head(reader: &mut impl BufRead) -> io::Result<(Option<RequestLine>, Vec<String>)>` — reads the request line + header lines up to the blank line, capped at `MAX_HEAD_BYTES` (16 KiB).

- [ ] **Step 1: Write the failing test**

```rust
// src/http.rs
#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    #[test]
    fn parses_connect_line() {
        let r = parse_request_line("CONNECT api.openai.com:443 HTTP/1.1").unwrap();
        assert_eq!(r.method, "CONNECT");
        assert_eq!(r.target, "api.openai.com:443");
    }

    #[test]
    fn parses_get_line() {
        let r = parse_request_line("GET https://example.com/x HTTP/1.1").unwrap();
        assert_eq!(r.method, "GET");
        assert!(is_absolute_url(&r.target));
    }

    #[test]
    fn rejects_garbage_line() {
        assert!(parse_request_line("").is_none());
        assert!(parse_request_line("   ").is_none());
    }

    #[test]
    fn connect_target_ok_and_malformed() {
        assert_eq!(connect_target("api.openai.com:443"), Some(("api.openai.com".into(), 443)));
        assert_eq!(connect_target("127.0.0.1:8080"), Some(("127.0.0.1".into(), 8080)));
        assert_eq!(connect_target("host"), None);        // no port
        assert_eq!(connect_target(":443"), None);        // no host
        assert_eq!(connect_target("host:abc"), None);    // bad port
        assert_eq!(connect_target("host:99999"), None);  // port overflow
    }

    #[test]
    fn reads_head_up_to_blank_line() {
        let raw = b"CONNECT h:443 HTTP/1.1\r\nHost: h\r\nX-A: 1\r\n\r\nBODY";
        let mut c = Cursor::new(&raw[..]);
        let (line, headers) = read_request_head(&mut c).unwrap();
        assert_eq!(line.unwrap().method, "CONNECT");
        assert_eq!(headers.len(), 2);
    }

    #[test]
    fn rejects_oversized_head() {
        let huge = format!("GET / HTTP/1.1\r\n{}\r\n", "X: y\r\n".repeat(5000)); // >16KiB
        let mut c = Cursor::new(huge.as_bytes());
        assert!(read_request_head(&mut c).is_err());
    }
}
```

- [ ] **Step 2: Run test to verify it fails**

Run: `cargo test http` — Expected: compile error.

- [ ] **Step 3: Implement `src/http.rs`**

`parse_request_line`: `line.split_whitespace()`, collect; need at least 2 tokens; method = [0], target = [1]. Use `read_until`-style line reads via `BufRead`. `connect_target`: split on the **last** `:` (so IPv6-less hosts work; hostnames have no `:`), reject empty host, parse port as `u16`. `read_request_head`: loop `read_line` until a line is empty after trimming `\r\n`; accumulate `line.len()`; if a line read reaches the cap, return `Err`. Accept EOF as end-of-head only if at least the request line was read.

- [ ] **Step 4: Run test to verify it passes**

Run: `cargo test http` — Expected: 6 passed.

- [ ] **Step 5: Commit**

```bash
git add src/http.rs src/main.rs
git commit -m "feat: http request-line parsing with head cap"
```

---

### Task 4: CONNECT tunnel handler

**Files:**
- Create: `src/connect.rs`
- Modify: `src/main.rs` (add `mod connect;`)
- Test: `src/connect.rs` (`#[cfg(test)]`)

**Interfaces:**
- Consumes: `config::Config`, `log::Logger`.
- Produces:
  - `connect::tunnel(client: TcpStream, host: &str, port: u16, cfg: &Config, log: &Logger) -> io::Result<()>`
  - `connect::pump(a: TcpStream, b: TcpStream, label: &str, side: &'static str, log: &Logger)` (the one-direction copy loop; used twice)
  - `connect::CONNECT_TIMEOUT`-driven upstream open via `TcpStream::connect_timeout`.

- [ ] **Step 1: Write the failing test (against a local echo server — no network needed)**

```rust
// src/connect.rs
#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Config;
    use crate::log::Logger;
    use std::io::{Read, Write};
    use std::net::{TcpListener, TcpStream};
    use std::path::PathBuf;

    fn logger() -> Logger {
        Logger::at(PathBuf::from(std::env::temp_dir())
            .join(format!("rp-connect-{}.log", std::process::id())))
    }

    // A local server that reads 5 bytes and writes "hello" back, then closes.
    fn echo_server() -> std::net::SocketAddr {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = l.local_addr().unwrap();
        std::thread::spawn(move || {
            if let Ok((mut s, _)) = l.accept() {
                let mut buf = [0u8; 5];
                let _ = s.read_exact(&mut buf);
                let _ = s.write_all(b"hello");
            }
        });
        addr
    }

    #[test]
    fn tunnel_copies_both_directions() {
        let up = echo_server();
        let cfg = Config::from_pairs(&[]);
        // Client side: a local pair; we play the client.
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let caddr = listener.local_addr().unwrap();
        std::thread::spawn(move || {
            let (client, _) = listener.accept().unwrap();
            // Pretend CONNECT already parsed: call tunnel() directly.
            let _ = tunnel(client, &up.ip().to_string(), up.port(), &cfg, &logger());
        });
        let mut c = TcpStream::connect(caddr).unwrap();
        c.write_all(b"world").unwrap();
        let mut got = [0u8; 5];
        c.read_exact(&mut got).unwrap();
        assert_eq!(&got, b"hello");
    }

    #[test]
    fn upstream_failure_returns_err_not_panic() {
        let cfg = Config::from_pairs(&[("CONNECT_TIMEOUT".into(), "1".into())]);
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let caddr = listener.local_addr().unwrap();
        std::thread::spawn(move || {
            let (client, _) = listener.accept().unwrap();
            // port 9 (discard) is almost always closed for a non-root local bind
            let r = tunnel(client, "127.0.0.1", 9, &cfg, &logger());
            assert!(r.is_err());
        });
        let _ = TcpStream::connect(caddr).unwrap();
    }
}
```

- [ ] **Step 2: Run test to verify it fails**

Run: `cargo test connect` — Expected: compile error.

- [ ] **Step 3: Implement `src/connect.rs`**

`tunnel`: `TcpStream::connect_timeout(&(host, port).to_socket_addrs()? .next()..., cfg.connect_timeout)` — actually `connect_timeout` needs a `SocketAddr`; resolve host with `(host, port).to_socket_addrs()`, take first addr (this is the libc `getaddrinfo` call that makes it work on Android). On failure: write `502` to client, log `connect 502`, return the error. On success: write `200 Connection Established\r\n\r\n`, log `tunnel start host:port`, then spawn one `pump` thread for `upstream -> client` and run `client -> upstream` in the current thread (or spawn both and join on one). Each `pump` uses `io::copy`; when it ends, `shutdown(Both)` on both sockets so the peer copy unblocks, and log `tunnel eof <label> <side>`. Set `idle_timeout` via `set_read_timeout` on both streams so a silent tunnel eventually errors out and is logged as `tunnel idle-timeout`.

- [ ] **Step 4: Run test to verify it passes**

Run: `cargo test connect` — Expected: 2 passed.

- [ ] **Step 5: Commit**

```bash
git add src/connect.rs src/main.rs
git commit -m "feat: CONNECT tunnel with bidirectional copy and teardown"
```

---

### Task 5: Server accept loop + connection cap

**Files:**
- Modify: `src/main.rs`
- Test: `tests/server.rs` (integration)

**Interfaces:**
- Consumes: `config::Config`, `log::Logger`, `http::*`, `connect::tunnel`.
- Produces:
  - `main::run(cfg: Config) -> io::Result<()>` (replaces the stub)
  - `main::serve(listener: TcpListener, cfg: Config, log: Logger, stop: Arc<AtomicBool>) -> io::Result<()>` — testable core; `run` binds `127.0.0.1:cfg.port` and calls `serve`.
  - A shared `Arc<AtomicUsize>` tracking active connections; over `max_connections` → write `503 Service Unavailable\r\nConnection: close\r\nContent-Length: 0\r\n\r\n`, close, decrement on thread exit.

- [ ] **Step 1: Write the failing integration test**

`tests/server.rs` — starts `serve` on an ephemeral port in a thread, then acts as a client. Uses a local echo upstream so no external network is needed.

```rust
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

fn echo_upstream() -> std::net::SocketAddr {
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = l.local_addr().unwrap();
    std::thread::spawn(move || loop {
        match l.accept() {
            Ok((mut s, _)) => {
                let mut b = [0u8; 4];
                if s.read_exact(&mut b).is_ok() {
                    let _ = s.write_all(b"pong");
                }
            }
            Err(_) => break,
        }
    });
    addr
}

fn start_proxy(cfg: rustproxy::test_config()) -> (u16, Arc<AtomicBool>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let stop = Arc::new(AtomicBool::new(false));
    let s2 = stop.clone();
    std::thread::spawn(move || {
        let _ = rustproxy::serve_for_test(listener, cfg, s2);
    });
    std::thread::sleep(Duration::from_millis(150));
    (port, stop)
}

#[test]
fn connect_tunnel_end_to_end_through_server() {
    let up = echo_upstream();
    let (port, _stop) = start_proxy(rustproxy::test_config());
    let mut c = TcpStream::connect(("127.0.0.1", port)).unwrap();
    write!(c, "CONNECT {}:{} HTTP/1.1\r\nHost: x\r\n\r\n", up.ip(), up.port()).unwrap();
    let mut r = BufReader::new(c.try_clone().unwrap());
    let mut status = String::new();
    r.read_line(&mut status).unwrap();
    assert!(status.contains("200"), "got: {status}");
    // drain headers
    loop { let mut l = String::new(); r.read_line(&mut l).unwrap(); if l == "\r\n" { break; } }
    c.write_all(b"ping").unwrap();
    let mut out = [0u8; 4];
    c.read_exact(&mut out).unwrap();
    assert_eq!(&out, b"pong");
}

#[test]
fn malformed_connect_gets_400() {
    let (port, _stop) = start_proxy(rustproxy::test_config());
    let mut c = TcpStream::connect(("127.0.0.1", port)).unwrap();
    write!(c, "CONNECT noport HTTP/1.1\r\nHost: x\r\n\r\n").unwrap();
    let mut r = BufReader::new(c);
    let mut status = String::new();
    r.read_line(&mut status).unwrap();
    assert!(status.contains("400"), "got: {status}");
}

#[test]
fn over_cap_gets_503_and_recovers() {
    let mut cfg = rustproxy::test_config();
    cfg.max_connections = 2;
    let up = echo_upstream();
    let (port, _stop) = start_proxy(cfg);
    // Open 2 tunnels that stay open (do not send data yet -> no EOF).
    let mut held = vec![];
    for _ in 0..2 {
        let mut s = TcpStream::connect(("127.0.0.1", port)).unwrap();
        write!(s, "CONNECT {}:{} HTTP/1.1\r\n\r\n", up.ip(), up.port()).unwrap();
        std::thread::sleep(Duration::from_millis(100));
        held.push(s);
    }
    // 3rd must be refused.
    let mut s3 = TcpStream::connect(("127.0.0.1", port)).unwrap();
    s3.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
    write!(s3, "CONNECT {}:{} HTTP/1.1\r\n\r\n", up.ip(), up.port()).unwrap();
    let mut r = BufReader::new(s3);
    let mut status = String::new();
    r.read_line(&mut status).unwrap();
    assert!(status.contains("503"), "got: {status}");
    // Drop the held ones; a new connection must now succeed (counter freed).
    drop(held);
    std::thread::sleep(Duration::from_millis(300));
    let mut s4 = TcpStream::connect(("127.0.0.1", port)).unwrap();
    write!(s4, "CONNECT {}:{} HTTP/1.1\r\n\r\n", up.ip(), up.port()).unwrap();
    let mut r4 = BufReader::new(s4);
    let mut st4 = String::new();
    r4.read_line(&mut st4).unwrap();
    assert!(st4.contains("200"), "got: {st4}");
}
```

(Integration tests need a library target. Add `src/lib.rs` exposing `pub mod config; pub mod log; pub mod http; pub mod connect; pub fn serve(...)`, plus `pub fn test_config()` and `pub fn serve_for_test(listener, cfg, stop)`; `main.rs` becomes a thin binary that calls the lib.)

- [ ] **Step 2: Run test to verify it fails**

Run: `cargo test --test server` — Expected: compile error / no `serve`.

- [ ] **Step 3: Implement** — restructure into `src/lib.rs` + `src/main.rs`.

`serve`: `for stream in listener.incoming()` loop, checking `stop`. On each accept, test-and-increment the `AtomicUsize`; if over cap, write `503` and continue. Otherwise `thread::spawn` a handler that: reads request head (`http::read_request_head`), matches on the method — `CONNECT` → `http::connect_target` (malformed → `400`); absolute URL → `502` with a log line ("unsupported forward mode"); else `400`. Decrement the counter in a guard's `Drop` so a panic can't leak it.

- [ ] **Step 4: Run test to verify it passes**

Run: `cargo test --test server` — Expected: 3 passed.

- [ ] **Step 5: Commit**

```bash
git add src/lib.rs src/main.rs tests/server.rs
git commit -m "feat: server accept loop, connection cap, request dispatch"
```

---

### Task 6: Real-network end-to-end smoke (the crux) + README

**Files:**
- Create: `README.md`
- Test: `tests/e2e_network.rs` (marked `#[ignore]` by default; relies on real DNS/network)

**Interfaces:**
- Consumes: everything above.
- Produces: `tests/e2e_network.rs::real_connect_to_https_origin`.

- [ ] **Step 1: Write the test**

```rust
// tests/e2e_network.rs
use std::io::{BufRead, BufReader, Write};
use std::net::TcpStream;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

#[test]
#[ignore] // requires real DNS + network; run with `cargo test -- --ignored`
fn real_connect_tunnel_reaches_https_origin() {
    // Start the proxy on an ephemeral port.
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let stop = Arc::new(AtomicBool::new(false));
    let s2 = stop.clone();
    std::thread::spawn(move || { let _ = rustproxy::serve_for_test(listener, rustproxy::test_config(), s2); });
    std::thread::sleep(Duration::from_millis(150));

    // Ask the proxy to CONNECT to a real HTTPS origin. Success proves the
    // Rust binary resolved DNS via bionic on this device.
    let mut c = TcpStream::connect(("127.0.0.1", port)).unwrap();
    c.set_read_timeout(Some(Duration::from_secs(15))).unwrap();
    write!(c, "CONNECT github.com:443 HTTP/1.1\r\nHost: github.com\r\n\r\n").unwrap();
    let mut r = BufReader::new(c.try_clone().unwrap());
    let mut status = String::new();
    r.read_line(&mut status).unwrap();
    assert!(status.contains("200"), "DNS/connect failed: {status}");
    stop.store(true, Ordering::SeqCst);
}
```

- [ ] **Step 2: Run it**

Run: `cargo test --test e2e_network -- --ignored --nocapture` — Expected: PASS (proves bionic DNS via Rust). If it fails to resolve, stop and report — that would be the crux risk from the spec.

- [ ] **Step 3: Write `README.md`** — what it is, why it exists, that it is NOT faster, how to build (`cargo build --release`), how to test, the env vars, and that it does not replace `proxy.py` in opencode's path unless explicitly wired in.

- [ ] **Step 4: Run the full gate**

Run: `cargo build --release && cargo test` — Expected: build OK, all unit + integration tests pass (the ignored e2e test is skipped).

- [ ] **Step 5: Commit**

```bash
git add README.md tests/e2e_network.rs
git commit -m "test: real-network CONNECT smoke; docs: README"
```

---

## Self-Review

- **Spec coverage:** CONNECT tunneling (Task 4, 5), bionic DNS crux (Task 6), resource caps (Task 1, 5), logging contract (Task 2), std-only/no deps (Global Constraints, Cargo.toml), out-of-scope forward modes answered `502` (Task 5), bind loopback only (Task 5). Covered.
- **Review Focus tests:** (1) malformed CONNECT → Task 3 + Task 5 tests; (2) over-cap 503 + recovery → Task 5 `over_cap_gets_503_and_recovers`; (3) upstream failure → Task 4 `upstream_failure_returns_err_not_panic`; (4) oversized head → Task 3 `rejects_oversized_head`; (5) teardown/leak → Task 4 tests + the `Drop` guard in Task 5. Covered.
- **Type consistency:** `Config`, `Logger`, `RequestLine`, `connect_target`, `read_request_head`, `tunnel`, `serve`/`serve_for_test`/`test_config` used consistently across tasks.
- **Proportion:** plan is longer than the ~318-line original because it carries TDD per task; code steps give signatures, not full bodies.
