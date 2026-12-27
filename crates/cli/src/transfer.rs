//! `gyrcora export` and `gyrcora import`. They open the data directory themselves
//! and can run beside a serving instance, which picks the import up.
use crate::{Result, config::Config, context, host};
use gyrcora::standard::{ImportChanges, ImportConfiguration};
use std::{ffi::OsString, fs, io::Write, path::PathBuf};

const HELP: &str = "\
Usage: gyrcora export --out FILE [--include-secrets] [-c FILE]
       gyrcora import --from FILE [--replace] [--dry-run] [-c FILE]

export writes the configuration with the provider connections to a new file.
  --include-secrets  Add credentials, proxy passwords and secret settings, all
                     readable. Keep the file as safe as the credentials

import shows what changes and applies it.
  --replace   Remove what the file does not contain. By default it is kept, and
              only entries with the same ID are overwritten
  --dry-run   Only show what changes
";

#[derive(Default)]
struct Options {
    config: Option<PathBuf>,
    file: Option<PathBuf>,
    secrets: bool,
    replace: bool,
    dry_run: bool,
}

/// None after printing the help text.
fn options(import: bool, mut args: impl Iterator<Item = OsString>) -> Result<Option<Options>> {
    let mut options = Options::default();
    while let Some(arg) = args.next() {
        let mut file = |name: &str| {
            let file = args.next().ok_or_else(|| format!("{name} needs a file"))?;
            Ok::<_, String>(Some(PathBuf::from(file)))
        };
        match arg.to_str() {
            Some("-h" | "--help") => {
                print!("{HELP}");
                return Ok(None);
            }
            Some("-c" | "--config") => options.config = file("--config")?,
            Some("--out") if !import => options.file = file("--out")?,
            Some("--include-secrets") if !import => options.secrets = true,
            Some("--from") if import => options.file = file("--from")?,
            Some("--replace") if import => options.replace = true,
            Some("--dry-run") if import => options.dry_run = true,
            _ => return Err("unknown argument, see --help".into()),
        }
    }
    Ok(Some(options))
}

pub fn export(args: impl Iterator<Item = OsString>) -> Result<()> {
    let Some(options) = options(false, args)? else {
        return Ok(());
    };
    let out = options.file.ok_or("--out is needed")?;
    let config = Config::load(options.config)?;
    if config.database_url.is_none() && !config.data_dir.join("gyrcora.db").exists() {
        return Err(format!("no instance in {}", config.data_dir.display()).into());
    }
    let mut create = fs::OpenOptions::new();
    create.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut create, 0o600);
    let mut file = create
        .open(&out)
        .map_err(|e| format!("cannot create {}: {e}", out.display()))?;
    let written = run(host::offline(&config, async |manager, channels| {
        let text = channels
            .export(manager, options.secrets)
            .await
            .map_err(context("export"))?;
        file.write_all(text.as_bytes()).map_err(context("write"))?;
        file.sync_all().map_err(context("write"))
    }));
    if written.is_err() {
        let _ = fs::remove_file(&out);
        return written;
    }
    if options.secrets {
        eprintln!("warning: anyone who can read this file can use the credentials in it");
    } else {
        eprintln!("credentials and other secrets are left out, see --include-secrets");
    }
    eprintln!("exported to {}", out.display());
    Ok(())
}

pub fn import(args: impl Iterator<Item = OsString>) -> Result<()> {
    let Some(options) = options(true, args)? else {
        return Ok(());
    };
    let from = options.file.ok_or("--from is needed")?;
    let input = ImportConfiguration {
        file: fs::read_to_string(&from)
            .map_err(|e| format!("cannot read {}: {e}", from.display()))?,
        replace: options.replace,
    };
    let config = Config::load(options.config)?;
    run(host::offline(&config, async |manager, channels| {
        let preview = channels
            .preview_import(manager, &input)
            .await
            .map_err(context("import"))?;
        let current = manager.snapshot();
        let summary = current.compare(&preview.document);
        for (what, names) in [
            ("changed sections", &summary.changed_sections),
            ("providers added", &summary.added),
            ("providers changed", &summary.changed),
            ("providers removed", &summary.removed),
        ] {
            show(what, names);
        }
        report(&preview.changes);
        if options.dry_run {
            eprintln!("nothing was changed");
            return Ok(());
        }
        let result = channels
            .import(manager, &input, preview.revision)
            .await
            .map_err(context("import"))?;
        show(
            "credentials not replaced, because they changed meanwhile",
            &result.credentials_failed,
        );
        eprintln!("imported as revision {}", result.revision);
        Ok(())
    }))
}

fn show(what: &str, names: &[String]) {
    if !names.is_empty() {
        eprintln!("{what}: {}", names.join(", "));
    }
}

fn report(changes: &ImportChanges) {
    show("credentials added", &changes.credentials_added);
    show("credentials changed", &changes.credentials_changed);
    show("credentials removed", &changes.credentials_removed);
    show(
        "credentials neither in the file nor stored",
        &changes.credentials_missing,
    );
    show(
        "providers disabled until their credentials are stored",
        &changes.providers_disabled,
    );
    show("secrets to enter again", &changes.incomplete);
}

fn run(work: impl Future<Output = Result<()>>) -> Result<()> {
    tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()?
        .block_on(work)
}
