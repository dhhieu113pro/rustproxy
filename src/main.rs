fn main() {
    let cfg = rustproxy::config::Config::from_env();
    if rustproxy::run(cfg).is_err() {
        std::process::exit(1);
    }
}
