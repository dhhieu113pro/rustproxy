#[cfg(test)]
mod tests;
mod upstream;

use std::collections::HashSet;
use std::fmt;
use std::io;
use std::net::{SocketAddrV4, TcpStream};
use std::process::Command;
use std::sync::{Arc, RwLock};
use std::time::{Duration, Instant};
use tokio::runtime::{Builder, Runtime};

const FEED: &str =
    "https://raw.githubusercontent.com/iplocate/free-proxy-list/main/all-proxies.txt";
const SCHEMES: [&str; 4] = ["http", "socks5", "https", "socks4"];
const INTERVAL: Duration = Duration::from_secs(5 * 60);
const PROBE_TIMEOUT: Duration = Duration::from_secs(5);

#[derive(Debug, Copy, Clone, Eq, Hash, PartialEq)]
struct Proxy {
    scheme: &'static str,
    addr: SocketAddrV4,
}

impl fmt::Display for Proxy {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}://{}", self.scheme, self.addr)
    }
}

fn parse(list: &str, mode: &str) -> Vec<Proxy> {
    let mut seen = HashSet::new();
    list.lines()
        .filter_map(|line| {
            let (name, addr) = line.trim().split_once("://")?;
            let scheme = *SCHEMES
                .iter()
                .find(|&&s| s == name && (mode == "auto" || mode == s))?;
            let addr: SocketAddrV4 = addr.parse().ok()?;
            let ip = addr.ip();
            if addr.port() == 0
                || ip.is_private()
                || ip.is_loopback()
                || ip.is_link_local()
                || ip.is_documentation()
                || matches!(
                    ip.octets(),
                    [0 | 224..=255, ..]
                        | [100, 64..=127, ..]
                        | [192, 0, 0, _]
                        | [192, 88, 99, _]
                        | [198, 18..=19, ..]
                )
            {
                return None;
            }
            let proxy = Proxy { scheme, addr };
            seen.insert(proxy).then_some(proxy)
        })
        .collect()
}

fn candidates(mode: &str, round: usize) -> io::Result<Vec<Proxy>> {
    // Bypass local proxy variables so the feed cannot depend on this listener.
    let output = Command::new("curl")
        .args([
            "-q",
            "-fsS",
            "--noproxy",
            "*",
            "--max-time",
            "15",
            "--max-filesize",
            "1048576",
            FEED,
        ])
        .output()?;
    if !output.status.success() {
        return Err(io::Error::other(
            String::from_utf8_lossy(&output.stderr).trim().to_owned(),
        ));
    }
    let list = parse(&String::from_utf8_lossy(&output.stdout), mode);
    if list.is_empty() {
        return Err(io::Error::other("no valid entries in IPLocate list"));
    }
    Ok(sample(&list, mode, round))
}

fn sample(list: &[Proxy], mode: &str, round: usize) -> Vec<Proxy> {
    // Give each scheme its own window so rare protocols advance on retries too.
    let limit = if mode == "auto" { 6 } else { 16 };
    let mut batch = Vec::new();
    for scheme in SCHEMES {
        let group: Vec<_> = list
            .iter()
            .copied()
            .filter(|p| p.scheme == scheme)
            .collect();
        if !group.is_empty() {
            let start = round.wrapping_mul(limit) % group.len();
            batch.extend(
                group
                    .iter()
                    .cycle()
                    .skip(start)
                    .take(limit.min(group.len())),
            );
        }
    }
    batch
}

fn runtime() -> io::Result<Runtime> {
    Builder::new_current_thread().enable_all().build()
}

fn healthy(rt: &Runtime, proxy: Proxy) -> bool {
    rt.block_on(async {
        matches!(
            tokio::time::timeout(PROBE_TIMEOUT, upstream::probe(proxy)).await,
            Ok(Ok(()))
        )
    })
}

fn every_five_minutes(mut task: impl FnMut()) -> ! {
    loop {
        let started = Instant::now();
        task();
        std::thread::sleep(INTERVAL.saturating_sub(started.elapsed()));
    }
}

pub fn check(mode: &str, watch: bool) -> io::Result<()> {
    let rt = runtime()?;
    if !watch {
        return list_working(&rt, mode, 0);
    }
    let mut window = 0;
    every_five_minutes(|| {
        eprintln!("Checking IPLocate ({mode})");
        if let Err(e) = list_working(&rt, mode, window) {
            eprintln!("IPLocate: {e}");
            window += 1;
        }
    })
}

fn list_working(rt: &Runtime, mode: &str, round: usize) -> io::Result<()> {
    let batch = candidates(mode, round)?;
    let mut count = 0;
    for &proxy in &batch {
        let start = Instant::now();
        if healthy(rt, proxy) {
            println!("{proxy}\t{} ms", start.elapsed().as_millis());
            count += 1;
        }
    }
    eprintln!(
        "{count}/{} verified via https://api.iplocate.io/ip",
        batch.len()
    );
    if count == 0 {
        return Err(io::Error::other("no working proxy in sample"));
    }
    Ok(())
}

#[derive(Clone, Debug, Default)]
pub struct Route(Arc<RwLock<Option<Proxy>>>);

impl Route {
    pub fn start(mode: String) -> io::Result<Self> {
        let rt = runtime()?;
        let route = Self::default();
        let monitor = route.clone();
        std::thread::Builder::new()
            .name("iplocate".into())
            .spawn(move || {
                let mut round = 0;
                every_five_minutes(|| {
                    let result = monitor.refresh(
                        |p| healthy(&rt, p),
                        || {
                            let batch = candidates(&mode, round);
                            round += 1;
                            batch
                        },
                    );
                    match result {
                        Ok(p) => eprintln!("IPLocate verified {p}"),
                        Err(e) => eprintln!("IPLocate offline: {e}"),
                    }
                })
            })?;
        Ok(route)
    }

    fn refresh(
        &self,
        mut probe: impl FnMut(Proxy) -> bool,
        fetch: impl FnOnce() -> io::Result<Vec<Proxy>>,
    ) -> io::Result<Proxy> {
        let current = *self.0.read().unwrap();
        if let Some(p) = current.filter(|&p| probe(p)) {
            return Ok(p);
        }
        *self.0.write().unwrap() = None;
        let selected = fetch()?
            .into_iter()
            .find(|&p| Some(p) != current && probe(p))
            .ok_or_else(|| io::Error::other("no working proxy in sample"))?;
        *self.0.write().unwrap() = Some(selected);
        Ok(selected)
    }

    pub(crate) fn relay(
        &self,
        client: TcpStream,
        host: &str,
        port: u16,
        cfg: &crate::Config,
    ) -> io::Result<()> {
        let selected = *self.0.read().unwrap();
        runtime()?.block_on(upstream::relay(client, selected, host, port, cfg))
    }
}

pub fn valid_mode(mode: &str) -> bool {
    mode == "auto" || SCHEMES.contains(&mode)
}
