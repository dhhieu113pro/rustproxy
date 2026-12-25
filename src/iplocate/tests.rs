use super::*;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;

#[test]
fn accepts_only_unique_public_endpoints_in_requested_protocol() {
    let list = "http://8.8.8.8:8080\r\nhttp://8.8.8.8:8080\nhttps://1.1.1.1:443\n\
            socks4://9.9.9.9:1080\nsocks5://8.8.4.4:1080\nftp://8.8.4.4:20\n\
            http://localhost:80\nhttp://127.0.0.1:80\nhttp://169.254.169.254:80\n\
            socks4://100.64.0.1:80\nsocks5://192.168.1.1:80\nhttp://10.0.0.1:80\n\
            https://0.0.0.0:443\nhttp://8.8.8.8:0\nhttp://8.8.8.8:65536\n";
    assert_eq!(parse(list, "auto").len(), 4);
    assert_eq!(
        parse(list, "socks5")[0].to_string(),
        "socks5://8.8.4.4:1080"
    );
    assert_eq!(parse(list, "https").len(), 1);
}

#[test]
fn refresh_keeps_live_proxy_and_clears_failed_one_before_fetching() {
    assert_eq!(INTERVAL.as_secs(), 300);
    let route = Route::default();
    let list = parse("http://1.1.1.1:8080\nsocks5://8.8.8.8:1080", "auto");
    let (a, b) = (list[0], list[1]);
    assert_eq!(route.refresh(|_| true, || Ok(list.clone())).unwrap(), a);
    assert_eq!(
        route
            .refresh(|_| true, || panic!("unneeded fetch"))
            .unwrap(),
        a
    );
    let next = route.refresh(
        |p| p == b,
        || {
            assert!(route.0.read().unwrap().is_none());
            Ok(list)
        },
    );
    assert_eq!(next.unwrap(), b);
    assert!(route
        .refresh(|_| false, || Err(io::Error::other("offline")))
        .is_err());
    assert!(route.0.read().unwrap().is_none());
}

fn local_proxy(
    scheme: &'static str,
    handle: impl FnOnce(TcpStream) + Send + 'static,
) -> (Proxy, std::thread::JoinHandle<()>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap().to_string().parse().unwrap();
    let thread = std::thread::spawn(move || {
        let (socket, _) = listener.accept().unwrap();
        socket
            .set_read_timeout(Some(Duration::from_secs(3)))
            .unwrap();
        handle(socket)
    });
    (Proxy { scheme, addr }, thread)
}

fn client(proxy: Option<Proxy>) -> BufReader<TcpStream> {
    let route = Route::default();
    *route.0.write().unwrap() = proxy;
    let mut cfg = crate::test_config();
    cfg.route = Some(route);
    cfg.connect_timeout = Duration::from_secs(2);
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let mut c = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
    c.set_read_timeout(Some(Duration::from_secs(4))).unwrap();
    std::thread::spawn(move || {
        let (socket, _) = listener.accept().unwrap();
        crate::handle_client(socket, &cfg, &crate::log::Logger::new())
    });
    c.write_all(b"CONNECT 1.2.3.4:443 HTTP/1.1\r\nProxy-Authorization: secret\r\n\r\n")
        .unwrap();
    BufReader::new(c)
}

fn read_exact(socket: &mut impl Read, expected: &[u8]) {
    let mut data = vec![0; expected.len()];
    socket.read_exact(&mut data).unwrap();
    assert_eq!(data, expected);
}

#[test]
fn forwards_only_connect_target_then_relays_bytes_in_both_directions() {
    for scheme in ["http", "socks4", "socks5"] {
        let (proxy, handle) = local_proxy(scheme, move |mut s| {
            match scheme {
                "http" => {
                    read_exact(
                        &mut s,
                        b"CONNECT 1.2.3.4:443 HTTP/1.1\r\nHost: 1.2.3.4:443\r\n\r\n",
                    );
                    s.write_all(b"HTTP/1.1 200 OK\r\n\r\nready").unwrap();
                }
                "socks4" => {
                    read_exact(&mut s, &[4, 1, 1, 187, 1, 2, 3, 4, 0]);
                    s.write_all(&[0, 90, 0, 0, 0, 0, 0, 0]).unwrap();
                }
                _ => {
                    read_exact(&mut s, &[5, 1, 0]);
                    s.write_all(&[5, 0]).unwrap();
                    read_exact(&mut s, &[5, 1, 0, 1, 1, 2, 3, 4, 1, 187]);
                    s.write_all(&[5, 0, 0, 1, 0, 0, 0, 0, 0, 0]).unwrap();
                }
            }
            read_exact(&mut s, b"ping");
            s.write_all(b"pong").unwrap();
        });
        let mut c = client(Some(proxy));
        read_exact(&mut c, b"HTTP/1.1 200 Connection Established\r\n\r\n");
        if scheme == "http" {
            read_exact(&mut c, b"ready");
        }
        c.get_mut().write_all(b"ping").unwrap();
        read_exact(&mut c, b"pong");
        handle.join().unwrap();
    }
}

#[test]
fn offline_or_refused_tunnel_fails_closed() {
    let (proxy, handle) = local_proxy("http", |mut s| {
        read_exact(
            &mut s,
            b"CONNECT 1.2.3.4:443 HTTP/1.1\r\nHost: 1.2.3.4:443\r\n\r\n",
        );
        s.write_all(b"HTTP/1.1 407 Authentication Required\r\n\r\n")
            .unwrap();
    });
    for upstream in [None, Some(proxy)] {
        let mut line = String::new();
        client(upstream).read_line(&mut line).unwrap();
        assert!(line.contains("502"), "{line}");
    }
    handle.join().unwrap();
}

#[test]
fn fake_connect_success_and_plaintext_https_proxy_fail_live_checks() {
    for scheme in ["http", "https"] {
        let (proxy, handle) = local_proxy(scheme, move |mut s| {
            if scheme == "http" {
                read_exact(
                    &mut s,
                    b"CONNECT api.iplocate.io:443 HTTP/1.1\r\nHost: api.iplocate.io:443\r\n\r\n",
                );
                s.write_all(b"HTTP/1.1 200 OK\r\n\r\n").unwrap();
            }
            read_exact(&mut s, &[22, 3]);
            s.write_all(b"HTTP/1.1 200 OK\r\n\r\n").unwrap();
        });
        assert!(!healthy(&runtime().unwrap(), proxy));
        handle.join().unwrap();
    }
}

#[test]
#[ignore] // Requires DNS and a trusted HTTPS connection to IPLocate.
fn live_probe_through_local_direct_proxy() {
    let (proxy, handle) = local_proxy("http", |s| {
        crate::handle_client(s, &crate::test_config(), &crate::log::Logger::new());
    });
    runtime().unwrap().block_on(async {
        tokio::time::timeout(PROBE_TIMEOUT, upstream::probe(proxy))
            .await
            .unwrap()
            .unwrap()
    });
    handle.join().unwrap();
}

#[test]
fn each_protocol_gets_a_bounded_sample_on_retries() {
    let list = (1..=20)
        .map(|n| format!("http://1.1.1.{n}:80\nsocks5://8.8.8.{n}:1080\n"))
        .collect::<String>();
    let all = parse(&list, "auto");
    let first = sample(&all, "auto", 0);
    let second = sample(&all, "auto", 1);
    assert_eq!(first.len(), 12);
    assert_eq!(second.len(), 12);
    assert!(first.iter().all(|p| !second.contains(p)));
    assert_eq!(sample(&parse(&list, "http"), "http", 1).len(), 16);
}
