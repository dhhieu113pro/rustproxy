// src/http.rs
use std::io::{BufRead, Error, ErrorKind, Result};

pub struct RequestLine {
    pub method: String,
    pub target: String,
}

// Cap a request head (request line + headers) so a flood of header bytes
// cannot grow memory without bound. proxy.py read line-by-line into the
// same limit.
const MAX_HEAD_BYTES: usize = 16 * 1024;

pub fn parse_request_line(line: &str) -> Option<RequestLine> {
    let mut tok = line.split_whitespace();
    let method = tok.next()?.to_string();
    let target = tok.next()?.to_string();
    Some(RequestLine { method, target })
}

pub fn is_absolute_url(target: &str) -> bool {
    target.starts_with("http://") || target.starts_with("https://")
}

// Split on the last ':' (hostnames/ports have no other ':'; IPv6 hosts are
// out of scope for CONNECT, matching proxy.py's simple split).
pub fn connect_target(target: &str) -> Option<(String, u16)> {
    let (host, port) = target.rsplit_once(':')?;
    if host.is_empty() {
        return None;
    }
    let port: u16 = port.parse().ok()?;
    if port == 0 {
        return None;
    }
    Some((host.to_string(), port))
}

pub fn read_request_head(reader: &mut impl BufRead) -> Result<(Option<RequestLine>, Vec<String>)> {
    let mut total = 0usize;
    let mut first = String::new();
    let mut headers = Vec::new();

    let mut line = String::new();
    loop {
        line.clear();
        let n = reader.read_line(&mut line)?;
        if n == 0 {
            // EOF. Accept as end-of-head only if we read at least the request line.
            if first.is_empty() {
                return Ok((None, headers));
            }
            break;
        }
        total += n;
        if total > MAX_HEAD_BYTES {
            return Err(Error::new(ErrorKind::InvalidData, "request head too large"));
        }
        let trimmed = line.trim_end_matches(['\r', '\n']);
        if trimmed.is_empty() {
            break; // blank line terminates the head
        }
        if first.is_empty() {
            first = trimmed.to_string();
        } else {
            headers.push(trimmed.to_string());
        }
    }

    let reqline = parse_request_line(&first);
    Ok((reqline, headers))
}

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
