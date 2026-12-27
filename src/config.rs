//! Shared settings for `serve`, `check`, `history`, `doctor` and the installer.
//!
//! Precedence: CLI overrides > config file > environment > defaults.
//! Loading only reads the environment and the optional config file. It never
//! creates files or directories, reads the crontab, or looks for `hc`.

use anyhow::{Context, Result, anyhow, ensure};
use chrono_tz::Tz;
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    env,
    ffi::{OsStr, OsString},
    fs,
    io::{self, Write as _},
    ops::Range,
    os::unix::fs::PermissionsExt,
    path::{Component, Path, PathBuf},
};

/// Parses crontab bytes. Errors name `path`.
pub fn parse_crontab(path: &Path, contents: &[u8]) -> Result<Vec<crate::schedule::Job>> {
    std::str::from_utf8(contents)
        .context("not UTF-8")
        .and_then(crate::schedule::parse)
        .with_context(|| format!("parse {}", path.display()))
}

const APP: &str = "herdr-cron";
const CONFIG_FILE: &str = "config.toml";
const CRONTAB_FILE: &str = "crontab";
const DEFAULT_HC: &str = "hc";
const STARTER_CONFIG: &str = r#"# herdr-cron settings. Relative paths are resolved from this directory.
crontab = "crontab"

# Uncomment to set a fixed timezone.
# timezone = "America/New_York"
"#;
const STARTER_CRONTAB: &str = "*/5 * * * * echo \"Hello world\"\n";
/// launchd's own default `PATH`; the service gets this plus the `hc` directory.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
const BASE_PATH: [&str; 4] = ["/usr/bin", "/bin", "/usr/sbin", "/sbin"];
/// hc 0.1.22 locates its Core under these; the service must see the same ones
/// to reach the same Core.
const XDG_KEYS: [&str; 3] = ["XDG_CONFIG_HOME", "XDG_STATE_HOME", "XDG_RUNTIME_DIR"];
const CORE_KEYS: [&str; 2] = ["HC_SESSION", "HC_SOCKET"];
const ENV_KEYS: [&str; 4] = ["HOME", "TZ", "PATH", "HERDR_CRON_HC"];

/// Values given on the command line. Relative paths are relative to the
/// current directory.
#[derive(Clone, Debug, Default)]
pub struct Overrides {
    pub crontab: Option<PathBuf>,
    pub cwd: Option<PathBuf>,
    pub state_dir: Option<PathBuf>,
    pub timezone: Option<Tz>,
}

const DEFAULT_HISTORY_KEEP_PER_JOB: u32 = 200;
const DEFAULT_HISTORY_MAX_DAYS: u32 = 30;
const DEFAULT_LOG_MAX_BYTES: u64 = 5 * 1024 * 1024;
const MIN_LOG_MAX_BYTES: u64 = 4 * 1024;
const DEFAULT_LOG_BACKUPS: u32 = 3;
const MAX_LOG_BACKUPS: u32 = 20;

/// Retention policy for completed runs in `runs.sqlite3`. Zero disables a limit.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
pub struct HistoryRetention {
    pub keep_per_job: u32,
    pub max_days: u32,
}

impl Default for HistoryRetention {
    fn default() -> Self {
        Self {
            keep_per_job: DEFAULT_HISTORY_KEEP_PER_JOB,
            max_days: DEFAULT_HISTORY_MAX_DAYS,
        }
    }
}

/// Size-based rotation settings for `serve --log-file`.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct LogRotation {
    pub max_bytes: u64,
    pub backups: u32,
}

impl Default for LogRotation {
    fn default() -> Self {
        Self {
            max_bytes: DEFAULT_LOG_MAX_BYTES,
            backups: DEFAULT_LOG_BACKUPS,
        }
    }
}

/// Default lifecycle for `herdr-cron fresh`: wait and clean up, or leave the agent open.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum FreshMode {
    Open,
    #[default]
    Wait,
}

impl FreshMode {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Open => "open",
            Self::Wait => "wait",
        }
    }
}

/// Effective settings. All paths are absolute; none are checked for existence.
#[derive(Clone, Debug)]
pub struct Settings {
    #[cfg_attr(not(target_os = "macos"), allow(dead_code))]
    pub home: PathBuf,
    pub config_path: PathBuf,
    pub crontab: PathBuf,
    pub state_dir: PathBuf,
    pub cwd: PathBuf,
    pub timezone: Tz,
    /// Effective `HC_SESSION` and `HC_SOCKET`, when set.
    pub core_env: BTreeMap<String, OsString>,
    /// Default lifecycle for `herdr-cron fresh`.
    pub fresh_mode: FreshMode,
    /// Friendly space names mapped to Herdr space IDs (`sp...`).
    pub spaces: BTreeMap<String, String>,
    /// Automatic run history retention policy.
    pub retention: HistoryRetention,
    /// Optional rotating log file for `serve`.
    pub log_file: Option<PathBuf>,
    /// Rotation limits for `log_file`.
    pub log_rotation: LogRotation,
    #[cfg_attr(not(target_os = "macos"), allow(dead_code))]
    timezone_source: Source,
    hc: Program,
    search_path: Option<OsString>,
    #[cfg_attr(not(target_os = "macos"), allow(dead_code))]
    xdg: BTreeMap<String, OsString>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Source {
    Cli,
    File,
    Env,
    System,
}

/// How to find `hc`: an absolute path, or a bare name looked up on `PATH`.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Program {
    Path(PathBuf),
    Name(OsString),
}

/// The process environment, captured once so resolution is a pure function.
#[derive(Clone, Debug, Default)]
struct Environment {
    cwd: Option<PathBuf>,
    vars: BTreeMap<String, OsString>,
    system_timezone: Option<String>,
}

impl Environment {
    fn capture() -> Self {
        let vars = ENV_KEYS
            .iter()
            .chain(&XDG_KEYS)
            .chain(&CORE_KEYS)
            .filter_map(|key| env::var_os(key).map(|value| (key.to_string(), value)))
            .collect();
        Self {
            cwd: env::current_dir().ok(),
            vars,
            system_timezone: iana_time_zone::get_timezone().ok(),
        }
    }

    /// A non-empty variable.
    fn var(&self, key: &str) -> Option<&OsStr> {
        self.vars
            .get(key)
            .map(OsString::as_os_str)
            .filter(|value| !value.is_empty())
    }

    /// An absolute path variable; relative values are ignored, as XDG requires.
    fn absolute(&self, key: &str) -> Option<PathBuf> {
        self.var(key)
            .map(PathBuf::from)
            .filter(|path| path.is_absolute())
    }

    fn cwd(&self) -> Result<&Path> {
        self.cwd
            .as_deref()
            .context("current directory is unavailable; use absolute paths")
    }

    /// `path` made absolute against the current directory.
    fn absolute_from_cwd(&self, path: PathBuf) -> Result<PathBuf> {
        if path.is_absolute() {
            Ok(path)
        } else {
            Ok(self.cwd()?.join(path))
        }
    }
}

/// The config file after parsing: paths absolute, timezone known.
#[derive(Debug, Default, PartialEq)]
struct FileSettings {
    crontab: Option<PathBuf>,
    cwd: Option<PathBuf>,
    state_dir: Option<PathBuf>,
    timezone: Option<Tz>,
    hc: Option<Program>,
    hc_session: Option<String>,
    hc_socket: Option<PathBuf>,
    fresh_mode: Option<FreshMode>,
    spaces: BTreeMap<String, String>,
    history_keep_per_job: Option<u32>,
    history_max_days: Option<u32>,
    log_file: Option<PathBuf>,
    log_max_bytes: Option<u64>,
    log_backups: Option<u32>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawFile {
    crontab: Option<toml::Spanned<PathBuf>>,
    cwd: Option<toml::Spanned<PathBuf>>,
    state_dir: Option<toml::Spanned<PathBuf>>,
    timezone: Option<toml::Spanned<String>>,
    hc: Option<toml::Spanned<PathBuf>>,
    hc_session: Option<toml::Spanned<String>>,
    hc_socket: Option<toml::Spanned<PathBuf>>,
    fresh_mode: Option<toml::Spanned<String>>,
    spaces: Option<BTreeMap<String, toml::Spanned<String>>>,
    history_keep_per_job: Option<toml::Spanned<u32>>,
    history_max_days: Option<toml::Spanned<u32>>,
    log_file: Option<toml::Spanned<PathBuf>>,
    log_max_bytes: Option<toml::Spanned<u64>>,
    log_backups: Option<toml::Spanned<u32>>,
}

impl Settings {
    pub fn load(overrides: Overrides) -> Result<Self> {
        resolve(overrides, &Environment::capture())
    }

    /// Read and parse the crontab.
    pub fn jobs(&self) -> Result<Vec<crate::schedule::Job>> {
        let path = &self.crontab;
        let contents = fs::read(path).with_context(|| format!("read {}", path.display()))?;
        parse_crontab(path, &contents)
    }

    /// Absolute path of the `hc` executable. Symlinks are kept, so the path
    /// stays valid when `hc` updates itself.
    pub fn hc_executable(&self) -> Result<PathBuf> {
        match &self.hc {
            Program::Path(path) => {
                ensure!(
                    is_executable(path),
                    "hc is not an executable file: {}",
                    path.display()
                );
                Ok(path.clone())
            }
            Program::Name(name) => search(name, self.search_path.as_deref()).with_context(|| {
                format!(
                    "{} not found on PATH; set hc in {}",
                    Path::new(name).display(),
                    self.config_path.display()
                )
            }),
        }
    }

    /// The whole environment for the login service. Nothing else from the
    /// installing shell is passed on.
    #[cfg_attr(not(target_os = "macos"), allow(dead_code))]
    pub fn service_env(&self, hc: &Path) -> BTreeMap<String, OsString> {
        let mut vars: BTreeMap<String, OsString> = self.xdg.clone();
        vars.extend(self.core_env.clone());
        vars.insert("HOME".into(), self.home.clone().into_os_string());
        vars.insert("HERDR_CRON_HC".into(), hc.as_os_str().to_owned());
        vars.insert("PATH".into(), service_path(hc));
        if matches!(self.timezone_source, Source::Cli | Source::Env) {
            vars.insert("TZ".into(), self.timezone.name().into());
        }
        vars
    }
}

/// Run history directory and retention policy for `history` / `history prune`.
/// Needs no timezone, `hc`, or crontab.
pub fn history_retention(
    explicit_state_dir: Option<PathBuf>,
) -> Result<(PathBuf, HistoryRetention)> {
    let environment = Environment::capture();
    if let Some(path) = explicit_state_dir {
        return Ok((
            environment.absolute_from_cwd(path)?,
            HistoryRetention::default(),
        ));
    }
    let home = home(&environment)?;
    let file = read_file(&config_path(&environment, &home))?;
    let dir = file
        .state_dir
        .unwrap_or_else(|| default_state_dir(&environment, &home));
    let retention = HistoryRetention {
        keep_per_job: file
            .history_keep_per_job
            .unwrap_or(DEFAULT_HISTORY_KEEP_PER_JOB),
        max_days: file.history_max_days.unwrap_or(DEFAULT_HISTORY_MAX_DAYS),
    };
    Ok((dir, retention))
}

/// Run history directory for `history`: `explicit` (relative to the current
/// directory) without reading the config file, else the same `state_dir` the
/// scheduler uses. Needs no timezone, `hc`, or crontab.
pub fn history_state_dir(explicit: Option<PathBuf>) -> Result<PathBuf> {
    history_dir(explicit, &Environment::capture())
}

fn history_dir(explicit: Option<PathBuf>, environment: &Environment) -> Result<PathBuf> {
    if let Some(path) = explicit {
        return environment.absolute_from_cwd(path);
    }
    let home = home(environment)?;
    let file = read_file(&config_path(environment, &home))?;
    Ok(file
        .state_dir
        .unwrap_or_else(|| default_state_dir(environment, &home)))
}

fn home(environment: &Environment) -> Result<PathBuf> {
    environment
        .absolute("HOME")
        .context("HOME must name an absolute path")
}

fn config_path(environment: &Environment, home: &Path) -> PathBuf {
    environment
        .absolute("XDG_CONFIG_HOME")
        .unwrap_or_else(|| home.join(".config"))
        .join(APP)
        .join(CONFIG_FILE)
}

pub enum Init {
    Created { config: PathBuf, crontab: PathBuf },
    Existing(PathBuf),
}

pub fn init() -> Result<Init> {
    let environment = Environment::capture();
    let config = config_path(&environment, &home(&environment)?);
    let dir = config.parent().context("config path has no parent")?;
    let crontab = dir.join(CRONTAB_FILE);
    for path in [&config, &crontab] {
        match path.symlink_metadata() {
            Ok(_) => return Ok(Init::Existing(path.clone())),
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(error).with_context(|| format!("inspect {}", path.display())),
        }
    }
    fs::create_dir_all(dir).with_context(|| format!("create {}", dir.display()))?;

    // Create exclusively so concurrent init calls can't overwrite either file.
    let mut settings = match fs::File::create_new(&config) {
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
            return Ok(Init::Existing(config));
        }
        result => result.with_context(|| format!("create {}", config.display()))?,
    };
    settings
        .write_all(STARTER_CONFIG.as_bytes())
        .with_context(|| format!("write {}", config.display()))?;
    let mut schedule =
        fs::File::create_new(&crontab).with_context(|| format!("create {}", crontab.display()))?;
    schedule
        .write_all(STARTER_CRONTAB.as_bytes())
        .with_context(|| format!("write {}", crontab.display()))?;
    Ok(Init::Created { config, crontab })
}

fn default_state_dir(environment: &Environment, home: &Path) -> PathBuf {
    environment
        .absolute("XDG_STATE_HOME")
        .unwrap_or_else(|| home.join(".local/state"))
        .join(APP)
}

fn resolve(overrides: Overrides, environment: &Environment) -> Result<Settings> {
    let home = home(environment)?;
    let config_path = config_path(environment, &home);
    let config_dir = config_path.parent().unwrap_or(&home).to_path_buf();
    let file = read_file(&config_path)?;

    let crontab = match overrides.crontab {
        Some(path) => environment.absolute_from_cwd(path)?,
        None => file
            .crontab
            .unwrap_or_else(|| config_dir.join(CRONTAB_FILE)),
    };
    let cwd = match overrides.cwd {
        Some(path) => environment.absolute_from_cwd(path)?,
        None => file.cwd.unwrap_or_else(|| home.clone()),
    };
    let state_dir = match overrides.state_dir {
        Some(path) => environment.absolute_from_cwd(path)?,
        None => file
            .state_dir
            .unwrap_or_else(|| default_state_dir(environment, &home)),
    };
    let (timezone, timezone_source) = match (overrides.timezone, file.timezone) {
        (Some(zone), _) => (zone, Source::Cli),
        (None, Some(zone)) => (zone, Source::File),
        (None, None) => env_timezone(environment)?,
    };
    let hc = match file.hc {
        Some(program) => program,
        None => match environment.var("HERDR_CRON_HC") {
            Some(value) if value.as_encoded_bytes().contains(&b'/') => {
                Program::Path(environment.absolute_from_cwd(value.into())?)
            }
            Some(value) => Program::Name(value.to_owned()),
            None => Program::Name(DEFAULT_HC.into()),
        },
    };

    let mut core_env = BTreeMap::new();
    let session = match file.hc_session {
        Some(session) => Some(session),
        None => environment
            .var("HC_SESSION")
            .map(|value| {
                let value = value.to_str().context("HC_SESSION must be UTF-8")?;
                session_name(value).context("invalid HC_SESSION")
            })
            .transpose()?,
    };
    if let Some(session) = session {
        core_env.insert("HC_SESSION".to_string(), session.into());
    }
    let socket = match file.hc_socket {
        Some(path) => Some(path),
        None => environment
            .var("HC_SOCKET")
            .map(|value| environment.absolute_from_cwd(value.into()))
            .transpose()?,
    };
    if let Some(socket) = socket {
        core_env.insert("HC_SOCKET".to_string(), socket.into_os_string());
    }

    let xdg = XDG_KEYS
        .iter()
        .filter_map(|key| {
            environment
                .absolute(key)
                .map(|path| (key.to_string(), path.into_os_string()))
        })
        .collect();

    Ok(Settings {
        home,
        config_path,
        crontab,
        state_dir,
        cwd,
        timezone,
        core_env,
        fresh_mode: file.fresh_mode.unwrap_or_default(),
        spaces: file.spaces,
        retention: HistoryRetention {
            keep_per_job: file
                .history_keep_per_job
                .unwrap_or(DEFAULT_HISTORY_KEEP_PER_JOB),
            max_days: file.history_max_days.unwrap_or(DEFAULT_HISTORY_MAX_DAYS),
        },
        log_file: file.log_file,
        log_rotation: LogRotation {
            max_bytes: file.log_max_bytes.unwrap_or(DEFAULT_LOG_MAX_BYTES),
            backups: file.log_backups.unwrap_or(DEFAULT_LOG_BACKUPS),
        },
        timezone_source,
        hc,
        search_path: environment.var("PATH").map(OsStr::to_owned),
        xdg,
    })
}

/// A missing file means no settings; anything else unreadable is an error.
fn read_file(path: &Path) -> Result<FileSettings> {
    match fs::read_to_string(path) {
        Ok(contents) => parse_file(&contents, path),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(FileSettings::default()),
        Err(error) => Err(error).with_context(|| format!("read {}", path.display())),
    }
}

fn parse_file(contents: &str, path: &Path) -> Result<FileSettings> {
    let raw: RawFile = toml::from_str(contents).map_err(|error| {
        // Do not print TOML source lines or literal values in diagnostics.
        let line = error.span().map_or(1, |span| line_of(contents, span.start));
        let message = error.message();
        let message = if message.starts_with("unknown field ") {
            "unknown setting (see the README for supported keys)"
        } else {
            "invalid TOML syntax or setting type"
        };
        anyhow!("{}:{line}: {message}", path.display())
    })?;
    let dir = path.parent().unwrap_or(Path::new("/"));
    let located = |span: Range<usize>, message: String| {
        anyhow!(
            "{}:{}: {message}",
            path.display(),
            line_of(contents, span.start)
        )
    };
    let path_value = |key: &str, value: Option<toml::Spanned<PathBuf>>| {
        value
            .map(|spanned| {
                let span = spanned.span();
                let value = spanned.into_inner();
                if value.as_os_str().is_empty() {
                    return Err(located(span, format!("{key} must not be empty")));
                }
                if value.components().next() == Some(Component::Normal(OsStr::new("~")))
                    || value.as_os_str().as_encoded_bytes().starts_with(b"~")
                {
                    return Err(located(
                        span,
                        format!(
                            "{key}: ~ is not expanded; use an absolute path or one relative to {}",
                            dir.display()
                        ),
                    ));
                }
                Ok(dir.join(value))
            })
            .transpose()
    };
    let timezone = raw
        .timezone
        .map(|spanned| {
            let span = spanned.span();
            let name = spanned.into_inner();
            name.parse::<Tz>()
                .map_err(|_| located(span, format!("unknown IANA timezone {name:?}")))
        })
        .transpose()?;
    let hc_session = raw
        .hc_session
        .map(|spanned| {
            let span = spanned.span();
            session_name(spanned.get_ref())
                .map_err(|error| located(span, format!("invalid hc_session: {error}")))
        })
        .transpose()?;
    // A bare name is looked up on PATH like a shell would; anything with a
    // slash is a path relative to the config directory.
    let hc = match raw.hc {
        Some(spanned)
            if !spanned
                .get_ref()
                .as_os_str()
                .as_encoded_bytes()
                .contains(&b'/') =>
        {
            let name = spanned.get_ref().as_os_str().to_owned();
            path_value("hc", Some(spanned))?;
            Some(Program::Name(name))
        }
        other => path_value("hc", other)?.map(Program::Path),
    };
    let fresh_mode = raw
        .fresh_mode
        .map(|spanned| {
            let span = spanned.span();
            match spanned.into_inner().trim() {
                "open" => Ok(FreshMode::Open),
                "wait" => Ok(FreshMode::Wait),
                _ => Err(located(
                    span,
                    "fresh_mode must be \"open\" or \"wait\"".to_owned(),
                )),
            }
        })
        .transpose()?;
    let mut spaces = BTreeMap::new();
    if let Some(raw_spaces) = raw.spaces {
        for (name, spanned) in raw_spaces {
            let span = spanned.span();
            let key = name.trim();
            if key.is_empty() {
                return Err(located(span, "space name must not be empty".to_owned()));
            }
            let id = spanned.into_inner();
            let id = id.trim();
            if !crate::space::is_space_id(id) {
                return Err(located(
                    span,
                    format!("spaces.{key} must be a Herdr space ID starting with `sp`"),
                ));
            }
            spaces.insert(key.to_owned(), id.to_owned());
        }
    }
    let log_max_bytes = raw
        .log_max_bytes
        .map(|spanned| {
            let span = spanned.span();
            let value = spanned.into_inner();
            if value < MIN_LOG_MAX_BYTES {
                return Err(located(
                    span,
                    format!("log_max_bytes must be at least {MIN_LOG_MAX_BYTES}"),
                ));
            }
            Ok(value)
        })
        .transpose()?;
    let log_backups = raw
        .log_backups
        .map(|spanned| {
            let span = spanned.span();
            let value = spanned.into_inner();
            if value > MAX_LOG_BACKUPS {
                return Err(located(
                    span,
                    format!("log_backups must be at most {MAX_LOG_BACKUPS}"),
                ));
            }
            Ok(value)
        })
        .transpose()?;
    Ok(FileSettings {
        crontab: path_value("crontab", raw.crontab)?,
        cwd: path_value("cwd", raw.cwd)?,
        state_dir: path_value("state_dir", raw.state_dir)?,
        timezone,
        hc,
        hc_session,
        hc_socket: path_value("hc_socket", raw.hc_socket)?,
        fresh_mode,
        spaces,
        history_keep_per_job: raw.history_keep_per_job.map(toml::Spanned::into_inner),
        history_max_days: raw.history_max_days.map(toml::Spanned::into_inner),
        log_file: path_value("log_file", raw.log_file)?,
        log_max_bytes,
        log_backups,
    })
}

fn session_name(value: &str) -> Result<String> {
    let name = value.trim();
    ensure!(
        !name.is_empty()
            && !matches!(name, "." | "..")
            && !name
                .chars()
                .any(|c| c.is_control() || r#"/\:*?"<>|"#.contains(c)),
        "use a nonempty session name without path separators or reserved characters"
    );
    Ok(name.to_owned())
}

fn line_of(contents: &str, offset: usize) -> usize {
    contents
        .as_bytes()
        .iter()
        .take(offset)
        .filter(|&&byte| byte == b'\n')
        .count()
        + 1
}

/// `TZ` (with an optional leading `:`), else the system timezone.
fn env_timezone(environment: &Environment) -> Result<(Tz, Source)> {
    if let Some(value) = environment.var("TZ") {
        let value = value.to_string_lossy();
        let name = value.strip_prefix(':').unwrap_or(&value);
        let zone = name.parse().map_err(|_| {
            anyhow!("TZ={value:?} is not an IANA timezone; set timezone or pass --timezone")
        })?;
        return Ok((zone, Source::Env));
    }
    let name = environment
        .system_timezone
        .as_deref()
        .context("cannot detect system timezone; set timezone or pass --timezone")?;
    let zone = name.parse().map_err(|_| {
        anyhow!("system timezone {name:?} is not an IANA timezone; set timezone or pass --timezone")
    })?;
    Ok((zone, Source::System))
}

fn is_executable(path: &Path) -> bool {
    fs::metadata(path).is_ok_and(|meta| meta.is_file() && meta.permissions().mode() & 0o111 != 0)
}

/// First executable `name` in the absolute entries of `path_var`.
fn search(name: &OsStr, path_var: Option<&OsStr>) -> Option<PathBuf> {
    env::split_paths(path_var?)
        .filter(|dir| dir.is_absolute())
        .map(|dir| dir.join(name))
        .find(|candidate| is_executable(candidate))
}

/// `hc`'s directory, then launchd's default `PATH`.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
fn service_path(hc: &Path) -> OsString {
    let hc_dir = hc.parent().filter(|dir| dir.is_absolute());
    let base = BASE_PATH.iter().map(PathBuf::from);
    let dirs: Vec<PathBuf> = hc_dir
        .map(Path::to_path_buf)
        .into_iter()
        .chain(base.filter(|dir| Some(dir.as_path()) != hc_dir))
        .collect();
    env::join_paths(dirs).unwrap_or_else(|_| BASE_PATH.join(":").into())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn environment(home: &Path, vars: &[(&str, &str)]) -> Environment {
        let mut all: BTreeMap<String, OsString> = vars
            .iter()
            .map(|(key, value)| (key.to_string(), OsString::from(value)))
            .collect();
        all.insert("HOME".into(), home.into());
        Environment {
            cwd: Some(PathBuf::from("/work")),
            vars: all,
            system_timezone: Some("Asia/Tokyo".into()),
        }
    }

    fn write_config(home: &Path, contents: &str) -> PathBuf {
        let dir = home.join(".config/herdr-cron");
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("config.toml");
        fs::write(&path, contents).unwrap();
        path
    }

    fn executable(path: &Path) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, "#!/bin/sh\n").unwrap();
        fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
    }

    fn error(result: Result<Settings>) -> String {
        format!("{:#}", result.unwrap_err())
    }

    #[test]
    fn defaults_without_file_or_environment() {
        let home = tempfile::tempdir().unwrap();
        let home = home.path();
        let settings = resolve(Overrides::default(), &environment(home, &[])).unwrap();
        let config = home.join(".config/herdr-cron");
        assert_eq!(settings.home, home);
        assert_eq!(settings.config_path, config.join("config.toml"));
        assert_eq!(settings.crontab, config.join("crontab"));
        assert_eq!(settings.state_dir, home.join(".local/state/herdr-cron"));
        assert_eq!(settings.cwd, home);
        assert_eq!(settings.timezone, chrono_tz::Asia::Tokyo);
        assert_eq!(settings.timezone_source, Source::System);
        assert!(settings.core_env.is_empty());
        assert_eq!(settings.hc, Program::Name("hc".into()));
        // Loading creates nothing.
        assert!(!config.exists());
        assert!(!settings.state_dir.exists());
    }

    #[test]
    fn absolute_xdg_dirs_are_used_and_relative_ones_ignored() {
        let home = tempfile::tempdir().unwrap();
        let xdg = tempfile::tempdir().unwrap();
        let config_home = xdg.path().join("config");
        let vars = [
            ("XDG_CONFIG_HOME", config_home.to_str().unwrap()),
            ("XDG_STATE_HOME", "/state"),
            ("XDG_RUNTIME_DIR", "relative/run"),
        ];
        let settings = resolve(Overrides::default(), &environment(home.path(), &vars)).unwrap();
        assert_eq!(
            settings.config_path,
            config_home.join("herdr-cron/config.toml")
        );
        assert_eq!(settings.crontab, config_home.join("herdr-cron/crontab"));
        assert_eq!(settings.state_dir, Path::new("/state/herdr-cron"));
        assert!(!settings.xdg.contains_key("XDG_RUNTIME_DIR"));

        let relative = [("XDG_CONFIG_HOME", "rel"), ("XDG_STATE_HOME", "rel")];
        let settings = resolve(Overrides::default(), &environment(home.path(), &relative)).unwrap();
        assert_eq!(
            settings.crontab,
            home.path().join(".config/herdr-cron/crontab")
        );
        assert_eq!(
            settings.state_dir,
            home.path().join(".local/state/herdr-cron")
        );
    }

    #[test]
    fn file_paths_are_relative_to_config_dir() {
        let home = tempfile::tempdir().unwrap();
        let path = write_config(
            home.path(),
            r#"
crontab = "jobs/cron"
cwd = "/srv/work"
state_dir = "../state"
timezone = "Europe/Paris"
hc = "bin/hc"
hc_session = "work"
hc_socket = "core.sock"
"#,
        );
        let dir = path.parent().unwrap();
        let env = environment(
            home.path(),
            &[
                ("TZ", "America/New_York"),
                ("HC_SESSION", "shell"),
                ("HC_SOCKET", "/shell.sock"),
                ("HERDR_CRON_HC", "/env/hc"),
            ],
        );
        let settings = resolve(Overrides::default(), &env).unwrap();
        assert_eq!(settings.crontab, dir.join("jobs/cron"));
        assert_eq!(settings.cwd, Path::new("/srv/work"));
        assert_eq!(settings.state_dir, dir.join("../state"));
        assert_eq!(settings.timezone, chrono_tz::Europe::Paris);
        assert_eq!(settings.timezone_source, Source::File);
        assert_eq!(settings.hc, Program::Path(dir.join("bin/hc")));
        assert_eq!(
            settings.core_env,
            BTreeMap::from([
                ("HC_SESSION".into(), "work".into()),
                ("HC_SOCKET".into(), dir.join("core.sock").into()),
            ])
        );
    }

    #[test]
    fn cli_beats_file_and_is_relative_to_cwd() {
        let home = tempfile::tempdir().unwrap();
        write_config(
            home.path(),
            "crontab = \"/file/cron\"\ncwd = \"/file\"\nstate_dir = \"/file/state\"\ntimezone = \"Europe/Paris\"\n",
        );
        let overrides = Overrides {
            crontab: Some("cron".into()),
            cwd: Some("/abs".into()),
            state_dir: Some("state".into()),
            timezone: Some(chrono_tz::UTC),
        };
        let settings = resolve(overrides, &environment(home.path(), &[])).unwrap();
        assert_eq!(settings.crontab, Path::new("/work/cron"));
        assert_eq!(settings.cwd, Path::new("/abs"));
        assert_eq!(settings.state_dir, Path::new("/work/state"));
        assert_eq!(settings.timezone, chrono_tz::UTC);
        assert_eq!(settings.timezone_source, Source::Cli);
    }

    #[test]
    fn environment_fills_what_file_leaves_out() {
        let home = tempfile::tempdir().unwrap();
        let env = environment(
            home.path(),
            &[
                ("TZ", ":America/New_York"),
                ("HC_SESSION", "shell"),
                ("HC_SOCKET", "rel.sock"),
                ("HERDR_CRON_HC", "bin/hc"),
            ],
        );
        let settings = resolve(Overrides::default(), &env).unwrap();
        assert_eq!(settings.timezone, chrono_tz::America::New_York);
        assert_eq!(settings.timezone_source, Source::Env);
        assert_eq!(settings.hc, Program::Path("/work/bin/hc".into()));
        assert_eq!(settings.core_env["HC_SESSION"], "shell");
        assert_eq!(settings.core_env["HC_SOCKET"], "/work/rel.sock");

        let bare = environment(
            home.path(),
            &[("HERDR_CRON_HC", "hc-dev"), ("HC_SESSION", "")],
        );
        let settings = resolve(Overrides::default(), &bare).unwrap();
        assert_eq!(settings.hc, Program::Name("hc-dev".into()));
        assert!(settings.core_env.is_empty());
    }

    #[test]
    fn timezone_errors_name_their_source() {
        let home = tempfile::tempdir().unwrap();
        let bad_tz = environment(home.path(), &[("TZ", "EST5EDT,M3.2.0,M11.1.0")]);
        assert!(error(resolve(Overrides::default(), &bad_tz)).contains("TZ="));
        // An empty TZ falls back to the system zone.
        let empty = environment(home.path(), &[("TZ", "")]);
        let settings = resolve(Overrides::default(), &empty).unwrap();
        assert_eq!(settings.timezone_source, Source::System);
        let mut unknown = environment(home.path(), &[]);
        unknown.system_timezone = None;
        assert!(error(resolve(Overrides::default(), &unknown)).contains("--timezone"));
        // An explicit zone needs neither.
        let overrides = Overrides {
            timezone: Some(chrono_tz::UTC),
            ..Overrides::default()
        };
        assert!(resolve(overrides, &unknown).is_ok());
    }

    #[test]
    fn missing_or_relative_home_is_an_error() {
        let mut env = environment(Path::new("relative"), &[]);
        assert!(error(resolve(Overrides::default(), &env)).contains("HOME"));
        env.vars.remove("HOME");
        assert!(error(resolve(Overrides::default(), &env)).contains("HOME"));
    }

    #[test]
    fn malformed_files_report_file_and_line() {
        let home = tempfile::tempdir().unwrap();
        let env = environment(home.path(), &[]);
        for (contents, expected) in [
            (
                "crontab = \"x\"\nbogus = \"sensitive-marker\"\n",
                "config.toml:2: unknown setting",
            ),
            ("crontab = [\n", "config.toml:"),
            ("crontab = 5\n", "config.toml:1: invalid TOML"),
            (
                "\ntimezone = \"Mars/Base\"\n",
                "config.toml:2: unknown IANA timezone",
            ),
            (
                "cwd = \"~/code\"\n",
                "config.toml:1: cwd: ~ is not expanded",
            ),
            ("state_dir = \"\"\n", "state_dir must not be empty"),
            ("hc_session = \"\"\n", "invalid hc_session"),
            ("hc_session = \"../other\"\n", "invalid hc_session"),
        ] {
            let path = write_config(home.path(), contents);
            let message = error(resolve(Overrides::default(), &env));
            assert!(!message.contains("sensitive-marker"), "{message}");
            assert!(
                message.contains(&path.display().to_string()) && message.contains(expected),
                "{contents:?}: {message}"
            );
        }
    }

    #[test]
    fn unreadable_config_is_an_error() {
        let home = tempfile::tempdir().unwrap();
        fs::create_dir_all(home.path().join(".config/herdr-cron/config.toml")).unwrap();
        let message = error(resolve(
            Overrides::default(),
            &environment(home.path(), &[]),
        ));
        assert!(
            message.contains("read ") && message.contains("config.toml"),
            "{message}"
        );
    }

    #[test]
    fn hc_is_found_on_absolute_path_entries_only() {
        let home = tempfile::tempdir().unwrap();
        let bins = tempfile::tempdir().unwrap();
        let first = bins.path().join("a");
        let second = bins.path().join("b");
        fs::create_dir_all(&first).unwrap();
        fs::write(first.join("hc"), "not executable").unwrap();
        executable(&second.join("hc"));
        let path_var = format!("relative:{}:{}", first.display(), second.display());
        let env = environment(home.path(), &[("PATH", &path_var)]);
        let settings = resolve(Overrides::default(), &env).unwrap();
        assert_eq!(settings.hc_executable().unwrap(), second.join("hc"));

        let env = environment(home.path(), &[("PATH", "relative")]);
        let settings = resolve(Overrides::default(), &env).unwrap();
        let message = format!("{:#}", settings.hc_executable().unwrap_err());
        assert!(message.contains("hc not found on PATH"), "{message}");
    }

    #[test]
    fn hc_path_from_file_keeps_symlinks_and_must_be_executable() {
        let home = tempfile::tempdir().unwrap();
        let config = write_config(home.path(), "hc = \"bin/hc\"\n");
        let dir = config.parent().unwrap();
        let settings = resolve(Overrides::default(), &environment(home.path(), &[])).unwrap();
        assert!(settings.hc_executable().is_err());
        executable(&dir.join("real/hc"));
        fs::create_dir_all(dir.join("bin")).unwrap();
        std::os::unix::fs::symlink(dir.join("real/hc"), dir.join("bin/hc")).unwrap();
        assert_eq!(settings.hc_executable().unwrap(), dir.join("bin/hc"));

        // A bare name in the file is looked up on PATH.
        write_config(home.path(), "hc = \"hc-dev\"\n");
        executable(&dir.join("real/hc-dev"));
        let path_var = dir.join("real");
        let env = environment(home.path(), &[("PATH", path_var.to_str().unwrap())]);
        let settings = resolve(Overrides::default(), &env).unwrap();
        assert_eq!(settings.hc_executable().unwrap(), dir.join("real/hc-dev"));
    }

    #[test]
    fn service_env_is_minimal_and_reaches_the_same_core() {
        let home = tempfile::tempdir().unwrap();
        let home_path = home.path().to_str().unwrap();
        let env = environment(
            home.path(),
            &[
                ("PATH", "/opt/mise/shims:/usr/bin"),
                ("TZ", "Europe/Paris"),
                ("HC_SESSION", "work"),
                ("HC_SOCKET", "/run/core.sock"),
                ("XDG_DATA_HOME", "/data"),
                ("XDG_RUNTIME_DIR", "/runtime"),
                ("XDG_STATE_HOME", "relative"),
            ],
        );
        let settings = resolve(Overrides::default(), &env).unwrap();
        let hc = Path::new("/Users/me/.local/bin/hc");
        let expected: BTreeMap<String, OsString> = [
            ("HC_SESSION", "work"),
            ("HC_SOCKET", "/run/core.sock"),
            ("HERDR_CRON_HC", "/Users/me/.local/bin/hc"),
            ("HOME", home_path),
            ("PATH", "/Users/me/.local/bin:/usr/bin:/bin:/usr/sbin:/sbin"),
            ("TZ", "Europe/Paris"),
            ("XDG_RUNTIME_DIR", "/runtime"),
        ]
        .into_iter()
        .map(|(key, value)| (key.to_string(), OsString::from(value)))
        .collect();
        assert_eq!(settings.service_env(hc), expected);

        // hc already in a base directory is not repeated.
        let path = settings.service_env(Path::new("/usr/bin/hc"))["PATH"].clone();
        assert_eq!(path, "/usr/bin:/bin:/usr/sbin:/sbin");
    }

    #[test]
    fn service_env_pins_tz_only_when_service_would_not_see_it() {
        let home = tempfile::tempdir().unwrap();
        let hc = Path::new("/bin/hc");
        let system = resolve(Overrides::default(), &environment(home.path(), &[])).unwrap();
        assert!(!system.service_env(hc).contains_key("TZ"));
        let cli = Overrides {
            timezone: Some(chrono_tz::UTC),
            ..Overrides::default()
        };
        let cli = resolve(cli, &environment(home.path(), &[])).unwrap();
        assert_eq!(cli.service_env(hc)["TZ"], "UTC");
        // The service reads the file itself.
        write_config(home.path(), "timezone = \"UTC\"\n");
        let file = resolve(Overrides::default(), &environment(home.path(), &[])).unwrap();
        assert!(!file.service_env(hc).contains_key("TZ"));
    }

    #[test]
    fn history_dir_needs_no_timezone_hc_or_crontab() {
        let home = tempfile::tempdir().unwrap();
        let mut env = environment(home.path(), &[("TZ", "bogus")]);
        env.system_timezone = None;
        assert_eq!(
            history_dir(None, &env).unwrap(),
            home.path().join(".local/state/herdr-cron")
        );
        let config = write_config(home.path(), "state_dir = \"runs\"\n");
        assert_eq!(
            history_dir(None, &env).unwrap(),
            config.parent().unwrap().join("runs")
        );
        // Explicit dirs skip the file, even a malformed one.
        write_config(home.path(), "bogus = 1\n");
        assert!(history_dir(None, &env).is_err());
        assert_eq!(
            history_dir(Some("rel".into()), &env).unwrap(),
            Path::new("/work/rel")
        );
        assert!(!home.path().join(".local").exists());
    }

    #[test]
    fn jobs_errors_name_the_crontab() {
        let home = tempfile::tempdir().unwrap();
        let settings = resolve(Overrides::default(), &environment(home.path(), &[])).unwrap();
        let message = format!("{:#}", settings.jobs().unwrap_err());
        assert!(
            message.contains("read ") && message.contains("crontab"),
            "{message}"
        );

        fs::create_dir_all(settings.crontab.parent().unwrap()).unwrap();
        fs::write(&settings.crontab, "* * * * * echo hi\n").unwrap();
        assert_eq!(settings.jobs().unwrap().len(), 1);
        fs::write(&settings.crontab, "nonsense\n").unwrap();
        let message = format!("{:#}", settings.jobs().unwrap_err());
        assert!(
            message.contains("parse ") && message.contains("crontab"),
            "{message}"
        );
    }

    #[test]
    fn fresh_mode_and_spaces_parse_and_validate() {
        let home = tempfile::tempdir().unwrap();
        let env = environment(home.path(), &[]);
        let defaults = resolve(Overrides::default(), &env).unwrap();
        assert_eq!(defaults.fresh_mode, FreshMode::Wait);
        assert!(defaults.spaces.is_empty());

        write_config(
            home.path(),
            "fresh_mode = \"open\"\n\n[spaces]\nherdr-cron = \"sp2a3e\"\n",
        );
        let loaded = resolve(Overrides::default(), &env).unwrap();
        assert_eq!(loaded.fresh_mode, FreshMode::Open);
        assert_eq!(
            loaded.spaces.get("herdr-cron").map(String::as_str),
            Some("sp2a3e")
        );

        write_config(home.path(), "fresh_mode = \"bad\"\n");
        let err = format!("{:#}", resolve(Overrides::default(), &env).unwrap_err());
        assert!(err.contains("fresh_mode"), "{err}");

        write_config(home.path(), "[spaces]\nwork = \"not-an-id\"\n");
        let err = format!("{:#}", resolve(Overrides::default(), &env).unwrap_err());
        assert!(err.contains("spaces.work"), "{err}");
    }

    #[test]
    fn retention_and_log_rotation_settings_parse_and_validate() {
        let home = tempfile::tempdir().unwrap();
        let env = environment(home.path(), &[]);
        let defaults = resolve(Overrides::default(), &env).unwrap();
        assert_eq!(defaults.retention, HistoryRetention::default());
        assert_eq!(defaults.log_file, None);
        assert_eq!(defaults.log_rotation, LogRotation::default());

        let cfg = write_config(
            home.path(),
            "history_keep_per_job = 50\nhistory_max_days = 7\nlog_file = \"logs/serve.log\"\nlog_max_bytes = 8192\nlog_backups = 5\n",
        );
        let loaded = resolve(Overrides::default(), &env).unwrap();
        assert_eq!(
            loaded.retention,
            HistoryRetention {
                keep_per_job: 50,
                max_days: 7,
            }
        );
        assert_eq!(
            loaded.log_file,
            Some(cfg.parent().unwrap().join("logs/serve.log"))
        );
        assert_eq!(
            loaded.log_rotation,
            LogRotation {
                max_bytes: 8192,
                backups: 5,
            }
        );

        write_config(home.path(), "log_max_bytes = 100\n");
        let err = format!("{:#}", resolve(Overrides::default(), &env).unwrap_err());
        assert!(err.contains("log_max_bytes"), "{err}");

        write_config(home.path(), "log_backups = 99\n");
        let err = format!("{:#}", resolve(Overrides::default(), &env).unwrap_err());
        assert!(err.contains("log_backups"), "{err}");
    }
}
