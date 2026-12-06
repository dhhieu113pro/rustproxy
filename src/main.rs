mod config;
mod connect;
mod http;
mod log;

fn main() {
    let cfg = config::Config::from_env();
    if run(cfg).is_err() {
        std::process::exit(1);
    }
}

fn run(_cfg: config::Config) -> std::io::Result<()> {
    // Wired up in Task 5.
    Ok(())
}
