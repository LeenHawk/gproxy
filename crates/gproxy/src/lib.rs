//! The GPROXY v4 command line.
//!
//! This crate is the only place in the workspace that reads the environment,
//! opens a file, binds a socket or prints to a terminal. Everything below it
//! is a library that takes configuration as an argument:
//! [`gproxy_sdk::GproxyBuilder`] assembles the engine, [`gproxy_app::App`]
//! holds identity and admission, and [`gproxy_host_axum::router`] turns the two
//! into an HTTP surface. What is left over — and what lives here — is the
//! operator's half of the product.
//!
//! # One configuration, resolved once
//!
//! Four sources produce one [`gproxy_app::AppConfig`], and the later a source
//! comes in this list the weaker it is:
//!
//! 1. the command line;
//! 2. the real process environment;
//! 3. `.env`, loaded without overriding anything the environment already set;
//! 4. the TOML file named by `--config`;
//! 5. `AppConfig::default()`.
//!
//! The first three collapse into one step, because every `clap` field in
//! [`cli::Cli`] carries `env = "GPROXY_…"`: by the time parsing is done, a flag
//! has already beaten an environment variable, and `.env` has already lost to a
//! real one. [`config::settings`] then overlays what is left onto the file.
//! That is deliberate — the `--help` output and the environment table in the
//! README are generated from the same attributes, so they cannot drift apart.
//!
//! The layering happens **once**, in [`run`], and the result is passed down. No
//! module below this one reads `std::env`.
//!
//! # The commands
//!
//! | Command | What it does |
//! |---|---|
//! | `serve` (default) | rotate if asked, bootstrap if the instance is new, bind, serve; a first run in a terminal asks first ([`wizard`]) |
//! | `migrate` | create the schema, or apply the migrations this database has not seen |
//! | `bootstrap admin` | create the first administrator, idempotently |
//! | `export` | the instance's configuration as one JSON document |
//! | `import` | replay such a document, merging or replacing |
//! | `service` | install, remove or inspect the unit this machine's init system runs |
//! | `import --from-v3` | replay a **v3** deployment's export into a fresh v4 database |
//! | `update` | report whether a newer release exists; install it only when asked |

pub mod bootstrap;
pub mod cli;
pub mod config;
pub mod env;
pub mod error;
pub mod instance;
pub mod maintenance;
pub mod rotate;
pub mod runtime;
pub mod serve;
pub mod service;
pub mod setup;
pub mod telemetry;
pub mod transfer;
pub mod update;
pub mod v3;
pub mod wizard;

pub use cli::{Cli, Command};
pub use config::Settings;
pub use error::{Error, Result};

/// Channels a downstream binary adds to the ones this build compiled in, set
/// once by [`run_with`] and read by the one place that assembles an instance.
///
/// Process-wide rather than threaded through: every command that opens an
/// instance, and the v3 upgrade that opens one of its own, has to see the same
/// list, and none of them has any other reason to carry it.
pub(crate) static EXTRA_CHANNELS: std::sync::OnceLock<
    Vec<std::sync::Arc<dyn gproxy_sdk::BaseChannel>>,
> = std::sync::OnceLock::new();

/// [`run`], with channels implemented outside this repository.
///
/// This is the whole plugin surface: a binary crate that depends on `gproxy`
/// and on its own channel crate calls this from `main` instead of [`run`].
/// A channel whose id matches a compiled-in one replaces it.
pub async fn run_with(
    cli: Cli,
    channels: Vec<std::sync::Arc<dyn gproxy_sdk::BaseChannel>>,
) -> Result<()> {
    if EXTRA_CHANNELS.set(channels).is_err() {
        return Err(Error::other("run_with was called twice in one process"));
    }
    run(cli).await
}

/// The whole `gproxy` process, for `main` to return: `.env`, the arguments, the
/// runtime, then [`run_with`]. The order is explained in `main.rs`.
///
/// A downstream binary carrying its own channels is this one call:
/// `fn main() -> ExitCode { gproxy::main_with(vec![Arc::new(MyChannel)]) }`.
pub fn main_with(
    channels: Vec<std::sync::Arc<dyn gproxy_sdk::BaseChannel>>,
) -> std::process::ExitCode {
    // Before anything that could bind or open: a successor started by a
    // restart on Windows waits for its predecessor to exit.
    update::wait_for_predecessor();
    // Before the runtime, before `clap`: see the module note.
    let ambient = env::adopt_successor_names(None);
    if let Err(error) = env::load_default() {
        eprintln!("gproxy: {error}");
        return std::process::ExitCode::FAILURE;
    }
    env::adopt_successor_names(Some(&ambient));
    if let Err(error) = env::adopt_platform() {
        eprintln!("gproxy: {error}");
        return std::process::ExitCode::FAILURE;
    }
    let cli = <Cli as clap::Parser>::parse();

    let runtime = match tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
    {
        Ok(runtime) => runtime,
        Err(error) => {
            eprintln!("gproxy: cannot start the async runtime: {error}");
            return std::process::ExitCode::FAILURE;
        }
    };
    match runtime.block_on(run_with(cli, channels)) {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(error) => {
            // The log subscriber may or may not be installed by the time a
            // failure happens — a bad `--log-filter` is itself one of the
            // failures — so this goes straight to standard error.
            eprintln!("gproxy: {error}");
            std::process::ExitCode::FAILURE
        }
    }
}

/// Write generated text to standard output. A reader that closes early
/// (`| head`) is not a failure: it has everything it asked for.
fn print_generated(bytes: &[u8], what: &str) -> Result<()> {
    use std::io::Write as _;
    match std::io::stdout().lock().write_all(bytes) {
        Err(error) if error.kind() != std::io::ErrorKind::BrokenPipe => {
            Err(Error::other(format!("cannot write the {what}: {error}")))
        }
        _ => Ok(()),
    }
}

/// Run one invocation, with the configuration layered exactly once.
///
/// Returns to the caller rather than exiting, so the process's exit code is
/// decided in one place and a failure is printed in one format.
pub async fn run(cli: Cli) -> Result<()> {
    // These describe the binary, not an instance: no configuration is layered,
    // so they work before any master key or data directory exists.
    match &cli.command {
        Some(Command::Completions { shell }) => {
            let mut command = <Cli as clap::CommandFactory>::command();
            let mut script = Vec::new();
            clap_complete::generate(*shell, &mut command, "gproxy", &mut script);
            return print_generated(&script, "completion script");
        }
        Some(Command::Man { out_dir: Some(dir) }) => {
            let command = <Cli as clap::CommandFactory>::command();
            return clap_mangen::generate_to(command, dir)
                .map_err(|error| Error::other(format!("cannot write the man pages: {error}")));
        }
        Some(Command::Man { out_dir: None }) => {
            let command = <Cli as clap::CommandFactory>::command();
            let mut page = Vec::new();
            clap_mangen::Man::new(command)
                .render(&mut page)
                .map_err(|error| Error::other(format!("cannot render the man page: {error}")))?;
            return print_generated(&page, "man page");
        }
        _ => {}
    }

    let settings = config::settings(&cli)?;
    telemetry::init(&settings.telemetry)?;
    // Layered here with everything else, and refused here too: a bad
    // `--update-channel` is a startup failure rather than something discovered
    // six hours later by a background task nobody is watching.
    let updates = update::UpdateOptions::from_cli(&cli.options)?;

    // Kept before the `match`, which moves `cli.command`. The unit `service
    // install` writes has to name the `--config` file this invocation read,
    // and `Settings` is the result of the layering — it has deliberately
    // forgotten which file produced it.
    let config_path = cli.options.config.clone();

    // A first run with a person at the terminal is asked rather than
    // provisioned; everything else proceeds exactly as before.
    if wizard::wanted(&cli, &settings) {
        return wizard::run(cli, settings, updates).await;
    }

    match cli.command.unwrap_or(Command::Serve) {
        Command::Migrate { status } => instance::migrate(&settings.config, status).await,
        Command::Serve => serve::run(settings, updates).await,
        Command::Bootstrap {
            target: cli::BootstrapTarget::Admin,
        } => {
            let instance = instance::open(&settings, instance::OpenOptions::management()).await?;
            let report = bootstrap::ensure_admin(&instance.app, &settings.admin).await?;
            report.announce();
            instance.app.gproxy().shutdown();
            Ok(())
        }
        Command::Export {
            out,
            include_secrets,
        } => {
            let instance = instance::open(&settings, instance::OpenOptions::management()).await?;
            transfer::export(&instance.app, &out, include_secrets).await?;
            instance.app.gproxy().shutdown();
            Ok(())
        }
        Command::Import {
            input,
            from_v3,
            skip_unmappable_providers,
            mode,
            source_master_key,
        } => {
            let instance = instance::open(&settings, instance::OpenOptions::management()).await?;
            let result = match (&input, &from_v3) {
                (_, Some(document)) => v3::import(
                    &instance.app,
                    document,
                    source_master_key.as_deref(),
                    &settings.admin,
                    skip_unmappable_providers,
                )
                .await
                .map(|report| report.announce()),
                (Some(document), None) => {
                    transfer::import(&instance.app, document, mode, source_master_key.as_deref())
                        .await
                }
                // `clap` requires one of the two; this arm exists so the
                // grammar and the dispatch cannot drift apart silently.
                (None, None) => Err(Error::other("import needs --in or --from-v3")),
            };
            instance.app.gproxy().shutdown();
            result
        }
        // No database, no network, no runtime work: this one only reads the
        // resolved configuration and writes a file the init system will read.
        Command::Service { action } => service::run(&action, &settings, config_path.as_deref()),
        // Opens no database and touches no row: an update is about this
        // executable, not about this instance's configuration.
        Command::Update { check, channel } => update::run(&settings, updates, check, channel).await,
        Command::Completions { .. } | Command::Man { .. } => Ok(()),
    }
}
