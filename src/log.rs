// src/log.rs
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

#[derive(Clone)]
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
