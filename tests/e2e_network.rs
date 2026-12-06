// tests/e2e_network.rs
use std::io::{BufRead, BufReader, Write};
use std::net::TcpStream;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

#[test]
#[ignore] // requires real DNS + network; run with `cargo test -- --ignored`
fn real_connect_tunnel_reaches_https_origin() {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let stop = Arc::new(AtomicBool::new(false));
    let s2 = stop.clone();
    std::thread::spawn(move || {
        let _ = rustproxy::serve(listener, rustproxy::test_config(), s2);
    });
    std::thread::sleep(Duration::from_millis(150));

    let mut c = TcpStream::connect(("127.0.0.1", port)).unwrap();
    c.set_read_timeout(Some(Duration::from_secs(15))).unwrap();
    write!(c, "CONNECT github.com:443 HTTP/1.1\r\nHost: github.com\r\n\r\n").unwrap();
    let mut r = BufReader::new(c.try_clone().unwrap());
    let mut status = String::new();
    r.read_line(&mut status).unwrap();
    assert!(status.contains("200"), "DNS/connect failed: {status}");
    stop.store(true, Ordering::SeqCst);
}
