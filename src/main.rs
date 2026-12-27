mod agent;
mod config;
#[cfg(target_os = "macos")]
mod daemon;
#[cfg(target_os = "macos")]
mod doctor;
mod events;
mod hc;
mod ledger;
mod logging;
mod output;
mod schedule;
mod space;
mod supervisor;

use anyhow::{Context, Result, anyhow, ensure};
use chrono::{DateTime, Utc};
use chrono_tz::Tz;
use clap::{CommandFactory as _, Parser, Subcommand};
use output::{CliError, ErrorKind, WithKind as _};
use std::{
    path::{Path, PathBuf},
    process::ExitCode,
};

const SKILL_MANUAL: &str = include_str!("../SKILL.md");

#[derive(Parser)]
#[command(
    version,
    about = "Schedule commands in Herdr Core terminals",
    after_help = "Agent? Run: herdr-cron --skill"
)]
struct Cli {
    /// Print the agent usage manual and exit.
    #[arg(long)]
    skill: bool,
    /// Run history directory (default: $XDG_STATE_HOME/herdr-cron or ~/.local/state/herdr-cron).
    #[arg(long, global = true)]
    state_dir: Option<PathBuf>,
    /// IANA timezone, e.g. America/New_York (default: TZ or system timezone).
    #[arg(long, global = true)]
    timezone: Option<Tz>,
    #[command(subcommand)]
    command: Option<Command>,
}

#[derive(Subcommand)]
enum Command {
    /// Create starter settings and a crontab if neither exists.
    Init,
    /// Parse a crontab and show its upcoming runs.
    Check {
        /// Crontab file (defaults to the configured crontab).
        crontab: Option<PathBuf>,
        /// Upcoming times per job.
        #[arg(long, default_value_t = 3, value_parser = clap::value_parser!(u32).range(1..=20))]
        next: u32,
        /// Emit machine-readable JSON.
        #[arg(long)]
        json: bool,
    },
    /// Run the scheduler in the foreground.
    Serve {
        /// Crontab file (defaults to the configured crontab).
        crontab: Option<PathBuf>,
        /// Working directory of jobs (default: your home directory).
        #[arg(long)]
        cwd: Option<PathBuf>,
        /// Write rotating logs to this file instead of stderr.
        #[arg(long)]
        log_file: Option<PathBuf>,
    },
    /// Show recent runs, including their output tails.
    History {
        #[arg(long, default_value_t = 20, conflicts_with = "per_job", value_parser = clap::value_parser!(u32).range(1..=1_000))]
        limit: u32,
        /// Return up to N most recent runs per job.
        #[arg(long, value_parser = clap::value_parser!(u32).range(1..=100))]
        per_job: Option<u32>,
        /// Emit machine-readable JSON.
        #[arg(long)]
        json: bool,
        #[command(subcommand)]
        action: Option<HistoryAction>,
    },
    /// Show the current scheduler service status without changing anything.
    Status {
        /// Emit machine-readable JSON.
        #[arg(long)]
        json: bool,
    },
    /// Watch for scheduler, crontab, or run history changes.
    Events {
        /// Emit newline-delimited JSON events.
        #[arg(long)]
        json: bool,
        /// Exit after the first change event (or timeout).
        #[arg(long)]
        once: bool,
        /// Stop waiting after this many seconds.
        #[arg(long, value_parser = clap::value_parser!(u64).range(1..=600))]
        timeout: Option<u64>,
    },
    /// Launch an agent in Herdr Core for a scheduled task.
    Fresh {
        /// hc template name to launch (conflicts with --command).
        #[arg(long, conflicts_with = "command")]
        template: Option<String>,
        /// Program and arguments to launch instead of a template.
        #[arg(long, num_args = 1.., allow_hyphen_values = true, conflicts_with = "template")]
        command: Vec<String>,
        /// Herdr space ID (`sp...`) or name (resolved via [spaces] or `herdr-app ls`).
        #[arg(long)]
        space: Option<String>,
        /// Working directory for the agent (defaults to configured cwd).
        #[arg(long)]
        cwd: Option<PathBuf>,
        /// Terminal name in Herdr Core.
        #[arg(long)]
        name: Option<String>,
        /// Wait for the turn to complete and clean up on done/idle (overrides fresh_mode).
        #[arg(long, conflicts_with = "detach")]
        wait: bool,
        /// Leave the agent terminal open after launch (overrides fresh_mode).
        #[arg(long, conflicts_with = "wait")]
        detach: bool,
        /// Pass --keep to hc run so the terminal recovers on unexpected loss.
        #[arg(long)]
        keep: bool,
        /// Wait timeout in seconds (used with --wait or fresh_mode = "wait").
        #[arg(long, value_parser = clap::value_parser!(u64).range(1..=3_600))]
        timeout: Option<u64>,
        /// Emit machine-readable JSON.
        #[arg(long)]
        json: bool,
        /// Initial prompt / task passed to the template or program.
        task: Option<String>,
    },
    /// Send a message to an existing long-lived agent in Herdr Core.
    Send {
        /// Target agent terminal name or address.
        #[arg(long)]
        agent: Option<String>,
        /// Match live terminals carrying this `key=value` label (repeatable).
        #[arg(long = "label", value_parser = parse_label_arg)]
        labels: Vec<(String, String)>,
        /// Herdr space ID (`sp...`) or name to scope target lookup (and --ensure).
        #[arg(long)]
        space: Option<String>,
        /// Wait for the turn triggered by this message to complete.
        #[arg(long)]
        wait: bool,
        /// Wait timeout in seconds (used with --wait).
        #[arg(long, value_parser = clap::value_parser!(u64).range(1..=3_600))]
        timeout: Option<u64>,
        /// If the target terminal is not found, launch this hc template with --keep.
        #[arg(long = "ensure")]
        ensure_template: Option<String>,
        /// Working directory when --ensure spawns a new agent.
        #[arg(long)]
        cwd: Option<PathBuf>,
        /// Emit machine-readable JSON.
        #[arg(long)]
        json: bool,
        /// Message text to send.
        text: String,
    },
    /// Check the schedule, login setup, and current service state without changing them.
    #[cfg(target_os = "macos")]
    Doctor,
    /// Manage the macOS per-user login service.
    #[cfg(target_os = "macos")]
    Daemon {
        #[command(subcommand)]
        action: DaemonAction,
    },
}

#[derive(Subcommand)]
enum HistoryAction {
    /// Remove old completed runs from the history database.
    Prune {
        /// Max completed runs to keep per job (0 = unlimited; defaults to config.toml).
        #[arg(long)]
        keep_per_job: Option<u32>,
        /// Delete completed runs older than this many days (0 = unlimited; defaults to config.toml).
        #[arg(long)]
        older_than: Option<u32>,
        /// Emit machine-readable JSON.
        #[arg(long)]
        json: bool,
    },
}

#[cfg(target_os = "macos")]
#[derive(Subcommand)]
enum DaemonAction {
    /// Install and start the LaunchAgent. At later logins, launchd starts it.
    Install,
    /// Restart the scheduler, or start it if stopped, so it rereads config.toml and the crontab.
    Restart,
    /// Stop the running scheduler until restart, install, or the next desktop login.
    Stop,
    /// Remove the LaunchAgent, keeping config, logs, and history.
    Uninstall,
}

fn parse_label_arg(raw: &str) -> std::result::Result<(String, String), String> {
    let Some((k, v)) = raw.split_once('=') else {
        return Err("expected KEY=VALUE".to_owned());
    };
    let k = k.trim();
    if k.is_empty() {
        return Err("label key must not be empty".to_owned());
    }
    Ok((k.to_owned(), v.to_owned()))
}

impl Command {
    fn is_json(&self) -> bool {
        matches!(
            self,
            Self::Check { json: true, .. }
                | Self::History { json: true, .. }
                | Self::History {
                    action: Some(HistoryAction::Prune { json: true, .. }),
                    ..
                }
                | Self::Status { json: true }
                | Self::Events { json: true, .. }
                | Self::Fresh { json: true, .. }
                | Self::Send { json: true, .. }
        )
    }
}

#[cfg(target_os = "macos")]
fn login_settings(state_dir: Option<PathBuf>, timezone: Option<Tz>) -> Result<config::Settings> {
    no_login_overrides(state_dir, timezone)?;
    config::Settings::load(config::Overrides::default())
}

#[cfg(target_os = "macos")]
fn no_login_overrides(state_dir: Option<PathBuf>, timezone: Option<Tz>) -> Result<()> {
    ensure!(
        state_dir.is_none() && timezone.is_none(),
        "set state_dir and timezone in config.toml for the login service"
    );
    Ok(())
}

#[cfg(target_os = "macos")]
fn login_home() -> Result<PathBuf> {
    std::env::var_os("HOME")
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
        .context("HOME must name an absolute path")
}

fn print_check(jobs: &[schedule::Job], zone: Tz, count: u32, now: DateTime<Utc>) {
    println!("{} job(s) · {zone}", jobs.len());
    for job in jobs {
        match &job.name {
            Some(name) => println!(
                "line {} ({name}): {}  {}",
                job.line, job.schedule, job.command
            ),
            None => println!("line {}: {}  {}", job.line, job.schedule, job.command),
        }
        let mut cursor = now;
        for _ in 0..count {
            let Some(next) = job.next_after(cursor, zone) else {
                println!("  no upcoming occurrence");
                break;
            };
            println!("  {}", next.with_timezone(&zone).to_rfc3339());
            cursor = next;
        }
    }
}

fn stamp(time: i64) -> String {
    DateTime::from_timestamp(time, 0).map_or_else(|| time.to_string(), |time| time.to_rfc3339())
}

fn load_history(
    dir: &Path,
    limit: u32,
    per_job: Option<u32>,
) -> Result<Vec<ledger::Run>, CliError> {
    if !dir
        .join(ledger::DATABASE_NAME)
        .try_exists()
        .context("check history database")
        .with_kind(ErrorKind::State)?
    {
        return Ok(Vec::new());
    }
    let db = ledger::Ledger::open_history(dir).with_kind(ErrorKind::State)?;
    match per_job {
        Some(n) => db.recent_per_job(n).with_kind(ErrorKind::State),
        None => db.recent(limit).with_kind(ErrorKind::State),
    }
}

fn print_history(runs: Vec<ledger::Run>) {
    if runs.is_empty() {
        println!("No runs recorded.");
        return;
    }
    for run in runs {
        println!(
            "{}  {}  {}",
            stamp(run.key.scheduled),
            run.state.as_str(),
            run.command
        );
        if let Some(terminal) = run.terminal {
            println!("  terminal: {terminal}");
        }
        if let Some(started) = run.started {
            println!("  started: {}", stamp(started));
        }
        if let Some(finished) = run.finished {
            println!("  finished: {}", stamp(finished));
        }
        if let Some(code) = run.exit_code {
            println!("  exit: {code}");
        }
        if let Some(signal) = run.signal {
            println!("  signal: {signal}");
        }
        if let Some(detail) = run.detail {
            println!("  {detail}");
        }
        if let Some(output) = run.output.filter(|s| !s.is_empty()) {
            println!("  terminal output (tail; earlier lines may be omitted):");
            for line in output.lines() {
                println!("    {line}");
            }
        }
    }
}

struct ServiceContext {
    settings: config::Settings,
    #[cfg(target_os = "macos")]
    spec: daemon::AgentSpec,
}

fn load_service_context(
    state_dir: Option<PathBuf>,
    timezone: Option<Tz>,
) -> Result<ServiceContext, CliError> {
    #[cfg(target_os = "macos")]
    let settings = login_settings(state_dir, timezone).with_kind(ErrorKind::Config)?;
    #[cfg(not(target_os = "macos"))]
    let settings = config::Settings::load(config::Overrides {
        state_dir,
        timezone,
        ..Default::default()
    })
    .with_kind(ErrorKind::Config)?;

    if !settings
        .config_path
        .try_exists()
        .with_context(|| format!("inspect {}", settings.config_path.display()))
        .with_kind(ErrorKind::Config)?
    {
        return Err(CliError::new(
            ErrorKind::Config,
            anyhow!("config file not found: {}", settings.config_path.display()),
        ));
    }

    #[cfg(target_os = "macos")]
    let spec = {
        let hc = settings.hc_executable().with_kind(ErrorKind::Config)?;
        let program = std::env::current_exe()
            .context("locate herdr-cron executable")
            .with_kind(ErrorKind::Config)?;
        daemon::AgentSpec {
            home: settings.home.clone(),
            program,
            environment: settings.service_env(&hc),
        }
    };

    Ok(ServiceContext {
        settings,
        #[cfg(target_os = "macos")]
        spec,
    })
}

fn inspect_status(
    state_dir: Option<PathBuf>,
    timezone: Option<Tz>,
) -> Result<output::StatusReport, CliError> {
    let ctx = load_service_context(state_dir, timezone)?;
    #[cfg(target_os = "macos")]
    {
        let _ = ctx.settings;
        Ok(output::StatusReport::from(daemon::inspect(&ctx.spec)))
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = ctx.settings;
        Ok(output::StatusReport::unmanaged())
    }
}

fn run(cli: Cli, command: Command) -> Result<(), CliError> {
    match command {
        Command::Init => match config::init()? {
            config::Init::Created { config, crontab } => {
                println!("Created {}", config.display());
                println!("Created {}", crontab.display());
                println!("Next: preview the schedule with `herdr-cron check`.");
                if cfg!(target_os = "macos") {
                    println!("Then start it at login with `herdr-cron daemon install`.");
                } else {
                    println!("Then run it with `herdr-cron serve`.");
                }
            }
            config::Init::Existing(path) => {
                println!("{} already exists. No files changed.", path.display());
                println!("Next: preview the schedule with `herdr-cron check`.");
            }
        },
        Command::Check {
            crontab,
            next,
            json,
        } => {
            let settings = config::Settings::load(config::Overrides {
                crontab,
                state_dir: cli.state_dir,
                timezone: cli.timezone,
                ..Default::default()
            })
            .with_kind(ErrorKind::Config)?;
            let jobs = settings.jobs().with_kind(ErrorKind::Crontab)?;
            let now = Utc::now();
            if json {
                let report = output::CheckReport::from_jobs(
                    &settings.crontab,
                    &jobs,
                    settings.timezone,
                    next,
                    now,
                );
                println!(
                    "{}",
                    serde_json::to_string(&report).context("serialize check report")?
                );
            } else {
                print_check(&jobs, settings.timezone, next, now);
            }
        }
        Command::Serve {
            crontab,
            cwd,
            log_file,
        } => {
            let settings = match config::Settings::load(config::Overrides {
                crontab,
                cwd,
                state_dir: cli.state_dir,
                timezone: cli.timezone,
            }) {
                Ok(settings) => settings,
                Err(error) => {
                    let _ = logging::init(None);
                    return Err(error.into());
                }
            };
            let target_log = log_file.or_else(|| settings.log_file.clone());
            if let Err(error) = logging::init(target_log.as_deref().map(|p| {
                (
                    p,
                    settings.log_rotation.max_bytes,
                    settings.log_rotation.backups,
                )
            })) {
                let _ = logging::init(None);
                return Err(error.into());
            }
            // Startup needs a valid crontab; later edits are reloaded by the supervisor.
            let path = &settings.crontab;
            let contents =
                std::fs::read(path).with_context(|| format!("read {}", path.display()))?;
            let jobs = config::parse_crontab(path, &contents)?;
            let work_dir = settings.cwd.canonicalize().with_context(|| {
                format!("resolve job working directory {}", settings.cwd.display())
            })?;
            if !work_dir.is_dir() {
                return Err(anyhow!(
                    "job working directory is not a directory: {}",
                    work_dir.display()
                )
                .into());
            }
            let core =
                hc::Hc::new(settings.hc_executable()?.into_os_string()).with_env(settings.core_env);
            supervisor::serve(
                &core,
                &settings.state_dir,
                &work_dir,
                supervisor::Schedule::new(contents, jobs),
                &supervisor::CrontabFile(settings.crontab.clone()),
                settings.timezone,
                settings.retention,
            )?;
        }
        Command::History {
            limit,
            per_job,
            json,
            action:
                Some(HistoryAction::Prune {
                    keep_per_job,
                    older_than,
                    json: prune_json,
                }),
        } => {
            let _ = (limit, per_job);
            let dir =
                config::history_state_dir(cli.state_dir.clone()).with_kind(ErrorKind::Config)?;
            let defaults = config::Settings::load(config::Overrides {
                state_dir: cli.state_dir,
                timezone: cli.timezone,
                ..Default::default()
            })
            .map(|s| s.retention)
            .unwrap_or_default();
            let policy = config::HistoryRetention {
                keep_per_job: keep_per_job.unwrap_or(defaults.keep_per_job),
                max_days: older_than.unwrap_or(defaults.max_days),
            };
            let deleted = if dir
                .join(ledger::DATABASE_NAME)
                .try_exists()
                .context("check history database")
                .with_kind(ErrorKind::State)?
            {
                ledger::Ledger::open(&dir)
                    .with_kind(ErrorKind::State)?
                    .prune(policy, Utc::now().timestamp())
                    .with_kind(ErrorKind::State)?
            } else {
                0
            };
            let report = output::PruneReport {
                deleted,
                keep_per_job: policy.keep_per_job,
                max_days: policy.max_days,
            };
            if json || prune_json {
                println!(
                    "{}",
                    serde_json::to_string(&report).context("serialize prune report")?
                );
            } else {
                print!("{}", report.render_human());
            }
        }
        Command::History {
            limit,
            per_job,
            json,
            action: None,
        } => {
            let dir = config::history_state_dir(cli.state_dir).with_kind(ErrorKind::Config)?;
            let runs = load_history(&dir, limit, per_job)?;
            if json {
                let report = output::HistoryReport::from_runs(runs);
                println!(
                    "{}",
                    serde_json::to_string(&report).context("serialize history report")?
                );
            } else {
                print_history(runs);
            }
        }
        Command::Status { json } => {
            let report = inspect_status(cli.state_dir, cli.timezone)?;
            if json {
                println!(
                    "{}",
                    serde_json::to_string(&report).context("serialize status report")?
                );
            } else {
                print!("{}", report.render_human());
            }
        }
        Command::Events {
            json,
            once,
            timeout,
        } => {
            let ctx = load_service_context(cli.state_dir, cli.timezone)?;
            let options = events::WatchOptions {
                once,
                timeout: timeout.map(std::time::Duration::from_secs),
                interval: events::DEFAULT_POLL_INTERVAL,
            };
            events::watch(
                &ctx.settings,
                #[cfg(target_os = "macos")]
                &ctx.spec,
                options,
                json,
            )?;
        }
        Command::Fresh {
            template,
            command,
            space: space_arg,
            cwd,
            name,
            wait,
            detach,
            keep,
            timeout,
            json,
            task,
        } => {
            let settings = config::Settings::load(config::Overrides {
                cwd: cwd.clone(),
                state_dir: cli.state_dir,
                timezone: cli.timezone,
                ..Default::default()
            })
            .with_kind(ErrorKind::Config)?;
            let resolved_space = space_arg
                .as_deref()
                .map(|raw| {
                    let live = if space::is_space_id(raw) || settings.spaces.contains_key(raw) {
                        None
                    } else {
                        space::probe_herdr_app()
                    };
                    space::resolve(raw, &settings.spaces, live.as_deref())
                })
                .transpose()
                .with_kind(ErrorKind::Config)?;
            let mode = if wait {
                config::FreshMode::Wait
            } else if detach {
                config::FreshMode::Open
            } else {
                settings.fresh_mode
            };
            let core = hc::Hc::new(
                settings
                    .hc_executable()
                    .with_kind(ErrorKind::Config)?
                    .into_os_string(),
            )
            .with_env(settings.core_env);
            let report = agent::fresh(
                &core,
                &agent::FreshRequest {
                    template,
                    command,
                    task,
                    space: resolved_space,
                    cwd: Some(settings.cwd),
                    name,
                    mode,
                    timeout,
                    keep,
                },
            )?;
            if json {
                println!(
                    "{}",
                    serde_json::to_string(&report).context("serialize fresh report")?
                );
            } else {
                print!("{}", report.render_human());
            }
        }
        Command::Send {
            agent: target_agent,
            labels,
            space: space_arg,
            wait,
            timeout,
            ensure_template,
            cwd,
            json,
            text,
        } => {
            let settings = config::Settings::load(config::Overrides {
                cwd: cwd.clone(),
                state_dir: cli.state_dir,
                timezone: cli.timezone,
                ..Default::default()
            })
            .with_kind(ErrorKind::Config)?;
            let resolved_space = space_arg
                .as_deref()
                .map(|raw| {
                    let live = if space::is_space_id(raw) || settings.spaces.contains_key(raw) {
                        None
                    } else {
                        space::probe_herdr_app()
                    };
                    space::resolve(raw, &settings.spaces, live.as_deref())
                })
                .transpose()
                .with_kind(ErrorKind::Config)?;
            let core = hc::Hc::new(
                settings
                    .hc_executable()
                    .with_kind(ErrorKind::Config)?
                    .into_os_string(),
            )
            .with_env(settings.core_env);
            let report = agent::send(
                &core,
                &agent::SendRequest {
                    agent: target_agent,
                    labels,
                    space: resolved_space,
                    text,
                    wait,
                    timeout,
                    ensure_template,
                    cwd: Some(settings.cwd),
                },
            )?;
            if json {
                println!(
                    "{}",
                    serde_json::to_string(&report).context("serialize send report")?
                );
            } else {
                print!("{}", report.render_human());
            }
        }
        #[cfg(target_os = "macos")]
        Command::Doctor => {
            let settings = login_settings(cli.state_dir, cli.timezone)?;
            doctor::run(
                &settings,
                &std::env::current_exe().context("locate herdr-cron executable")?,
            )?;
        }
        #[cfg(target_os = "macos")]
        Command::Daemon {
            action: DaemonAction::Install,
        } => {
            let settings = login_settings(cli.state_dir, cli.timezone)?;
            let program = std::env::current_exe().context("locate herdr-cron executable")?;
            let spec = doctor::preflight(&settings, &program)?;
            let loaded = daemon::install(&spec)?;
            if loaded {
                println!("LaunchAgent loaded. The scheduler is running.");
                println!("Next: check it with `herdr-cron doctor`.");
            } else {
                println!("LaunchAgent installed for the next desktop login.");
                println!(
                    "Next: after you log in at the desktop, check it with `herdr-cron doctor`."
                );
            }
            println!("Daemon log: {}", spec.log_path().display());
        }
        #[cfg(target_os = "macos")]
        Command::Daemon {
            action: DaemonAction::Restart,
        } => {
            // Keep the running scheduler if the new crontab would stop it from starting.
            let settings = login_settings(cli.state_dir, cli.timezone)?;
            settings
                .jobs()
                .context("crontab has errors; the running scheduler was not restarted")?;
            if daemon::restart(&settings.home)? {
                println!("Scheduler restarted with the current crontab.");
            } else {
                println!("Scheduler started with the current crontab.");
            }
        }
        #[cfg(target_os = "macos")]
        Command::Daemon {
            action: DaemonAction::Stop,
        } => {
            // Like uninstall, stopping must work with a broken config.
            no_login_overrides(cli.state_dir, cli.timezone)?;
            match daemon::stop(&login_home()?)? {
                daemon::Stop::Stopped => {
                    println!("Scheduler stopped. Jobs already running continue.");
                    println!(
                        "It starts again with `herdr-cron daemon restart` or at the next desktop login."
                    );
                }
                daemon::Stop::NotRunning(why) => {
                    println!("Scheduler is not running ({why}). Nothing changed.")
                }
            }
        }
        #[cfg(target_os = "macos")]
        Command::Daemon {
            action: DaemonAction::Uninstall,
        } => {
            // Uninstall must work even with a broken or missing config.
            no_login_overrides(cli.state_dir, cli.timezone)?;
            if daemon::uninstall(&login_home()?)? {
                println!("LaunchAgent removed. Config, logs, and history kept.");
            } else {
                println!("No herdr-cron LaunchAgent installed.");
            }
        }
    }
    Ok(())
}

fn main() -> ExitCode {
    let mut cli = Cli::parse();
    if cli.skill {
        print!("{SKILL_MANUAL}");
        return ExitCode::SUCCESS;
    }
    let Some(command) = cli.command.take() else {
        let _ = Cli::command().print_help();
        eprintln!();
        return ExitCode::from(2);
    };
    let is_serve = matches!(command, Command::Serve { .. });
    let is_json = command.is_json();
    #[cfg(target_os = "macos")]
    let is_doctor = matches!(command, Command::Doctor);
    match run(cli, command) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) if is_serve => {
            log::error!("{:#}", error.source);
            ExitCode::FAILURE
        }
        Err(error) if is_json => {
            eprintln!("{}", error.to_json());
            ExitCode::FAILURE
        }
        Err(error) => {
            let diagnostic = format!("herdr-cron: {:#}", error.source);
            #[cfg(target_os = "macos")]
            let diagnostic = if is_doctor {
                doctor::style_error(&diagnostic)
            } else {
                diagnostic
            };
            eprintln!("{diagnostic}");
            ExitCode::FAILURE
        }
    }
}
