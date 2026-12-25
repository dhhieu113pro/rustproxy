// The probe and the relay must perform exactly the same proxy handshake.
use super::Proxy;
use std::io;
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, BufReader};
use tokio::net::TcpStream;
use tokio::time::timeout;
use tokio_native_tls::{native_tls, TlsConnector};
use tokio_socks::tcp::{Socks4Stream, Socks5Stream};

trait Duplex: AsyncRead + AsyncWrite + Unpin {}
impl<T: AsyncRead + AsyncWrite + Unpin> Duplex for T {}
type Stream = Box<dyn Duplex>;

fn tls() -> io::Result<TlsConnector> {
    Ok(native_tls::TlsConnector::new()
        .map_err(io::Error::other)?
        .into())
}

// Keep any bytes following the HTTP head in the same reader for the tunnel.
async fn response(stream: Stream) -> io::Result<BufReader<Stream>> {
    let mut reader = BufReader::new(stream);
    let mut head = Vec::new();
    let mut limited = (&mut reader).take(16384);
    while limited.read_until(b'\n', &mut head).await? > 0 {
        if head.ends_with(b"\r\n\r\n") {
            let mut headers = [httparse::EMPTY_HEADER; 64];
            let mut reply = httparse::Response::new(&mut headers);
            if reply.parse(&head).map_err(io::Error::other)?.is_complete()
                && reply.code == Some(200)
            {
                return Ok(reader);
            }
            break;
        }
    }
    Err(io::Error::other("missing or unsuccessful HTTP response"))
}

async fn open(proxy: Proxy, host: &str, port: u16) -> io::Result<Stream> {
    let socket = TcpStream::connect(proxy.addr).await?;
    match proxy.scheme {
        "socks4" => {
            // Plain SOCKS4 needs an IPv4 address, unlike SOCKS4a.
            let addr = tokio::net::lookup_host((host, port))
                .await?
                .find(|a| a.is_ipv4())
                .ok_or_else(|| io::Error::other("no IPv4 address"))?;
            Ok(Box::new(
                Socks4Stream::connect_with_socket(socket, addr)
                    .await
                    .map_err(io::Error::other)?,
            ))
        }
        "socks5" => Ok(Box::new(
            Socks5Stream::connect_with_socket(socket, (host, port))
                .await
                .map_err(io::Error::other)?,
        )),
        "http" | "https" => {
            let mut stream: Stream = if proxy.scheme == "https" {
                Box::new(
                    tls()?
                        .connect(&proxy.addr.ip().to_string(), socket)
                        .await
                        .map_err(io::Error::other)?,
                )
            } else {
                Box::new(socket)
            };
            let request = format!("CONNECT {host}:{port} HTTP/1.1\r\nHost: {host}:{port}\r\n\r\n");
            stream.write_all(request.as_bytes()).await?;
            Ok(Box::new(response(stream).await?))
        }
        _ => Err(io::Error::other("unsupported protocol")),
    }
}

pub(super) async fn probe(proxy: Proxy) -> io::Result<()> {
    let stream = open(proxy, "api.iplocate.io", 443).await?;
    let mut secure = tls()?
        .connect("api.iplocate.io", stream)
        .await
        .map_err(io::Error::other)?;
    secure
        .write_all(b"HEAD /ip HTTP/1.1\r\nHost: api.iplocate.io\r\nAccept: */*\r\nConnection: close\r\n\r\n")
        .await?;
    response(Box::new(secure)).await?;
    Ok(())
}

pub(super) async fn relay(
    client: std::net::TcpStream,
    proxy: Option<Proxy>,
    host: &str,
    port: u16,
    cfg: &crate::Config,
) -> io::Result<()> {
    client.set_nonblocking(true)?;
    let mut client = TcpStream::from_std(client)?;
    let connect = async {
        let proxy = proxy.ok_or_else(|| io::Error::other("no healthy proxy"))?;
        if host.len() > 253
            || !host
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || b".-".contains(&c))
        {
            return Err(io::Error::other("invalid destination"));
        }
        open(proxy, host, port).await
    };
    let remote = match timeout(cfg.connect_timeout, connect)
        .await
        .map_err(io::Error::from)
        .and_then(|r| r)
    {
        Ok(stream) => stream,
        Err(e) => {
            client.write_all(crate::BAD_GATEWAY).await?;
            return Err(e);
        }
    };
    client
        .write_all(b"HTTP/1.1 200 Connection Established\r\n\r\n")
        .await?;
    let mut remote = timed(remote, cfg.idle_timeout);
    let mut client = timed(client, cfg.idle_timeout);
    tokio::io::copy_bidirectional(&mut client, &mut remote).await?;
    Ok(())
}

fn timed<T: Duplex>(
    stream: T,
    idle: Duration,
) -> std::pin::Pin<Box<tokio_io_timeout::TimeoutStream<T>>> {
    let mut stream = tokio_io_timeout::TimeoutStream::new(stream);
    stream.set_read_timeout(Some(idle));
    stream.set_write_timeout(Some(idle));
    Box::pin(stream)
}
