// src/connect.rs
use crate::config::Config;
use crate::log::Logger;
use std::io::{self, Read, Write};
use std::net::{Shutdown, SocketAddr, TcpStream, ToSocketAddrs};
use std::thread;

/// Open the upstream connection. `(host, port).to_socket_addrs()` is the
/// libc `getaddrinfo` call that lets the proxy resolve DNS on Android (bionic
/// resolver), the crux this port must preserve.
pub fn tunnel(client: TcpStream, host: &str, port: u16, cfg: &Config, log: &Logger) -> io::Result<()> {
    let addrs: Vec<SocketAddr> = (host, port).to_socket_addrs()?.collect();
    let addr = addrs
        .first()
        .ok_or_else(|| io::Error::new(io::ErrorKind::AddrNotAvailable, "no address"))?;
    let upstream = TcpStream::connect_timeout(addr, cfg.connect_timeout)?;

    let label = format!("{host}:{port}");
    let mut client_out = match client.try_clone() {
        Ok(c) => c,
        Err(e) => {
            log.log(&["connect 502", &label, &e.to_string()]);
            return Err(e);
        }
    };
    if let Err(e) = client_out.write_all(b"HTTP/1.1 200 Connection Established\r\n\r\n") {
        log.log(&["connect 502", &label, &e.to_string()]);
        return Err(e);
    }
    log.log(&["tunnel start", &label]);

    // Set a read timeout on both directions so a silently idle tunnel is torn
    // down rather than holding its socket + thread forever.
    let _ = upstream.set_read_timeout(Some(cfg.idle_timeout));
    let _ = client.set_read_timeout(Some(cfg.idle_timeout));
    let _ = client_out.set_read_timeout(Some(cfg.idle_timeout));

    let upstream_out = upstream.try_clone()?;

    // upstream -> client in a thread; client -> upstream in this thread.
    let peer = upstream.try_clone()?;
    let thread_client = client_out;
    let label_up = label.clone();
    let log_up = log.clone();
    let handle = thread::spawn(move || {
        pump(peer, thread_client, &label_up, "upstream->client", &log_up);
    });

    pump(client, upstream_out, &label, "client->upstream", log);
    let _ = handle.join();
    Ok(())
}

/// Copy bytes one direction; on completion or error, close both sockets so
/// the peer copy unblocks, and log which side ended the tunnel.
pub fn pump(mut a: TcpStream, mut b: TcpStream, label: &str, side: &'static str, log: &Logger) {
    let res = io::copy(&mut a, &mut b);
    let _ = a.shutdown(Shutdown::Both);
    let _ = b.shutdown(Shutdown::Both);
    match res {
        Ok(_) => log.log(&["tunnel eof", label, side]),
        Err(e) => {
            let kind = e.kind();
            if kind == io::ErrorKind::WouldBlock || kind == io::ErrorKind::TimedOut {
                log.log(&["tunnel idle-timeout", label, side]);
            } else {
                log.log(&["tunnel recv-error", label, side, &e.to_string()]);
            }
        }
    }
}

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
        // tunnel() replies "200 Connection Established" first; drain it.
        let mut banner = [0u8; 40];
        let n = c.read(&mut banner).unwrap();
        assert!(String::from_utf8_lossy(&banner[..n]).contains("200"), "got banner");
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
