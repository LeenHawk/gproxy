//! The gateway as a service of the current user, under the names of v4.
use crate::{
    Result,
    args::{self, Options, Service},
    config::Config,
    context,
};
use std::{
    env, fs, io,
    path::{Path, PathBuf, absolute},
    process::Command,
};

const UNIT: &str = "gproxy.service";
const LINGER: &str = "# X-GProxy-Linger=enabled-by-install";
const AGENTS: [&str; 2] = ["com.leenhawk.gproxy.cli", "io.github.leenhawk.gproxy"];
const TASK: &str = "gproxy";

struct Job {
    command: Vec<String>,
    directory: PathBuf,
    env_file: Option<String>,
    log: PathBuf,
}

pub fn main(action: Service, options: Options) -> Result<()> {
    match action {
        Service::Install { autostart } => {
            let autostart = args::flag(autostart, "autostart")?.unwrap_or(false);
            if autostart && !cfg!(target_os = "linux") {
                return Err("autostart is only available on Linux".into());
            }
            let job = Job::new(options)?;
            match env::consts::OS {
                "linux" => install_unit(&job, autostart)?,
                "macos" => install_agent(&job)?,
                "windows" => install_task(&job)?,
                _ => return Err(UNSUPPORTED.into()),
            }
            println!("Installed and started: {}", job.command.join(" "));
            println!("Other settings come from the configuration file and .env only.");
            Ok(())
        }
        Service::Uninstall => match env::consts::OS {
            "linux" => remove_unit(),
            "macos" => remove_agents(),
            "windows" => {
                let _ = quiet("schtasks", &["/end", "/tn", TASK]);
                run("schtasks", &["/delete", "/tn", TASK, "/f"])
            }
            _ => Err(UNSUPPORTED.into()),
        },
        Service::Status => match env::consts::OS {
            "linux" => run("systemctl", &["--user", "--no-pager", "status", UNIT]),
            "macos" => run(
                "launchctl",
                &["print", &format!("{}/{}", domain()?, AGENTS[0])],
            ),
            "windows" => run("schtasks", &["/query", "/tn", TASK, "/fo", "LIST", "/v"]),
            _ => Err(UNSUPPORTED.into()),
        },
    }
}

const UNSUPPORTED: &str = "services are available on Linux, macOS and Windows";

impl Job {
    fn new(options: Options) -> Result<Self> {
        let file = args::text(options.config.clone());
        let config = Config::load(options)?;
        let data_dir = absolute(&config.data_dir)?;
        fs::create_dir_all(&data_dir).map_err(context("create the data directory"))?;
        let mut command = vec![utf8(&env::current_exe()?)?, "serve".into()];
        let mut push = |name: &str, value: String| command.extend([name.into(), value]);
        if let Some(file) = file {
            push("--config", utf8(&absolute(file)?)?);
        }
        push("--host", config.host.to_string());
        push("--port", config.port.to_string());
        push("--data-dir", utf8(&data_dir)?);
        if let Some(url) = config.public_base_url {
            push("--public-base-url", url);
        }
        let env_file = args::text(env::var("GPROXY_ENV_FILE").ok());
        Ok(Self {
            command,
            directory: env::current_dir()?,
            env_file: match env_file {
                Some(file) => Some(utf8(&absolute(file)?)?),
                None => None,
            },
            log: data_dir.join("service.log"),
        })
    }
}

fn utf8(path: &Path) -> Result<String> {
    match path.to_str() {
        Some(path) if !path.contains(['\n', '\r']) => Ok(path.into()),
        _ => Err(format!("{} cannot be used in a service", path.display()).into()),
    }
}

fn run(program: &str, args: &[&str]) -> Result<()> {
    let status = Command::new(program).args(args).status();
    let status = status.map_err(|error| format!("cannot run {program}: {error}"))?;
    match status.success() {
        true => Ok(()),
        false => Err(format!("{program} {} failed", args.join(" ")).into()),
    }
}

fn quiet(program: &str, args: &[&str]) -> io::Result<bool> {
    Ok(Command::new(program).args(args).output()?.status.success())
}

fn remove(path: &Path) -> Result<bool> {
    match fs::remove_file(path) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
        result => Ok(result.map(|()| true)?),
    }
}

fn home() -> Result<PathBuf> {
    env::home_dir().ok_or_else(|| "the home directory is unknown".into())
}

fn unit_path() -> Result<PathBuf> {
    let config = match env::var_os("XDG_CONFIG_HOME").filter(|path| !path.is_empty()) {
        Some(path) => path.into(),
        None => home()?.join(".config"),
    };
    Ok(config.join("systemd/user").join(UNIT))
}

fn lingers() -> bool {
    env::var_os("USER").is_some_and(|user| Path::new("/var/lib/systemd/linger").join(user).exists())
}

fn unit(job: &Job, linger: bool) -> Result<String> {
    let quoted = |value: &str| {
        let value = value.replace('\\', "\\\\").replace('"', "\\\"");
        format!("\"{}\"", value.replace('%', "%%"))
    };
    let command = job.command.iter().map(|arg| quoted(arg).replace('$', "$$"));
    let command = command.collect::<Vec<_>>().join(" ");
    let directory = utf8(&job.directory)?.replace('%', "%%");
    let environment = match &job.env_file {
        Some(file) => format!(
            "Environment={}\n",
            quoted(&format!("GPROXY_ENV_FILE={file}"))
        ),
        None => String::new(),
    };
    let linger = if linger { LINGER } else { "" };
    Ok(format!(
        "{linger}
[Unit]
Description=GPROXY

[Service]
Type=exec
WorkingDirectory={directory}
{environment}ExecStart={command}
Restart=on-failure
RestartSec=5

[Install]
WantedBy=default.target
"
    ))
}

fn install_unit(job: &Job, autostart: bool) -> Result<()> {
    let path = unit_path()?;
    let mut linger = fs::read_to_string(&path).is_ok_and(|text| text.contains(LINGER));
    if autostart && !lingers() {
        run("loginctl", &["enable-linger"])?;
        linger = true;
    }
    if let Some(folder) = path.parent() {
        fs::create_dir_all(folder)?;
    }
    fs::write(&path, unit(job, linger)?)?;
    run("systemctl", &["--user", "daemon-reload"])?;
    run("systemctl", &["--user", "enable", UNIT])?;
    run("systemctl", &["--user", "restart", UNIT])
}

fn remove_unit() -> Result<()> {
    let path = unit_path()?;
    let text = fs::read_to_string(&path).map_err(|_| "the service is not installed")?;
    run("systemctl", &["--user", "disable", "--now", UNIT])?;
    remove(&path)?;
    run("systemctl", &["--user", "daemon-reload"])?;
    match text.contains(LINGER) {
        true => run("loginctl", &["disable-linger"]),
        false => Ok(()),
    }
}

fn domain() -> Result<String> {
    let id = Command::new("id").arg("-u").output()?;
    Ok(format!("gui/{}", String::from_utf8(id.stdout)?.trim()))
}

fn agent_path(label: &str) -> Result<PathBuf> {
    Ok(home()?.join(format!("Library/LaunchAgents/{label}.plist")))
}

fn escape(value: &str) -> String {
    let value = value.replace('&', "&amp;").replace('<', "&lt;");
    value.replace('>', "&gt;").replace('"', "&quot;")
}

fn agent(job: &Job) -> Result<String> {
    let string = |value: &str| format!("<string>{}</string>", escape(value));
    let command: String = job.command.iter().map(|arg| string(arg)).collect();
    let environment = match &job.env_file {
        Some(file) => format!(
            "<key>EnvironmentVariables</key><dict><key>GPROXY_ENV_FILE</key>{}</dict>\n",
            string(file)
        ),
        None => String::new(),
    };
    let label = string(AGENTS[0]);
    let directory = string(&utf8(&job.directory)?);
    let log = string(&utf8(&job.log)?);
    Ok(format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
<key>Label</key>{label}
<key>ProgramArguments</key><array>{command}</array>
<key>WorkingDirectory</key>{directory}
{environment}<key>RunAtLoad</key><true/>
<key>KeepAlive</key><dict><key>SuccessfulExit</key><false/></dict>
<key>StandardOutPath</key>{log}
<key>StandardErrorPath</key>{log}
</dict></plist>
"#
    ))
}

fn install_agent(job: &Job) -> Result<()> {
    stop_agents()?;
    let path = agent_path(AGENTS[0])?;
    if let Some(folder) = path.parent() {
        fs::create_dir_all(folder)?;
    }
    fs::write(&path, agent(job)?)?;
    run("launchctl", &["bootstrap", &domain()?, &utf8(&path)?])
}

fn stop_agents() -> Result<bool> {
    let mut found = false;
    for label in AGENTS {
        let _ = quiet("launchctl", &["bootout", &format!("{}/{label}", domain()?)]);
        found |= remove(&agent_path(label)?)?;
    }
    Ok(found)
}

fn remove_agents() -> Result<()> {
    match stop_agents()? {
        true => Ok(()),
        false => Err("the service is not installed".into()),
    }
}

fn task(job: &Job) -> Result<String> {
    let command = job.command.iter().map(|arg| format!("\"{arg}\""));
    let command = command.collect::<Vec<_>>().join(" ");
    let environment = match &job.env_file {
        Some(file) => format!("set \"GPROXY_ENV_FILE={file}\"&& "),
        None => String::new(),
    };
    let log = utf8(&job.log)?;
    let arguments = format!("/d /s /c \"{environment}{command} >> \"{log}\" 2>&1\"");
    Ok(format!(
        r#"<?xml version="1.0" encoding="UTF-16"?>
<Task version="1.4" xmlns="http://schemas.microsoft.com/windows/2004/02/mit/task">
<Triggers><LogonTrigger><Enabled>true</Enabled></LogonTrigger></Triggers>
<Principals><Principal id="Author">
<LogonType>InteractiveToken</LogonType><RunLevel>LeastPrivilege</RunLevel>
</Principal></Principals>
<Settings>
<MultipleInstancesPolicy>IgnoreNew</MultipleInstancesPolicy>
<DisallowStartIfOnBatteries>false</DisallowStartIfOnBatteries>
<StopIfGoingOnBatteries>false</StopIfGoingOnBatteries>
<StartWhenAvailable>true</StartWhenAvailable>
<ExecutionTimeLimit>PT0S</ExecutionTimeLimit>
<Priority>5</Priority>
<RestartOnFailure><Interval>PT1M</Interval><Count>3</Count></RestartOnFailure>
</Settings>
<Actions Context="Author"><Exec>
<Command>cmd.exe</Command>
<Arguments>{}</Arguments>
<WorkingDirectory>{}</WorkingDirectory>
</Exec></Actions>
</Task>
"#,
        escape(&arguments),
        escape(&utf8(&job.directory)?)
    ))
}

fn install_task(job: &Job) -> Result<()> {
    let text = task(job)?;
    let bytes = "\u{feff}".encode_utf16().chain(text.encode_utf16());
    let path = job.log.with_file_name("gproxy-task.xml");
    fs::write(&path, bytes.flat_map(u16::to_le_bytes).collect::<Vec<_>>())?;
    let _ = quiet("schtasks", &["/end", "/tn", TASK]);
    run(
        "schtasks",
        &["/create", "/tn", TASK, "/xml", &utf8(&path)?, "/f"],
    )?;
    run("schtasks", &["/run", "/tn", TASK])
}
