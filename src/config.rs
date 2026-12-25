// src/config.rs
use std::time::Duration;

#[derive(Debug, Clone)]
pub struct Config {
    #[cfg(feature = "iplocate")]
    pub route: Option<crate::iplocate::Route>,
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
        Config {
            #[cfg(feature = "iplocate")]
            route: None,
            port, max_connections, connect_timeout, idle_timeout,
        }
    }

    pub fn from_env() -> Config {
        let pairs: Vec<(String, String)> = std::env::vars().collect();
        Config::from_pairs(&pairs)
    }
}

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
