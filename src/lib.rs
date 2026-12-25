pub mod config;
pub mod connect;
pub mod http;
#[cfg(feature = "iplocate")]
pub mod iplocate;
pub mod log;

pub use config::Config;

use std::io::{self, BufReader, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::Arc;

pub fn test_config() -> config::Config {
    config::Config::from_pairs(&[])
}

pub fn run(cfg: config::Config) -> io::Result<()> {
    let listener = TcpListener::bind(("127.0.0.1", cfg.port))?;
    let stop = Arc::new(AtomicBool::new(false));
    serve(listener, cfg, stop)
}

pub fn serve(listener: TcpListener, cfg: config::Config, stop: Arc<AtomicBool>) -> io::Result<()> {
    let log = log::Logger::new();
    // Live count of accepted-but-unfinished connections. A Drop guard in the
    // handler decrements it so a panic cannot leak the slot.
    let active = Arc::new(AtomicUsize::new(0));

    for stream in listener.incoming() {
        if stop.load(Ordering::SeqCst) {
            break;
        }
        let stream = match stream {
            Ok(s) => s,
            Err(e) => {
                log.log(&["accept error", &e.to_string()]);
                continue;
            }
        };
        // Test-and-increment: reserve a slot before spawning.
        if active.fetch_add(1, Ordering::SeqCst) >= cfg.max_connections {
            active.fetch_sub(1, Ordering::SeqCst);
            // Drain the client's request so closing the socket is a clean FIN,
            // not an RST (a server that drops a socket with unread data resets).
            // Bound the drain so a silent client can't block the accept loop.
            let _ = stream.set_read_timeout(Some(std::time::Duration::from_millis(200)));
            if let Ok(dup) = stream.try_clone() {
                let mut r = BufReader::new(dup);
                let _ = http::read_request_head(&mut r);
            }
            let _ = write_plain(&stream, BUSY);
            log.log(&["503 over-capacity"]);
            continue;
        }
        let cfg2 = cfg.clone();
        let log2 = log.clone();
        let active2 = active.clone();
        std::thread::spawn(move || {
            let _g = SlotGuard(&active2);
            handle_client(stream, &cfg2, &log2);
        });
    }
    Ok(())
}

struct SlotGuard<'a>(&'a AtomicUsize);
impl Drop for SlotGuard<'_> {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}

fn handle_client(stream: TcpStream, cfg: &config::Config, log: &log::Logger) {
    // Clone the fd so we keep `stream` for writes while a reader owns a copy.
    let mut reader = match stream.try_clone() {
        Ok(r) => BufReader::new(r),
        Err(_) => return,
    };
    let head = match http::read_request_head(&mut reader) {
        Ok(h) => h,
        Err(e) => {
            let _ = write_plain(&stream, BAD_REQ);
            log.log(&["400 bad head", &e.to_string()]);
            return;
        }
    };
    let (reqline, _headers) = head;
    let req = match reqline {
        Some(r) => r,
        None => {
            let _ = write_plain(&stream, BAD_REQ);
            return;
        }
    };
    if req.method == "CONNECT" {
        match http::connect_target(&req.target) {
            Some((host, port)) => {
                #[cfg(feature = "iplocate")]
                if let Some(route) = &cfg.route {
                    if let Err(e) = route.relay(stream, &host, port, cfg) {
                        log.log(&["upstream error", &e.to_string()]);
                    }
                    return;
                }
                let _ = connect::tunnel(stream, &host, port, cfg, log);
            }
            None => {
                let _ = write_plain(&stream, BAD_REQ);
                log.log(&["400 bad CONNECT target", &req.target]);
            }
        }
    } else if http::is_absolute_url(&req.target) {
        let _ = write_plain(&stream, BAD_GATEWAY);
        log.log(&["502 unsupported forward mode", &req.method, &req.target]);
    } else {
        let _ = write_plain(&stream, BAD_REQ);
    }
}

const BAD_REQ: &[u8] = b"HTTP/1.1 400 Bad Request\r\nConnection: close\r\nContent-Length: 0\r\n\r\n";
const BAD_GATEWAY: &[u8] = b"HTTP/1.1 502 Bad Gateway\r\nConnection: close\r\nContent-Length: 0\r\n\r\n";
const BUSY: &[u8] = b"HTTP/1.1 503 Service Unavailable\r\nConnection: close\r\nContent-Length: 0\r\n\r\n";

fn write_plain(s: &TcpStream, body: &[u8]) -> io::Result<()> {
    let mut w = s.try_clone()?;
    w.write_all(body)
}
