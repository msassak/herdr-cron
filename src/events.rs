//! Read-only change event stream (`herdr-cron events`).
//!
//! Diffs pure `Observation` snapshots of daemon state, config/crontab bytes,
//! and recent ledger runs so callers never need to watch internal files.

#[cfg(target_os = "macos")]
use crate::daemon;
use crate::{
    config, ledger,
    output::{StatusReport, StatusRuntime, StatusStartup, utc_rfc3339},
};
use anyhow::Result;
use chrono::{DateTime, Utc};
use serde::Serialize;
use std::{
    fs,
    io::{self, Write as _},
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

pub const DEFAULT_POLL_INTERVAL: Duration = Duration::from_secs(1);
const RUN_FINGERPRINT_LIMIT: u32 = 5;

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RunFingerprint {
    pub job: String,
    pub scheduled: i64,
    pub state: ledger::State,
    pub started: Option<i64>,
    pub finished: Option<i64>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct CrontabFingerprint {
    pub path: PathBuf,
    pub config: Option<Vec<u8>>,
    pub crontab: Option<Vec<u8>>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Observation {
    pub startup: StatusStartup,
    pub runtime: StatusRuntime,
    pub crontab: CrontabFingerprint,
    pub runs: Vec<RunFingerprint>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
#[serde(tag = "event")]
pub enum Event {
    #[serde(rename = "daemon_changed")]
    Daemon {
        timestamp: String,
        startup: StatusStartup,
        runtime: StatusRuntime,
    },
    #[serde(rename = "crontab_changed")]
    Crontab { timestamp: String, crontab: String },
    #[serde(rename = "run_changed")]
    Run { timestamp: String },
}

impl Event {
    pub fn render_human(&self) -> String {
        match self {
            Self::Daemon {
                timestamp,
                startup,
                runtime,
            } => format!(
                "{timestamp}  daemon_changed  runtime={} startup={}",
                runtime.as_str(),
                startup.as_str()
            ),
            Self::Crontab { timestamp, crontab } => {
                format!("{timestamp}  crontab_changed  {crontab}")
            }
            Self::Run { timestamp } => format!("{timestamp}  run_changed"),
        }
    }
}

pub fn diff(prev: &Observation, next: &Observation, now: DateTime<Utc>) -> Vec<Event> {
    let timestamp = utc_rfc3339(now);
    let mut events = Vec::new();
    if prev.startup != next.startup || prev.runtime != next.runtime {
        events.push(Event::Daemon {
            timestamp: timestamp.clone(),
            startup: next.startup,
            runtime: next.runtime,
        });
    }
    if prev.crontab != next.crontab {
        events.push(Event::Crontab {
            timestamp: timestamp.clone(),
            crontab: next.crontab.path.to_string_lossy().into_owned(),
        });
    }
    if prev.runs != next.runs {
        events.push(Event::Run { timestamp });
    }
    events
}

#[derive(Clone, Copy, Debug)]
pub struct WatchOptions {
    pub once: bool,
    pub timeout: Option<Duration>,
    pub interval: Duration,
}

/// Pure event loop driver; callers inject observation, time, sleep, and output.
pub fn drive(
    mut observe: impl FnMut() -> Observation,
    mut sleep: impl FnMut(Duration),
    mut now_instant: impl FnMut() -> Instant,
    mut now_utc: impl FnMut() -> DateTime<Utc>,
    stop: &AtomicBool,
    options: WatchOptions,
    mut emit: impl FnMut(&Event) -> Result<()>,
) -> Result<()> {
    let deadline = options.timeout.map(|d| now_instant() + d);
    let mut previous = observe();

    loop {
        if stop.load(Ordering::Relaxed) {
            return Ok(());
        }
        let step = match deadline {
            Some(end) => {
                let remaining = end.saturating_duration_since(now_instant());
                if remaining.is_zero() {
                    return Ok(());
                }
                remaining.min(options.interval)
            }
            None => options.interval,
        };
        sleep(step);
        if stop.load(Ordering::Relaxed) {
            return Ok(());
        }

        let current = observe();
        let changed = diff(&previous, &current, now_utc());
        previous = current;

        if !changed.is_empty() {
            for event in &changed {
                emit(event)?;
                if options.once {
                    return Ok(());
                }
            }
        }
    }
}

fn observe_runs(state_dir: &Path) -> Vec<RunFingerprint> {
    let Ok(true) = state_dir.join(ledger::DATABASE_NAME).try_exists() else {
        return Vec::new();
    };
    let Ok(db) = ledger::Ledger::open_history(state_dir) else {
        return Vec::new();
    };
    let Ok(runs) = db.recent(RUN_FINGERPRINT_LIMIT) else {
        return Vec::new();
    };
    runs.into_iter()
        .map(|run| RunFingerprint {
            job: run.key.job,
            scheduled: run.key.scheduled,
            state: run.state,
            started: run.started,
            finished: run.finished,
        })
        .collect()
}

fn observe_system(
    initial: &config::Settings,
    #[cfg(target_os = "macos")] spec: &daemon::AgentSpec,
) -> Observation {
    let current_settings =
        config::Settings::load(config::Overrides::default()).unwrap_or_else(|_| initial.clone());
    let crontab_path = current_settings.crontab.clone();
    let config_bytes = fs::read(&current_settings.config_path).ok();
    let crontab_bytes = fs::read(&crontab_path).ok();

    #[cfg(target_os = "macos")]
    let status = StatusReport::from(daemon::inspect(spec));
    #[cfg(not(target_os = "macos"))]
    let status = StatusReport::unmanaged();

    let runs = observe_runs(&current_settings.state_dir);

    Observation {
        startup: status.startup,
        runtime: status.runtime,
        crontab: CrontabFingerprint {
            path: crontab_path,
            config: config_bytes,
            crontab: crontab_bytes,
        },
        runs,
    }
}

pub fn watch(
    settings: &config::Settings,
    #[cfg(target_os = "macos")] spec: &daemon::AgentSpec,
    options: WatchOptions,
    json: bool,
) -> Result<()> {
    let stop = Arc::new(AtomicBool::new(false));
    let signal_flag = Arc::clone(&stop);
    let _ = ctrlc::set_handler(move || {
        signal_flag.store(true, Ordering::Relaxed);
    });

    let mut stdout = io::stdout().lock();
    drive(
        || {
            observe_system(
                settings,
                #[cfg(target_os = "macos")]
                spec,
            )
        },
        std::thread::sleep,
        Instant::now,
        Utc::now,
        &stop,
        options,
        |event| {
            if json {
                writeln!(stdout, "{}", serde_json::to_string(event)?)?;
            } else {
                writeln!(stdout, "{}", event.render_human())?;
            }
            stdout.flush()?;
            Ok(())
        },
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone as _;
    use serde_json::json;
    use std::cell::Cell;

    fn base_observation() -> Observation {
        Observation {
            startup: StatusStartup::Enabled,
            runtime: StatusRuntime::Running,
            crontab: CrontabFingerprint {
                path: PathBuf::from("/tmp/crontab"),
                config: Some(b"timezone = \"UTC\"\n".to_vec()),
                crontab: Some(b"* * * * * echo hi\n".to_vec()),
            },
            runs: vec![RunFingerprint {
                job: "job1".to_owned(),
                scheduled: 1_776_000_000,
                state: ledger::State::Succeeded,
                started: Some(1_776_000_001),
                finished: Some(1_776_000_002),
            }],
        }
    }

    #[test]
    fn diff_emits_only_changed_categories_and_expected_json_shapes() {
        let now = Utc.with_ymd_and_hms(2026, 12, 25, 23, 20, 0).unwrap();
        let prev = base_observation();
        assert!(diff(&prev, &prev, now).is_empty());

        let mut next = prev.clone();
        next.runtime = StatusRuntime::Stopped;
        next.crontab.crontab = Some(b"*/5 * * * * echo hi\n".to_vec());
        next.runs.push(RunFingerprint {
            job: "job2".to_owned(),
            scheduled: 1_776_000_060,
            state: ledger::State::Running,
            started: Some(1_776_000_061),
            finished: None,
        });

        let events = diff(&prev, &next, now);
        assert_eq!(events.len(), 3);
        assert_eq!(
            serde_json::to_value(&events[0]).unwrap(),
            json!({
                "event": "daemon_changed",
                "timestamp": "2026-12-25T23:20:00Z",
                "startup": "enabled",
                "runtime": "stopped"
            })
        );
        assert_eq!(
            serde_json::to_value(&events[1]).unwrap(),
            json!({
                "event": "crontab_changed",
                "timestamp": "2026-12-25T23:20:00Z",
                "crontab": "/tmp/crontab"
            })
        );
        assert_eq!(
            serde_json::to_value(&events[2]).unwrap(),
            json!({
                "event": "run_changed",
                "timestamp": "2026-12-25T23:20:00Z"
            })
        );
    }

    #[test]
    fn drive_once_stops_after_first_change() {
        let base = base_observation();
        let mut changed = base.clone();
        changed.runtime = StatusRuntime::Stopped;
        let sequence = [base.clone(), base, changed];
        let idx = Cell::new(0usize);
        let clock = Cell::new(Instant::now());
        let stop = AtomicBool::new(false);
        let mut emitted = Vec::new();

        drive(
            || {
                let i = idx.get();
                idx.set((i + 1).min(sequence.len() - 1));
                sequence[i].clone()
            },
            |d| clock.set(clock.get() + d),
            || clock.get(),
            || Utc.with_ymd_and_hms(2026, 12, 25, 23, 20, 0).unwrap(),
            &stop,
            WatchOptions {
                once: true,
                timeout: Some(Duration::from_secs(10)),
                interval: Duration::from_secs(1),
            },
            |ev| {
                emitted.push(ev.clone());
                Ok(())
            },
        )
        .unwrap();

        assert_eq!(emitted.len(), 1);
        assert!(matches!(
            emitted[0],
            Event::Daemon {
                runtime: StatusRuntime::Stopped,
                ..
            }
        ));
    }

    #[test]
    fn drive_exits_cleanly_on_timeout_without_events() {
        let base = base_observation();
        let clock = Cell::new(Instant::now());
        let stop = AtomicBool::new(false);
        let mut emitted = Vec::new();

        drive(
            || base.clone(),
            |d| clock.set(clock.get() + d),
            || clock.get(),
            || Utc.with_ymd_and_hms(2026, 12, 25, 23, 20, 0).unwrap(),
            &stop,
            WatchOptions {
                once: true,
                timeout: Some(Duration::from_secs(3)),
                interval: Duration::from_secs(1),
            },
            |ev| {
                emitted.push(ev.clone());
                Ok(())
            },
        )
        .unwrap();

        assert!(emitted.is_empty());
    }
}
