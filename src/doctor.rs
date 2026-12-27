//! `herdr-cron doctor` and the installer's preflight.
//!
//! Read-only: never enables or starts the service, runs a job, spawns `hc`,
//! or creates/modifies files. Never prints job commands or environment values.

use crate::config::Settings;
use crate::daemon::{self, AgentSpec, Inspection, Runtime, Startup};
use crate::schedule::Job;
use crate::space::{self, LiveSpace};
use anyhow::{Result, bail};
use chrono::{DateTime, Utc};
use chrono_tz::Tz;
use nix::unistd::getuid;
use nix::unistd::{AccessFlags, access};
use std::collections::BTreeMap;
use std::ffi::OsString;
use std::fmt::Write as _;
use std::fs;
use std::io::{self, BufRead, BufReader, ErrorKind, IsTerminal, Read, Write};
use std::os::unix::fs::FileTypeExt;
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::time::Duration;

/// Variables that tie a process to one interactive terminal.
const TERMINAL_VARS: &[&str] = &["HC_TERMINAL_ID"];
const CORE_SOCKET_VAR: &str = "HC_SOCKET";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Level {
    Ok,
    Warning,
    Error,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Section {
    Config,
    NextLogin,
    RightNow,
}

impl Section {
    const ALL: [Self; 3] = [Self::Config, Self::NextLogin, Self::RightNow];

    fn title(self) -> &'static str {
        match self {
            Self::Config => "Config",
            Self::NextLogin => "Next login",
            Self::RightNow => "Right now",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Finding {
    section: Section,
    level: Level,
    message: String,
    next: Option<String>,
}

fn ok(section: Section, message: impl Into<String>) -> Finding {
    Finding {
        section,
        level: Level::Ok,
        message: message.into(),
        next: None,
    }
}

fn warning(section: Section, message: impl Into<String>, next: impl Into<String>) -> Finding {
    Finding {
        section,
        level: Level::Warning,
        message: message.into(),
        next: Some(next.into()),
    }
}

fn error(section: Section, message: impl Into<String>, next: impl Into<String>) -> Finding {
    Finding {
        section,
        level: Level::Error,
        message: message.into(),
        next: Some(next.into()),
    }
}

fn count(findings: &[Finding], level: Level) -> usize {
    findings.iter().filter(|f| f.level == level).count()
}

#[derive(Clone, Copy)]
enum Color {
    Heading,
    Success,
    Warning,
    Error,
}

impl Color {
    fn paint(self, enabled: bool, text: &str) -> String {
        if !enabled {
            return text.to_owned();
        }
        let code = match self {
            Self::Heading => "1;36",
            Self::Success => "32",
            Self::Warning => "33",
            Self::Error => "31",
        };
        format!("\x1b[{code}m{text}\x1b[0m")
    }
}

fn terminal_color(output: impl IsTerminal) -> bool {
    output.is_terminal()
        && std::env::var_os("NO_COLOR").is_none_or(|value| value.is_empty())
        && !std::env::var("TERM").is_ok_and(|value| value == "dumb")
}

pub(super) fn style_error(message: &str) -> String {
    Color::Error.paint(terminal_color(io::stderr()), message)
}

fn render(findings: &[Finding], color: bool) -> String {
    let mut out = String::new();
    for section in Section::ALL {
        let _ = writeln!(out, "{}", Color::Heading.paint(color, section.title()));
        findings
            .iter()
            .filter(|f| f.section == section && f.level == Level::Ok)
            .for_each(|f| {
                let _ = writeln!(out, "  {}", f.message);
            });
    }
    for (level, title, style) in [
        (Level::Warning, "Warnings", Color::Warning),
        (Level::Error, "Errors", Color::Error),
    ] {
        let listed: Vec<_> = findings.iter().filter(|f| f.level == level).collect();
        if listed.is_empty() {
            continue;
        }
        let _ = writeln!(out, "\n{}", style.paint(color, title));
        out.push_str(&bullets(&listed, color.then_some(style)));
    }
    if findings.iter().all(|f| f.level == Level::Ok) {
        let _ = writeln!(
            out,
            "\n{}",
            Color::Success.paint(color, "No warnings or errors.")
        );
    }
    out
}

fn bullets(findings: &[&Finding], style: Option<Color>) -> String {
    findings.iter().fold(String::new(), |mut out, f| {
        let line = format!("  - {}: {}", f.section.title(), f.message);
        let line = match style {
            Some(style) => style.paint(true, &line),
            None => line,
        };
        let _ = writeln!(out, "{line}");
        if let Some(next) = &f.next {
            let _ = writeln!(out, "    next: {next}");
        }
        out
    })
}

/// Everything doctor and preflight consume, resolved once from `Settings`.
/// Keeps the checks independent of how settings are loaded.
struct Inputs {
    home: PathBuf,
    config_path: PathBuf,
    crontab: PathBuf,
    state_dir: PathBuf,
    cwd: PathBuf,
    timezone: Tz,
    core_env: BTreeMap<String, OsString>,
    spaces: BTreeMap<String, String>,
    jobs: Result<Vec<Job>>,
    hc: Result<PathBuf>,
    /// `None` when `hc` could not be resolved.
    service_env: Option<BTreeMap<String, OsString>>,
    program: PathBuf,
    plist: PathBuf,
    log: PathBuf,
}

fn gather(settings: &Settings, program: &Path) -> Inputs {
    let hc = settings.hc_executable();
    let service_env = hc.as_ref().ok().map(|hc| settings.service_env(hc));
    Inputs {
        home: settings.home.clone(),
        config_path: settings.config_path.clone(),
        crontab: settings.crontab.clone(),
        state_dir: settings.state_dir.clone(),
        cwd: settings.cwd.clone(),
        timezone: settings.timezone,
        core_env: settings.core_env.clone(),
        spaces: settings.spaces.clone(),
        jobs: settings.jobs(),
        hc,
        service_env,
        program: program.to_path_buf(),
        plist: daemon::service_path(&settings.home),
        log: daemon::log_path(&settings.home),
    }
}

fn spec(inputs: &Inputs) -> Option<AgentSpec> {
    inputs.service_env.as_ref().map(|environment| AgentSpec {
        home: inputs.home.clone(),
        program: inputs.program.clone(),
        environment: environment.clone(),
    })
}

// ---------- Config ----------

fn config_findings(inputs: &Inputs, now: DateTime<Utc>) -> Vec<Finding> {
    let mut findings = vec![settings_file(&inputs.config_path)];
    findings.extend(crontab(inputs, now));
    findings.push(working_dir(&inputs.cwd));
    findings.push(writable_dir("state directory", &inputs.state_dir));
    findings.extend(
        inputs
            .log
            .parent()
            .map(|dir| writable_dir("log directory", dir)),
    );
    findings.extend(
        inputs
            .plist
            .parent()
            .map(|dir| writable_dir("LaunchAgents directory", dir)),
    );
    findings.push(executable("herdr-cron executable", &inputs.program));
    if let Some(dir) = daemon::build_output_dir(&inputs.program) {
        findings.push(warning(
            Section::Config,
            format!(
                "herdr-cron executable is in build output {}; the LaunchAgent must not run from there",
                dir.display()
            ),
            "run `mise run install`, then use the `herdr-cron` in ~/.local/bin",
        ));
    }
    findings.push(match &inputs.hc {
        Ok(hc) => executable("hc executable", hc),
        Err(e) => error(
            Section::Config,
            format!("hc executable not found: {e:#}"),
            "install hc or set its absolute path in the settings file",
        ),
    });
    if let Some(env) = &inputs.service_env {
        findings.extend(service_env(env, &inputs.home, &inputs.core_env));
    }
    findings
}

fn settings_file(path: &Path) -> Finding {
    match fs::metadata(path) {
        Err(e) if e.kind() == ErrorKind::NotFound => ok(
            Section::Config,
            format!("settings: {} absent; using defaults", path.display()),
        ),
        Err(e) => error(
            Section::Config,
            format!("settings {}: {e}", path.display()),
            "fix permissions on the settings file",
        ),
        Ok(meta) if !meta.is_file() => error(
            Section::Config,
            format!("settings {} is not a file", path.display()),
            "replace it with a settings file or remove it",
        ),
        Ok(_) if !permitted(path, AccessFlags::R_OK) => error(
            Section::Config,
            format!("settings {} is not readable", path.display()),
            "chmod u+r on the settings file",
        ),
        Ok(_) => ok(Section::Config, format!("settings: {}", path.display())),
    }
}

fn crontab(inputs: &Inputs, now: DateTime<Utc>) -> Vec<Finding> {
    let path = &inputs.crontab;
    let zone = inputs.timezone;
    let mut findings = Vec::new();
    if !path.is_absolute() {
        findings.push(error(
            Section::Config,
            format!("crontab path {} is not absolute", path.display()),
            "use an absolute crontab path; the service has no shell working directory",
        ));
    }
    match &inputs.jobs {
        Err(e) => findings.push(error(
            Section::Config,
            format!("crontab {}: {e:#}", path.display()),
            "fix the reported line, then run `herdr-cron check`; a running scheduler keeps its last valid crontab until then",
        )),
        Ok(jobs) if jobs.is_empty() => findings.push(warning(
            Section::Config,
            format!("crontab {} has no jobs", path.display()),
            "add a five-field schedule line to the crontab",
        )),
        Ok(jobs) => {
            findings.push(ok(
                Section::Config,
                format!(
                    "crontab: {} · {} job(s) · {zone}",
                    path.display(),
                    jobs.len()
                ),
            ));
            findings.extend(jobs.iter().map(|job| match job.next_after(now, zone) {
                Some(next) => ok(
                    Section::Config,
                    format!(
                        "  line {}: next {}",
                        job.line,
                        next.with_timezone(&zone).to_rfc3339()
                    ),
                ),
                None => warning(
                    Section::Config,
                    format!("crontab line {}: no upcoming occurrence", job.line),
                    "fix the schedule fields on that line",
                ),
            }));
        }
    }
    findings
}

fn permitted(path: &Path, flags: AccessFlags) -> bool {
    access(path, flags).is_ok()
}

fn working_dir(path: &Path) -> Finding {
    let next = "set the job working directory to an existing directory you can enter";
    if !path.is_absolute() {
        return error(
            Section::Config,
            format!("job working directory {} is not absolute", path.display()),
            next,
        );
    }
    match fs::metadata(path) {
        Err(e) => error(
            Section::Config,
            format!("job working directory {}: {e}", path.display()),
            next,
        ),
        Ok(meta) if !meta.is_dir() => error(
            Section::Config,
            format!(
                "job working directory {} is not a directory",
                path.display()
            ),
            next,
        ),
        Ok(_) if !permitted(path, AccessFlags::R_OK | AccessFlags::X_OK) => error(
            Section::Config,
            format!(
                "job working directory {} is not readable and searchable",
                path.display()
            ),
            next,
        ),
        Ok(_) => ok(
            Section::Config,
            format!("job working directory: {}", path.display()),
        ),
    }
}

/// Checks that `path` is a writable directory, or that its nearest existing
/// ancestor is one so the directory can be created later. Writes nothing.
fn writable_dir(label: &str, path: &Path) -> Finding {
    let next = format!("make {label} or its parent a directory you can write");
    if !path.is_absolute() {
        return error(
            Section::Config,
            format!("{label} {} is not absolute", path.display()),
            next,
        );
    }
    let Some(existing) = path.ancestors().find(|p| p.symlink_metadata().is_ok()) else {
        return error(
            Section::Config,
            format!("{label} {}: no existing ancestor", path.display()),
            next,
        );
    };
    let flags = AccessFlags::W_OK | AccessFlags::X_OK;
    match fs::metadata(existing) {
        Err(e) => error(
            Section::Config,
            format!("{label} {}: {}: {e}", path.display(), existing.display()),
            next,
        ),
        Ok(meta) if !meta.is_dir() => error(
            Section::Config,
            format!(
                "{label} {}: {} is not a directory",
                path.display(),
                existing.display()
            ),
            next,
        ),
        Ok(_) if !permitted(existing, flags) => error(
            Section::Config,
            format!(
                "{label} {}: {} is not writable",
                path.display(),
                existing.display()
            ),
            next,
        ),
        Ok(_) if existing == path => ok(Section::Config, format!("{label}: {}", path.display())),
        Ok(_) => ok(
            Section::Config,
            format!(
                "{label}: {} (not yet created; no action needed)",
                path.display()
            ),
        ),
    }
}

fn executable(label: &str, path: &Path) -> Finding {
    let next = format!("install it or point the settings at an absolute path to the {label}");
    if !path.is_absolute() {
        return error(
            Section::Config,
            format!("{label} {} is not absolute", path.display()),
            next,
        );
    }
    match fs::metadata(path) {
        Err(e) => error(
            Section::Config,
            format!("{label} {}: {e}", path.display()),
            next,
        ),
        Ok(meta) if !meta.is_file() => error(
            Section::Config,
            format!("{label} {} is not a file", path.display()),
            next,
        ),
        Ok(_) if !permitted(path, AccessFlags::X_OK) => error(
            Section::Config,
            format!("{label} {} is not executable", path.display()),
            next,
        ),
        Ok(_) => ok(Section::Config, format!("{label}: {}", path.display())),
    }
}

/// Checks the environment the service will run with. Prints names only.
fn service_env(
    env: &BTreeMap<String, OsString>,
    home: &Path,
    core_env: &BTreeMap<String, OsString>,
) -> Vec<Finding> {
    let rebuild = "fix the settings, then rerun `herdr-cron daemon install`";
    let mut findings = vec![ok(
        Section::Config,
        format!(
            "service environment: {}",
            env.keys().map(String::as_str).collect::<Vec<_>>().join(" ")
        ),
    )];
    if env.get("HOME").map(OsString::as_os_str) != Some(home.as_os_str()) {
        findings.push(error(
            Section::Config,
            "service environment HOME differs from your home directory",
            rebuild,
        ));
    }
    match env.get("PATH") {
        None => findings.push(error(
            Section::Config,
            "service environment has no PATH",
            rebuild,
        )),
        Some(path) => {
            let entries: Vec<_> = std::env::split_paths(path).collect();
            if entries.iter().any(|p| !p.is_absolute()) {
                findings.push(error(
                    Section::Config,
                    "service PATH has empty or relative entries",
                    rebuild,
                ));
            }
        }
    }
    findings.extend(
        TERMINAL_VARS
            .iter()
            .filter(|name| env.contains_key(**name))
            .map(|name| {
                error(
                    Section::Config,
                    format!("service environment carries terminal-specific {name}"),
                    rebuild,
                )
            }),
    );
    findings.extend(
        core_env
            .iter()
            .filter(|(name, value)| env.get(*name) != Some(*value))
            .map(|(name, _)| {
                error(
                    Section::Config,
                    format!("service environment does not carry the Core setting {name}"),
                    rebuild,
                )
            }),
    );
    if env
        .get(CORE_SOCKET_VAR)
        .is_some_and(|socket| !Path::new(socket).is_absolute())
    {
        findings.push(error(
            Section::Config,
            format!("{CORE_SOCKET_VAR} is not an absolute path"),
            format!("set {CORE_SOCKET_VAR} to an absolute path"),
        ));
    }
    findings
}

// ---------- Next login / Right now ----------

fn startup_finding(startup: Startup, service_file: &Path) -> Finding {
    let s = Section::NextLogin;
    let kind = if cfg!(target_os = "macos") {
        "LaunchAgent"
    } else {
        "systemd user unit"
    };
    let manager = if cfg!(target_os = "macos") {
        "launchd"
    } else {
        "systemd"
    };
    match startup {
        Startup::Enabled => ok(s, format!("{kind} installed and enabled; starts at login")),
        Startup::Missing => error(
            s,
            format!("{kind} not installed; scheduler will not start at login"),
            "run `herdr-cron daemon install`",
        ),
        Startup::Disabled => error(
            s,
            format!("{kind} installed but disabled in {manager}; will not start at login"),
            "run `herdr-cron daemon install` to re-enable it",
        ),
        Startup::Unverifiable => error(
            s,
            format!("could not verify the {manager} enable state"),
            "rerun `herdr-cron doctor` from your login session",
        ),
        Startup::Invalid => error(
            s,
            format!(
                "{} does not match this configuration or is not managed by herdr-cron",
                service_file.display()
            ),
            format!(
                "run `herdr-cron daemon install`; if {} belongs to another program, move it first",
                service_file.display()
            ),
        ),
        Startup::Unmanaged => warning(
            s,
            "no supported user service manager detected (run `herdr-cron serve` manually)",
            "use a systemd user session or start `herdr-cron serve` inside `hc`",
        ),
    }
}

fn runtime_finding(runtime: Runtime, startup: Startup, log: &Path) -> Finding {
    let s = Section::RightNow;
    match runtime {
        Runtime::Running => ok(s, "scheduler running"),
        Runtime::NoGui => ok(
            s,
            "no desktop login session here; the scheduler is not expected to run now",
        ),
        Runtime::Stopped if startup == Startup::Enabled => warning(
            s,
            "scheduler enabled but not running",
            format!(
                "start it with `herdr-cron daemon restart`; if you did not stop it with `herdr-cron daemon stop`, read {} first",
                log.display()
            ),
        ),
        Runtime::Stopped => ok(s, "scheduler not running"),
        Runtime::Failed => error(
            s,
            "scheduler failed",
            format!(
                "read {}; fix the cause, then rerun `herdr-cron daemon install`",
                log.display()
            ),
        ),
        Runtime::Unverifiable => warning(
            s,
            "could not determine whether the scheduler is running",
            "rerun `herdr-cron doctor` from your login session",
        ),
        Runtime::Unmanaged => ok(s, "scheduler not managed by a login service"),
    }
}

#[cfg(target_os = "linux")]
fn linger_finding(linger: Option<bool>) -> Option<Finding> {
    let user = std::env::var("USER").unwrap_or_else(|_| "$USER".to_owned());
    match linger {
        Some(true) => Some(ok(
            Section::NextLogin,
            "systemd lingering is enabled; scheduler keeps running after logout",
        )),
        Some(false) => Some(warning(
            Section::NextLogin,
            "systemd lingering is disabled; scheduler stops when you log out",
            format!("run `sudo loginctl enable-linger {user}`"),
        )),
        None => None,
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum CoreProbe {
    /// Core answered `server.status`.
    Ready {
        socket: PathBuf,
        version: Option<String>,
    },
    Absent(PathBuf),
    Refused(PathBuf),
    Denied(PathBuf),
    NotSocket(PathBuf),
    Failed(PathBuf, String),
    Unavailable(String),
}

const CORE_TIMEOUT: Duration = Duration::from_secs(2);
const CORE_REPLY_LIMIT: u64 = 64 * 1024;
const STATUS_REQUEST: &[u8] = b"{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"server.status\"}\n";

fn env_path(env: &BTreeMap<String, OsString>, name: &str) -> Option<PathBuf> {
    env.get(name).map(PathBuf::from).filter(|p| p.is_absolute())
}

/// `$XDG_CONFIG_HOME/herdr-core/config.toml`, else `~/.config/...`.
fn core_config_path(env: &BTreeMap<String, OsString>) -> Option<PathBuf> {
    env_path(env, "XDG_CONFIG_HOME")
        .or_else(|| env_path(env, "HOME").map(|h| h.join(".config")))
        .map(|dir| dir.join("herdr-core/config.toml"))
}

/// `socket` from Core's config. `Err` when the file or value is not
/// understood, so the probe never guesses.
fn config_socket(text: &str) -> Result<Option<PathBuf>, String> {
    let table: toml::Table = text
        .parse()
        .map_err(|_| "Core config is not valid TOML".to_owned())?;
    match table.get("socket") {
        None => Ok(None),
        Some(toml::Value::String(s)) if Path::new(s).is_absolute() => Ok(Some(s.into())),
        Some(_) => Err("Core config `socket` is not an absolute path".into()),
    }
}

/// Core's socket path resolution (hc 0.1.22): HC_SOCKET, config `socket`,
/// runtime dir, then state dir. `config` is the config file text if present;
/// `run_user` is `/run/user/<uid>` if it exists.
fn resolve_socket(
    env: &BTreeMap<String, OsString>,
    config: Option<&str>,
    run_user: Option<PathBuf>,
) -> Result<PathBuf, String> {
    if let Some(socket) = env.get(CORE_SOCKET_VAR) {
        return Some(PathBuf::from(socket))
            .filter(|p| p.is_absolute())
            .ok_or_else(|| format!("{CORE_SOCKET_VAR} is not absolute"));
    }
    if let Some(socket) = config.map(config_socket).transpose()?.flatten() {
        return Ok(socket);
    }
    let session = env
        .get("HC_SESSION")
        .and_then(|s| s.to_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("default");
    if session.contains('/') {
        return Err("HC_SESSION contains `/`".into());
    }
    let file = format!("{session}.sock");
    if let Some(runtime) = env_path(env, "XDG_RUNTIME_DIR").or(run_user) {
        return Ok(runtime.join("herdr-core").join(file));
    }
    env_path(env, "XDG_STATE_HOME")
        .or_else(|| env_path(env, "HOME").map(|h| h.join(".local/state")))
        .map(|state| state.join("herdr-core").join(session).join(file))
        .ok_or_else(|| "no absolute HOME or XDG_STATE_HOME".into())
}

/// Locates Core from the service environment and asks `server.status` over
/// its socket. Never spawns `hc`, so an absent Core stays absent.
fn probe_core(env: &BTreeMap<String, OsString>) -> CoreProbe {
    if let Some(socket) = env_path(env, CORE_SOCKET_VAR) {
        return probe_socket(socket);
    }
    let config = match core_config_path(env).map(fs::read_to_string) {
        None => None,
        Some(Err(e)) if e.kind() == ErrorKind::NotFound => None,
        Some(Err(e)) => return CoreProbe::Unavailable(format!("read Core config: {e}")),
        Some(Ok(text)) => Some(text),
    };
    let run_user = Some(PathBuf::from(format!("/run/user/{}", getuid()))).filter(|p| p.is_dir());
    match resolve_socket(env, config.as_deref(), run_user) {
        Ok(socket) => probe_socket(socket),
        Err(reason) => CoreProbe::Unavailable(reason),
    }
}

fn probe_socket(socket: PathBuf) -> CoreProbe {
    match fs::metadata(&socket) {
        Err(e) if e.kind() == ErrorKind::NotFound => return CoreProbe::Absent(socket),
        Err(e) if e.kind() == ErrorKind::PermissionDenied => return CoreProbe::Denied(socket),
        Err(e) => return CoreProbe::Failed(socket, e.to_string()),
        Ok(meta) if !meta.file_type().is_socket() => return CoreProbe::NotSocket(socket),
        Ok(_) => {}
    }
    let stream = match UnixStream::connect(&socket) {
        Ok(stream) => stream,
        Err(e) => {
            return match e.kind() {
                ErrorKind::ConnectionRefused => CoreProbe::Refused(socket),
                ErrorKind::NotFound => CoreProbe::Absent(socket),
                ErrorKind::PermissionDenied => CoreProbe::Denied(socket),
                _ => CoreProbe::Failed(socket, e.to_string()),
            };
        }
    };
    match server_status(stream) {
        Ok(version) => CoreProbe::Ready { socket, version },
        Err(reason) => CoreProbe::Failed(socket, reason),
    }
}

/// One read-only `server.status` round trip with timeouts and a size bound.
fn server_status(mut stream: UnixStream) -> Result<Option<String>, String> {
    let io = |e: std::io::Error| e.to_string();
    stream.set_read_timeout(Some(CORE_TIMEOUT)).map_err(io)?;
    stream.set_write_timeout(Some(CORE_TIMEOUT)).map_err(io)?;
    stream.write_all(STATUS_REQUEST).map_err(io)?;
    let mut line = Vec::new();
    BufReader::new(stream.take(CORE_REPLY_LIMIT))
        .read_until(b'\n', &mut line)
        .map_err(io)?;
    if line.last() != Some(&b'\n') {
        return Err("no complete status reply".into());
    }
    let reply: serde_json::Value =
        serde_json::from_slice(&line).map_err(|_| "status reply is not JSON".to_owned())?;
    let core = reply
        .get("result")
        .and_then(|r| r.get("core"))
        .ok_or_else(|| match reply.get("error") {
            Some(_) => "Core answered status with an error".to_owned(),
            None => "status reply has no result.core".to_owned(),
        })?;
    Ok(core
        .get("version")
        .and_then(|v| v.as_str())
        .map(str::to_owned))
}

fn core_finding(probe: CoreProbe, runtime: Runtime) -> Finding {
    let s = Section::RightNow;
    let active = runtime == Runtime::Running;
    let down = |socket: &Path, what: &str| {
        let message = format!("Core {what} at {}", socket.display());
        if active {
            error(
                s,
                format!("{message}; the running scheduler pauses dispatch"),
                "start Core with `hc server start` or open Herdr; the scheduler resumes on its own",
            )
        } else {
            warning(
                s,
                message,
                "none needed if the scheduler is not running; it reaches or starts Core itself",
            )
        }
    };
    match probe {
        CoreProbe::Ready { socket, version } => ok(
            s,
            format!(
                "Core {} ready at {}",
                version.as_deref().unwrap_or("(unknown version)"),
                socket.display()
            ),
        ),
        CoreProbe::Absent(socket) => down(&socket, "not running (no socket)"),
        CoreProbe::Refused(socket) => down(&socket, "not running (stale socket)"),
        CoreProbe::Denied(socket) => error(
            s,
            format!(
                "permission denied connecting to Core at {}",
                socket.display()
            ),
            "fix ownership of the Core socket and its directory",
        ),
        CoreProbe::NotSocket(socket) => error(
            s,
            format!("{} is not a socket", socket.display()),
            format!("point {CORE_SOCKET_VAR} at the Core socket"),
        ),
        CoreProbe::Failed(socket, reason) => error(
            s,
            format!("cannot connect to Core at {}: {reason}", socket.display()),
            "check `hc server status` in a terminal",
        ),
        CoreProbe::Unavailable(reason) => warning(
            s,
            format!("Core check unavailable: {reason}"),
            "run `hc server status` yourself if you need to know",
        ),
    }
}

/// When the earliest job is due, so the user knows when to look at `history`.
fn next_run(inputs: &Inputs, now: DateTime<Utc>) -> Option<Finding> {
    let zone = inputs.timezone;
    let (time, line) = inputs
        .jobs
        .as_ref()
        .ok()?
        .iter()
        .filter_map(|job| Some((job.next_after(now, zone)?, job.line)))
        .min()?;
    Some(ok(
        Section::RightNow,
        format!(
            "next run due {} (crontab line {line}); afterwards, check `herdr-cron history`",
            time.with_timezone(&zone).to_rfc3339()
        ),
    ))
}

fn spaces_findings(spaces: &BTreeMap<String, String>, live: Option<&[LiveSpace]>) -> Vec<Finding> {
    if spaces.is_empty() {
        return Vec::new();
    }
    let Some(live) = live else {
        return vec![warning(
            Section::Config,
            format!(
                "[spaces] has {} mapping(s) that could not be verified because Herdr.app is not running",
                spaces.len()
            ),
            "open Herdr.app and rerun `herdr-cron doctor` to verify [spaces]",
        )];
    };
    spaces
        .iter()
        .map(|(name, id)| {
            if live.iter().any(|s| s.id == *id) {
                ok(Section::Config, format!("space `{name}` -> {id}"))
            } else {
                warning(
                    Section::Config,
                    format!("space `{name}` ({id}) was not found in Herdr"),
                    "run `herdr-app ls` and update [spaces] in config.toml",
                )
            }
        })
        .collect()
}

#[cfg(test)]
fn diagnose(
    inputs: &Inputs,
    now: DateTime<Utc>,
    inspect: impl Fn(&AgentSpec) -> Inspection,
    probe: impl Fn(&BTreeMap<String, OsString>) -> CoreProbe,
) -> Vec<Finding> {
    diagnose_with_spaces(inputs, now, inspect, probe, || None)
}

fn diagnose_with_spaces(
    inputs: &Inputs,
    now: DateTime<Utc>,
    inspect: impl Fn(&AgentSpec) -> Inspection,
    probe: impl Fn(&BTreeMap<String, OsString>) -> CoreProbe,
    probe_spaces: impl FnOnce() -> Option<Vec<LiveSpace>>,
) -> Vec<Finding> {
    let mut findings = config_findings(inputs, now);
    if !inputs.spaces.is_empty() {
        let live = probe_spaces();
        findings.extend(spaces_findings(&inputs.spaces, live.as_deref()));
    }
    let Some(spec) = spec(inputs) else {
        findings.push(error(
            Section::NextLogin,
            "service setup not checked: hc executable unresolved",
            "fix the Config errors, then rerun `herdr-cron doctor`",
        ));
        return findings;
    };
    let inspection = inspect(&spec);
    findings.push(startup_finding(inspection.startup, &inputs.plist));
    #[cfg(target_os = "linux")]
    if inspection.startup != Startup::Unmanaged {
        findings.extend(linger_finding(daemon::linux::probe_linger()));
    }
    findings.extend(
        inspection
            .startup_detail
            .iter()
            .map(|line| ok(Section::NextLogin, format!("  {line}"))),
    );
    findings.push(runtime_finding(
        inspection.runtime,
        inspection.startup,
        &inputs.log,
    ));
    if inspection.runtime == Runtime::Running {
        findings.extend(next_run(inputs, now));
    }
    findings.extend(
        inspection
            .runtime_detail
            .iter()
            .map(|line| ok(Section::RightNow, format!("  {line}"))),
    );
    findings.push(core_finding(probe(&spec.environment), inspection.runtime));
    findings
}

fn checked(inputs: &Inputs, now: DateTime<Utc>) -> Result<AgentSpec> {
    let findings = config_findings(inputs, now);
    let errors: Vec<_> = findings
        .iter()
        .filter(|f| f.level == Level::Error)
        .collect();
    match spec(inputs) {
        Some(spec) if errors.is_empty() => Ok(spec),
        _ => bail!(
            "preflight found {} problem(s):\n{}",
            errors.len(),
            bullets(&errors, None).trim_end()
        ),
    }
}

/// Validates configuration and directories without needing a running service
/// or Core. Returns the agent the installer should write.
pub fn preflight(settings: &Settings, program: &Path) -> Result<AgentSpec> {
    checked(&gather(settings, program), Utc::now())
}

pub fn run(settings: &Settings, program: &Path) -> Result<()> {
    let findings = diagnose_with_spaces(
        &gather(settings, program),
        Utc::now(),
        daemon::inspect,
        probe_core,
        space::probe_herdr_app,
    );
    print!("{}", render(&findings, terminal_color(io::stdout())));
    match count(&findings, Level::Error) {
        0 => Ok(()),
        n => bail!("doctor found {n} error(s)"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::schedule;
    use std::os::unix::fs::PermissionsExt;
    use std::os::unix::net::UnixListener;
    use tempfile::TempDir;

    const SECRET: &str = "hunter2";

    fn exe(dir: &Path, name: &str) -> PathBuf {
        let path = dir.join(name);
        fs::write(&path, "#!/bin/sh\n").unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
        path
    }

    fn env(home: &Path) -> BTreeMap<String, OsString> {
        BTreeMap::from([
            ("HOME".into(), home.as_os_str().into()),
            ("PATH".into(), "/usr/bin:/bin".into()),
            ("API_TOKEN".into(), SECRET.into()),
        ])
    }

    fn inputs(tmp: &TempDir) -> Inputs {
        let home = tmp.path().to_path_buf();
        let crontab = home.join("crontab");
        let text = format!("*/5 * * * * echo {SECRET}\n");
        fs::write(&crontab, &text).unwrap();
        Inputs {
            config_path: home.join("config.toml"),
            crontab,
            state_dir: home.join("state/herdr-cron"),
            cwd: home.clone(),
            timezone: chrono_tz::America::New_York,
            core_env: BTreeMap::new(),
            spaces: BTreeMap::new(),
            jobs: schedule::parse(&text),
            hc: Ok(exe(&home, "hc")),
            service_env: Some(env(&home)),
            program: exe(&home, "herdr-cron"),
            plist: home.join("Library/LaunchAgents/x.plist"),
            log: home.join("Library/Logs/herdr-cron/supervisor.log"),
            home,
        }
    }

    #[test]
    fn spaces_findings_warns_when_stale_or_herdr_app_not_running() {
        let configured = BTreeMap::from([
            ("good".into(), "sp111".into()),
            ("stale".into(), "sp999".into()),
        ]);

        // Herdr.app not running: single warning about unverified mappings.
        let offline = spaces_findings(&configured, None);
        assert_eq!(offline.len(), 1);
        assert_eq!(offline[0].level, Level::Warning);
        assert!(offline[0].message.contains("Herdr.app is not running"));

        // Herdr.app running: good is Ok, stale is Warning.
        let live = vec![LiveSpace {
            id: "sp111".into(),
            name: "good".into(),
            machine: None,
        }];
        let checked = spaces_findings(&configured, Some(&live));
        assert_eq!(checked.len(), 2);
        assert!(
            checked
                .iter()
                .any(|f| f.level == Level::Ok && f.message.contains("good"))
        );
        assert!(
            checked
                .iter()
                .any(|f| f.level == Level::Warning && f.message.contains("stale"))
        );

        // Empty [spaces]: no findings even when Herdr.app is closed.
        assert!(spaces_findings(&BTreeMap::new(), None).is_empty());
    }

    fn now() -> DateTime<Utc> {
        DateTime::from_timestamp(1_700_000_000, 0).unwrap()
    }

    fn errors(findings: &[Finding]) -> Vec<&str> {
        findings
            .iter()
            .filter(|f| f.level == Level::Error)
            .map(|f| f.message.as_str())
            .collect()
    }

    fn inspection(startup: Startup, runtime: Runtime) -> Inspection {
        Inspection {
            startup,
            runtime,
            startup_detail: vec!["plist ok".into()],
            runtime_detail: Vec::new(),
        }
    }

    #[test]
    fn report_styles_severities_only_when_color_is_enabled() {
        let findings = [
            warning(Section::Config, "Warning detail", "Review settings"),
            error(Section::RightNow, "Error detail", "Read the log"),
        ];
        let plain = render(&findings, false);
        assert!(!plain.contains('\x1b'), "{plain}");
        let colored = render(&findings, true);
        assert!(colored.contains("\x1b[1;36mConfig\x1b[0m"));
        assert!(colored.contains("\x1b[33m  - Config: Warning detail\x1b[0m"));
        assert!(colored.contains("\x1b[31m  - Right now: Error detail\x1b[0m"));
        assert!(colored.contains("\x1b[0m\n    next: Read the log"));
        let clean = render(&[ok(Section::Config, "Config is valid")], true);
        assert!(clean.contains("\x1b[32mNo warnings or errors.\x1b[0m"));
    }

    #[test]
    fn valid_config_has_no_errors_and_hides_secrets() {
        let tmp = TempDir::new().unwrap();
        let findings = config_findings(&inputs(&tmp), now());
        assert_eq!(errors(&findings), Vec::<&str>::new());
        let text = render(&findings, false);
        assert!(!text.contains(SECRET), "{text}");
        assert!(!text.contains("echo"), "{text}");
        assert!(text.contains("API_TOKEN"), "{text}");
        assert!(
            text.contains("line 1: next 2023-11-14T17:15:00-05:00"),
            "{text}"
        );
        assert!(
            text.contains("(not yet created; no action needed)"),
            "{text}"
        );
        assert!(checked(&inputs(&tmp), now()).is_ok());
    }

    #[test]
    fn invalid_config_aggregates_all_problems() {
        let tmp = TempDir::new().unwrap();
        let mut i = inputs(&tmp);
        i.jobs = schedule::parse(&format!("61 * * * * echo {SECRET}\n"))
            .map_err(|e| e.context("parse crontab"));
        fs::set_permissions(i.hc.as_ref().unwrap(), fs::Permissions::from_mode(0o644)).unwrap();
        i.cwd = tmp.path().join("missing");
        let blocker = tmp.path().join("file");
        fs::write(&blocker, "").unwrap();
        i.state_dir = blocker.join("state");
        let findings = config_findings(&i, now());
        let errs = errors(&findings);
        assert_eq!(errs.len(), 4, "{errs:?}");
        assert!(errs[0].contains("line 1") && errs[0].contains("minute field"));
        assert!(!render(&findings, false).contains(SECRET));
        let message = format!("{:#}", checked(&i, now()).err().unwrap());
        assert!(
            message.contains("4 problem(s)") && message.contains("next:"),
            "{message}"
        );
    }

    #[test]
    fn read_only_ancestor_is_rejected_without_writing() {
        let tmp = TempDir::new().unwrap();
        let locked = tmp.path().join("locked");
        fs::create_dir(&locked).unwrap();
        fs::set_permissions(&locked, fs::Permissions::from_mode(0o555)).unwrap();
        let finding = writable_dir("state directory", &locked.join("a/b"));
        fs::set_permissions(&locked, fs::Permissions::from_mode(0o755)).unwrap();
        assert_eq!(finding.level, Level::Error);
        assert!(finding.message.contains("not writable"));
        assert!(!locked.join("a").exists());
        assert_eq!(writable_dir("x", Path::new("rel")).level, Level::Error);
    }

    #[test]
    fn missing_settings_file_uses_defaults_and_empty_crontab_warns() {
        let tmp = TempDir::new().unwrap();
        let mut i = inputs(&tmp);
        assert_eq!(settings_file(&i.config_path).level, Level::Ok);
        i.jobs = Ok(Vec::new());
        let findings = crontab(&i, now());
        assert_eq!(findings[0].level, Level::Warning);
        i.jobs = schedule::parse("0 0 30 2 * true\n");
        let findings = crontab(&i, now());
        assert!(
            findings
                .iter()
                .any(|f| f.level == Level::Warning && f.message.contains("no upcoming occurrence"))
        );
    }

    #[test]
    fn service_env_problems_name_variables_only() {
        let home = Path::new("/Users/me");
        let mut e = env(home);
        e.insert("PATH".into(), "bin:/usr/bin".into());
        e.insert("HC_TERMINAL_ID".into(), "t9".into());
        e.insert("HC_SOCKET".into(), "relative.sock".into());
        let core = BTreeMap::from([("HC_SESSION".into(), OsString::from(SECRET))]);
        let findings = service_env(&e, Path::new("/elsewhere"), &core);
        let errs = errors(&findings);
        assert_eq!(errs.len(), 5, "{errs:?}");
        assert!(errs.iter().any(|m| m.contains("HC_SESSION")));
        let text = render(&findings, false);
        assert!(!text.contains(SECRET) && !text.contains("t9"), "{text}");
        assert!(errors(&service_env(&env(home), home, &BTreeMap::new())).is_empty());
    }

    #[test]
    fn startup_states_map_to_levels() {
        let p = Path::new("/p.plist");
        let level = |s| startup_finding(s, p).level;
        assert_eq!(level(Startup::Enabled), Level::Ok);
        assert_eq!(level(Startup::Missing), Level::Error);
        assert_eq!(level(Startup::Disabled), Level::Error);
        assert_eq!(level(Startup::Unverifiable), Level::Error);
        assert_eq!(level(Startup::Invalid), Level::Error);
    }

    #[test]
    fn runtime_is_separate_from_startup() {
        let log = Path::new("/log");
        let level = |r, s| runtime_finding(r, s, log).level;
        assert_eq!(level(Runtime::Running, Startup::Disabled), Level::Ok);
        assert_eq!(level(Runtime::NoGui, Startup::Enabled), Level::Ok);
        assert_eq!(level(Runtime::Stopped, Startup::Enabled), Level::Warning);
        assert_eq!(level(Runtime::Stopped, Startup::Missing), Level::Ok);
        assert_eq!(level(Runtime::Failed, Startup::Enabled), Level::Error);
        assert_eq!(
            level(Runtime::Unverifiable, Startup::Enabled),
            Level::Warning
        );
    }

    #[test]
    fn socket_resolution_follows_core_order() {
        let e = |pairs: &[(&str, &str)]| -> BTreeMap<String, OsString> {
            pairs
                .iter()
                .map(|(k, v)| ((*k).into(), (*v).into()))
                .collect()
        };
        let home = [("HOME", "/h")];
        let run = Some(PathBuf::from("/run/user/501"));
        let resolve = |env, config, run| resolve_socket(&env, config, run);
        assert_eq!(
            resolve(e(&home), None, None),
            Ok("/h/.local/state/herdr-core/default/default.sock".into())
        );
        assert_eq!(
            resolve(
                e(&[
                    ("HOME", "/h"),
                    ("HC_SESSION", " w "),
                    ("XDG_STATE_HOME", "/s")
                ]),
                None,
                None
            ),
            Ok("/s/herdr-core/w/w.sock".into())
        );
        assert_eq!(
            resolve(e(&home), None, run.clone()),
            Ok("/run/user/501/herdr-core/default.sock".into())
        );
        assert_eq!(
            resolve(
                e(&[("HOME", "/h"), ("XDG_RUNTIME_DIR", "/r")]),
                None,
                run.clone()
            ),
            Ok("/r/herdr-core/default.sock".into())
        );
        let config = "# c\nsocket = \"/c.sock\" # x\n[other]\nsocket = 'no'\n";
        assert_eq!(
            resolve(e(&home), Some(config), run.clone()),
            Ok("/c.sock".into())
        );
        assert_eq!(
            resolve(e(&[("HC_SOCKET", "/x.sock")]), Some(config), run),
            Ok("/x.sock".into())
        );
        assert!(resolve(e(&home), Some("socket = \"~/s\""), None).is_err());
        assert!(resolve(e(&home), Some("socket = "), None).is_err());
        assert_eq!(
            resolve(
                e(&[("HOME", "/h"), ("XDG_CONFIG_HOME", "/x")]),
                Some("[t]\nsocket='/y'"),
                None
            ),
            Ok("/h/.local/state/herdr-core/default/default.sock".into())
        );
        assert!(resolve(BTreeMap::new(), None, None).is_err());
        assert_eq!(
            core_config_path(&e(&[("HOME", "/h")])),
            Some("/h/.config/herdr-core/config.toml".into())
        );
    }

    fn fake_core(sock: &Path, reply: &'static str) -> std::thread::JoinHandle<String> {
        let listener = UnixListener::bind(sock).unwrap();
        std::thread::spawn(move || {
            let (stream, _) = listener.accept().unwrap();
            let mut request = String::new();
            BufReader::new(&stream).read_line(&mut request).unwrap();
            (&stream).write_all(reply.as_bytes()).unwrap();
            request
        })
    }

    #[test]
    fn probe_asks_status_and_never_starts_core() {
        let tmp = TempDir::new().unwrap();
        let with = |path: &Path| BTreeMap::from([(CORE_SOCKET_VAR.into(), path.into())]);
        assert!(matches!(
            probe_core(&BTreeMap::from([(
                CORE_SOCKET_VAR.into(),
                "relative.sock".into()
            )])),
            CoreProbe::Unavailable(_)
        ));
        let sock = tmp.path().join("c.sock");
        assert_eq!(probe_core(&with(&sock)), CoreProbe::Absent(sock.clone()));
        assert!(!sock.exists());

        let server = fake_core(
            &sock,
            "{\"jsonrpc\":\"2.0\",\"id\":1,\"result\":{\"core\":{\"id\":\"c\",\"version\":\"0.1.22\"}}}\n",
        );
        let probe = probe_core(&with(&sock));
        assert_eq!(server.join().unwrap().as_bytes(), STATUS_REQUEST);
        assert_eq!(
            probe,
            CoreProbe::Ready {
                socket: sock.clone(),
                version: Some("0.1.22".into())
            }
        );
        fs::remove_file(&sock).unwrap();

        let server = fake_core(&sock, "{\"error\":{\"code\":1}}\n");
        assert!(matches!(probe_core(&with(&sock)), CoreProbe::Failed(_, m) if m.contains("error")));
        server.join().unwrap();
        fs::remove_file(&sock).unwrap();

        let server = fake_core(&sock, "{\"result\"");
        assert!(
            matches!(probe_core(&with(&sock)), CoreProbe::Failed(_, m) if m.contains("no complete"))
        );
        server.join().unwrap();
        fs::remove_file(&sock).unwrap();

        let listener = UnixListener::bind(&sock).unwrap();
        drop(listener);
        // Under parallel `cargo test`, another thread's in-flight `fork`→`exec` can briefly
        // hold an `O_CLOEXEC` duplicate of the listening socket FD until `exec` completes.
        let deadline = std::time::Instant::now() + Duration::from_millis(500);
        let refused = loop {
            let probe = probe_core(&with(&sock));
            if probe == CoreProbe::Refused(sock.clone()) || std::time::Instant::now() >= deadline {
                break probe;
            }
            std::thread::sleep(Duration::from_millis(5));
        };
        assert_eq!(refused, CoreProbe::Refused(sock.clone()));
        let file = tmp.path().join("f");
        fs::write(&file, "").unwrap();
        assert_eq!(probe_core(&with(&file)), CoreProbe::NotSocket(file));
    }

    #[test]
    fn core_down_is_error_only_when_scheduler_runs() {
        let p = || CoreProbe::Absent("/s".into());
        assert_eq!(core_finding(p(), Runtime::Running).level, Level::Error);
        assert_eq!(core_finding(p(), Runtime::NoGui).level, Level::Warning);
        let unavailable = CoreProbe::Unavailable("x".into());
        assert_eq!(
            core_finding(unavailable, Runtime::Running).level,
            Level::Warning
        );
        assert_eq!(
            core_finding(CoreProbe::Denied("/s".into()), Runtime::Stopped).level,
            Level::Error
        );
    }

    #[test]
    fn running_scheduler_reports_the_next_run() {
        let tmp = TempDir::new().unwrap();
        let i = inputs(&tmp);
        let report = |runtime| {
            let findings = diagnose(
                &i,
                now(),
                |_| inspection(Startup::Enabled, runtime),
                |_| CoreProbe::Ready {
                    socket: "/s".into(),
                    version: None,
                },
            );
            render(&findings, false)
        };
        let text = report(Runtime::Running);
        assert!(
            text.contains("next run due 2023-11-14T17:15:00-05:00 (crontab line 1)")
                && text.contains("herdr-cron history"),
            "{text}"
        );
        assert!(!report(Runtime::NoGui).contains("next run due"));
    }

    #[test]
    fn build_output_executable_warns_without_blocking_preflight() {
        let tmp = TempDir::new().unwrap();
        let mut i = inputs(&tmp);
        let target = tmp.path().join("target");
        let program = target.join("debug/herdr-cron");
        fs::create_dir_all(program.parent().unwrap()).unwrap();
        fs::copy(&i.program, &program).unwrap();
        fs::write(
            target.join("CACHEDIR.TAG"),
            "Signature: 8a477f597d28d172789f06886806bc55\n",
        )
        .unwrap();
        i.program = program;
        let findings = config_findings(&i, now());
        assert!(
            findings
                .iter()
                .any(|f| f.level == Level::Warning && f.message.contains("build output")),
            "{findings:?}"
        );
        assert!(checked(&i, now()).is_ok());
    }

    #[test]
    fn diagnose_uses_injected_inspection_and_probe() {
        let tmp = TempDir::new().unwrap();
        let i = inputs(&tmp);
        let findings = diagnose(
            &i,
            now(),
            |spec| {
                assert_eq!(spec.program, i.program);
                inspection(Startup::Enabled, Runtime::Failed)
            },
            |_| CoreProbe::Ready {
                socket: "/s".into(),
                version: None,
            },
        );
        assert_eq!(errors(&findings), vec!["scheduler failed"]);
        let text = render(&findings, false);
        let (main, problems) = text.split_once("\nErrors").unwrap();
        assert!(
            main.contains("Next login") && main.contains("plist ok"),
            "{text}"
        );
        assert!(problems.contains("supervisor.log"), "{text}");

        let mut broken = inputs(&tmp);
        broken.hc = Err(anyhow::anyhow!("hc not on PATH"));
        broken.service_env = None;
        let findings = diagnose(
            &broken,
            now(),
            |_| unreachable!("no spec without hc"),
            |_| unreachable!(),
        );
        assert_eq!(count(&findings, Level::Error), 2);
        assert!(checked(&broken, now()).is_err());
    }
}
