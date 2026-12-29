//! The `gproxy` executable.
#![forbid(unsafe_code)]

use clap::{CommandFactory, Parser};
use cli::{
    Result,
    args::{self, Cli, Command, Options},
    config::Config,
    host, migrate, service, transfer,
};
use std::{io, process::ExitCode};
use tracing_subscriber::EnvFilter;

fn logging(options: &mut Options) -> Result<()> {
    let filter = args::text(options.log_filter.take())
        .or_else(|| args::text(std::env::var("RUST_LOG").ok()))
        .unwrap_or_else(|| "info".into());
    let filter = EnvFilter::try_new(filter).map_err(|_| "log-filter is not a valid filter")?;
    let log = tracing_subscriber::fmt()
        .with_env_filter(filter)
        .with_writer(std::io::stderr);
    match args::text(options.log_format.take()).as_deref() {
        None | Some("text") => log.init(),
        Some("json") => log.json().init(),
        Some(_) => return Err("log-format must be text or json".into()),
    }
    Ok(())
}

fn run() -> Result<()> {
    args::load_env_file()?;
    let Cli {
        command,
        mut options,
    } = Cli::parse();
    let command = command.unwrap_or(Command::Serve);
    match command {
        Command::Channels => {
            let catalog = gproxy::channel::builtin::channel_info().collect::<Vec<_>>();
            println!("{}", serde_json::to_string_pretty(&catalog)?);
            return Ok(());
        }
        #[cfg(any(target_os = "linux", target_os = "macos", windows))]
        Command::Update(update) => {
            let url = args::text(options.update_manifest_url);
            return cli::update::run(update, args::text(options.update_channel), url);
        }
        #[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
        Command::Update(_) => return Err("this platform has no updates".into()),
        Command::Migrate(args) => {
            // They still name the v4 database.
            (options.dsn, options.persistence) = (None, None);
            return migrate::main(args, Config::load(options)?);
        }
        Command::Export(args) => return transfer::export(args, Config::load(options)?),
        Command::Import(args) => return transfer::import(args, Config::load(options)?),
        Command::Completions { shell } => {
            clap_complete::generate(shell, &mut Cli::command(), "gproxy", &mut io::stdout());
            return Ok(());
        }
        Command::Man { out_dir } => {
            match out_dir {
                Some(dir) => clap_mangen::generate_to(Cli::command(), dir)?,
                None => clap_mangen::Man::new(Cli::command()).render(&mut io::stdout())?,
            }
            return Ok(());
        }
        Command::Service(action) => return service::main(action, options),
        Command::Serve | Command::Init | Command::Check => {}
    }
    logging(&mut options)?;
    let config = Config::load(options)?;
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()?;
    runtime.block_on(async {
        match command {
            Command::Init => host::init(config).await,
            Command::Check => host::check(config).await,
            _ => host::serve(config).await,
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
