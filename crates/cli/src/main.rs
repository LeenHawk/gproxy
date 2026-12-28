//! The `gproxy` executable.
#![forbid(unsafe_code)]

use cli::{Result, config, host, migrate, transfer};
use std::{env, path::PathBuf, process::ExitCode};

const HELP: &str = "\
Usage: gproxy [COMMAND] [-c FILE]

Commands:
  serve   Initialize if needed, then serve (default)
  init    Create the data directory, keys and initial configuration
  migrate   Import a v4 database or export into a new place, see gproxy migrate --help
  export    Write the configuration to a file, see gproxy export --help
  import    Apply an exported configuration, see gproxy import --help
  channels  Print the built-in channel catalog as JSON
  check   Validate the configuration without writing anything
  update [--check] [--channel release|beta|dev|alpha]   Check or replace this executable

Options:
  -c, --config FILE   TOML or JSON file (default: GPROXY_CONFIG, then ./gproxy.toml)
  -h, --help          Print help
  -V, --version       Print version

Environment: GPROXY_LISTEN, GPROXY_DATA_DIR, GPROXY_PUBLIC_URL, GPROXY_DATABASE_URL,
GPROXY_REDIS_URL, GPROXY_S3_*, GPROXY_MASTER_KEY, GPROXY_ADMIN_TOKEN, GPROXY_LOG
";

#[derive(Clone, Copy)]
enum Command {
    Serve,
    Init,
    Check,
}

fn run() -> Result<()> {
    let mut command = None;
    let mut path = None;
    let mut args = env::args_os().skip(1);
    while let Some(arg) = args.next() {
        let next = match arg.to_str() {
            Some("-h" | "--help") => {
                print!("{HELP}");
                return Ok(());
            }
            Some("-V" | "--version") => {
                println!("gproxy {}", env!("CARGO_PKG_VERSION"));
                return Ok(());
            }
            Some("-c" | "--config") => {
                let file = args.next().ok_or("--config needs a file")?;
                path = Some(PathBuf::from(file));
                continue;
            }
            #[cfg(any(target_os = "linux", target_os = "macos", windows))]
            Some("update") if command.is_none() && path.is_none() => return cli::update::run(args),
            Some("migrate") if command.is_none() && path.is_none() => return migrate::main(args),
            Some("export") if command.is_none() && path.is_none() => return transfer::export(args),
            Some("import") if command.is_none() && path.is_none() => return transfer::import(args),
            Some("channels") => {
                let catalog = gproxy::channel::builtin::channel_info().collect::<Vec<_>>();
                println!("{}", serde_json::to_string_pretty(&catalog)?);
                return Ok(());
            }
            Some("serve") => Command::Serve,
            Some("init") => Command::Init,
            Some("check") => Command::Check,
            _ => return Err("unknown argument, see --help".into()),
        };
        if command.replace(next).is_some() {
            return Err("only one command is allowed".into());
        }
    }
    let level = match env::var("GPROXY_LOG") {
        Ok(level) => level
            .parse()
            .map_err(|_| "GPROXY_LOG must be error, warn, info, debug or trace")?,
        Err(_) => tracing::Level::INFO,
    };
    tracing_subscriber::fmt()
        .with_max_level(level)
        .with_writer(std::io::stderr)
        .init();
    let config = config::Config::load(path)?;
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()?;
    runtime.block_on(async {
        match command.unwrap_or(Command::Serve) {
            Command::Serve => host::serve(config).await,
            Command::Init => host::init(config).await,
            Command::Check => host::check(config).await,
        }
    })
}

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("gproxy: {error}");
            ExitCode::FAILURE
        }
    }
}
