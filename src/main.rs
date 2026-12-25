use std::io;

fn run() -> io::Result<()> {
    let cfg = rustproxy::Config::from_env();
    let args: Vec<_> = std::env::args().skip(1).collect();
    if args.is_empty() {
        return rustproxy::run(cfg);
    }
    #[cfg(feature = "iplocate")]
    {
        use rustproxy::iplocate;
        let mode = args.get(1).map(String::as_str).unwrap_or("auto");
        if args.len() <= 2 && iplocate::valid_mode(mode) {
            match args[0].as_str() {
                "--check" | "--watch" => return iplocate::check(mode, args[0] == "--watch"),
                "--iplocate" => {
                    let mut cfg = cfg;
                    cfg.route = Some(iplocate::Route::start(mode.to_owned())?);
                    return rustproxy::run(cfg);
                }
                _ => {}
            }
        }
        let usage =
            "Usage: rustproxy [--check | --watch | --iplocate] [auto | http | https | socks4 | socks5]";
        if args == ["--help"] {
            println!("{usage}");
            return Ok(());
        }
        Err(io::Error::other(usage))
    }
    #[cfg(not(feature = "iplocate"))]
    Err(io::Error::other(
        "rebuild with the iplocate feature for proxy options",
    ))
}

fn main() {
    if let Err(e) = run() {
        eprintln!("rustproxy: {e}");
        std::process::exit(1);
    }
}
