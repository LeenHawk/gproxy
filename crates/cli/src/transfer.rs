//! `gproxy export` and `gproxy import`. They open the data directory themselves
//! and can run beside a serving instance, which picks the import up.
use crate::{
    Result,
    args::{Export, Import, ImportMode},
    config::Config,
    context, host,
};
use gproxy::standard::{ImportChanges, ImportConfiguration};
use std::{fs, io::Write};

pub fn export(options: Export, config: Config) -> Result<()> {
    let out = options.out;
    if config.dsn.is_none() && !config.data_dir.join("gproxy.db").exists() {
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
            .export(manager, options.include_secrets)
            .await
            .map_err(context("export"))?;
        file.write_all(text.as_bytes()).map_err(context("write"))?;
        file.sync_all().map_err(context("write"))
    }));
    if written.is_err() {
        let _ = fs::remove_file(&out);
        return written;
    }
    if options.include_secrets {
        eprintln!("warning: anyone who can read this file can use the credentials in it");
    } else {
        eprintln!("credentials and other secrets are left out, see --include-secrets");
    }
    eprintln!("exported to {}", out.display());
    Ok(())
}

pub fn import(options: Import, config: Config) -> Result<()> {
    let from = options.input;
    let input = ImportConfiguration {
        file: fs::read_to_string(&from)
            .map_err(|e| format!("cannot read {}: {e}", from.display()))?,
        replace: options.mode == ImportMode::Replace,
    };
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
