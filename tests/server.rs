// tests/server.rs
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

fn start_proxy(cfg: rustproxy::Config) -> (u16, Arc<AtomicBool>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let stop = Arc::new(AtomicBool::new(false));
    let s2 = stop.clone();
    std::thread::spawn(move || {
        let _ = rustproxy::serve(listener, cfg, s2);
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
    loop {
        let mut l = String::new();
        r.read_line(&mut l).unwrap();
        if l == "\r\n" {
            break;
        }
    }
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
