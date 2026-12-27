//! Structured JSON and human-readable CLI reports.

#[cfg(target_os = "macos")]
use crate::daemon;
use crate::{ledger, schedule};
use chrono::{DateTime, SecondsFormat, Utc};
use chrono_tz::Tz;
use serde::Serialize;
use std::{fmt::Write as _, path::Path};

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ErrorKind {
    Config,
    Crontab,
    State,
    NotFound,
    Blocked,
    Error,
}

#[derive(Debug)]
pub struct CliError {
    pub kind: ErrorKind,
    pub source: anyhow::Error,
}

impl CliError {
    pub fn new(kind: ErrorKind, source: anyhow::Error) -> Self {
        Self { kind, source }
    }

    pub fn to_json(&self) -> String {
        let report = ErrorReport {
            error: ErrorBody {
                kind: self.kind,
                message: format!("{:#}", self.source),
            },
        };
        serde_json::to_string(&report).expect("serialize error report")
    }
}

impl From<anyhow::Error> for CliError {
    fn from(source: anyhow::Error) -> Self {
        Self::new(ErrorKind::Error, source)
    }
}

pub trait WithKind<T> {
    fn with_kind(self, kind: ErrorKind) -> Result<T, CliError>;
}

impl<T> WithKind<T> for anyhow::Result<T> {
    fn with_kind(self, kind: ErrorKind) -> Result<T, CliError> {
        self.map_err(|source| CliError::new(kind, source))
    }
}

#[derive(Debug, Serialize)]
struct ErrorReport {
    error: ErrorBody,
}

#[derive(Debug, Serialize)]
struct ErrorBody {
    kind: ErrorKind,
    message: String,
}

pub fn utc_rfc3339(time: DateTime<Utc>) -> String {
    time.to_rfc3339_opts(SecondsFormat::Secs, true)
}

pub fn utc_timestamp(seconds: i64) -> String {
    DateTime::from_timestamp(seconds, 0).map_or_else(|| seconds.to_string(), utc_rfc3339)
}

#[derive(Debug, Serialize)]
pub struct CheckReport {
    pub crontab: String,
    pub timezone: String,
    pub jobs: Vec<CheckJob>,
}

#[derive(Debug, Serialize)]
pub struct CheckJob {
    pub id: String,
    pub name: Option<String>,
    pub line: usize,
    pub schedule: String,
    pub command: String,
    pub next: Vec<String>,
}

impl CheckReport {
    pub fn from_jobs(
        crontab: &Path,
        jobs: &[schedule::Job],
        zone: Tz,
        count: u32,
        now: DateTime<Utc>,
    ) -> Self {
        let jobs = jobs
            .iter()
            .map(|job| {
                let next = std::iter::successors(job.next_after(now, zone), |&prev| {
                    job.next_after(prev, zone)
                })
                .take(count as usize)
                .map(utc_rfc3339)
                .collect();
                CheckJob {
                    id: job.id.clone(),
                    name: job.name.clone(),
                    line: job.line,
                    schedule: job.schedule.clone(),
                    command: job.command.clone(),
                    next,
                }
            })
            .collect();
        Self {
            crontab: crontab.to_string_lossy().into_owned(),
            timezone: zone.name().to_owned(),
            jobs,
        }
    }
}

#[derive(Debug, Serialize)]
pub struct HistoryReport {
    pub runs: Vec<HistoryRun>,
}

#[derive(Debug, Serialize)]
pub struct PruneReport {
    pub deleted: usize,
    pub keep_per_job: u32,
    pub max_days: u32,
}

impl PruneReport {
    pub fn render_human(&self) -> String {
        format!(
            "Pruned {} run(s) (keep_per_job={}, max_days={}).\n",
            self.deleted, self.keep_per_job, self.max_days
        )
    }
}

#[derive(Debug, Serialize)]
pub struct HistoryRun {
    pub job: String,
    pub scheduled: String,
    pub state: ledger::State,
    pub command: String,
    pub terminal: Option<String>,
    pub started: Option<String>,
    pub finished: Option<String>,
    pub exit_code: Option<i32>,
    pub signal: Option<i32>,
    pub detail: Option<String>,
    pub output: Option<String>,
}

impl HistoryReport {
    pub fn from_runs(runs: Vec<ledger::Run>) -> Self {
        Self {
            runs: runs.into_iter().map(HistoryRun::from).collect(),
        }
    }
}

impl From<ledger::Run> for HistoryRun {
    fn from(run: ledger::Run) -> Self {
        Self {
            job: run.key.job,
            scheduled: utc_timestamp(run.key.scheduled),
            state: run.state,
            command: run.command,
            terminal: run.terminal,
            started: run.started.map(utc_timestamp),
            finished: run.finished.map(utc_timestamp),
            exit_code: run.exit_code,
            signal: run.signal,
            detail: run.detail,
            output: run.output,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub enum StatusStartup {
    Missing,
    Disabled,
    Enabled,
    Unverifiable,
    Invalid,
    Unmanaged,
}

impl StatusStartup {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Missing => "missing",
            Self::Disabled => "disabled",
            Self::Enabled => "enabled",
            Self::Unverifiable => "unverifiable",
            Self::Invalid => "invalid",
            Self::Unmanaged => "unmanaged",
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub enum StatusRuntime {
    Running,
    Stopped,
    Failed,
    NoGui,
    Unverifiable,
    Unmanaged,
}

impl StatusRuntime {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Running => "running",
            Self::Stopped => "stopped",
            Self::Failed => "failed",
            Self::NoGui => "no_gui",
            Self::Unverifiable => "unverifiable",
            Self::Unmanaged => "unmanaged",
        }
    }
}

#[cfg(target_os = "macos")]
impl From<daemon::Startup> for StatusStartup {
    fn from(value: daemon::Startup) -> Self {
        match value {
            daemon::Startup::Missing => Self::Missing,
            daemon::Startup::Disabled => Self::Disabled,
            daemon::Startup::Enabled => Self::Enabled,
            daemon::Startup::Unverifiable => Self::Unverifiable,
            daemon::Startup::Invalid => Self::Invalid,
        }
    }
}

#[cfg(target_os = "macos")]
impl From<daemon::Runtime> for StatusRuntime {
    fn from(value: daemon::Runtime) -> Self {
        match value {
            daemon::Runtime::Running => Self::Running,
            daemon::Runtime::Stopped => Self::Stopped,
            daemon::Runtime::Failed => Self::Failed,
            daemon::Runtime::NoGui => Self::NoGui,
            daemon::Runtime::Unverifiable => Self::Unverifiable,
        }
    }
}

#[derive(Debug, Serialize)]
pub struct StatusReport {
    pub startup: StatusStartup,
    pub runtime: StatusRuntime,
    pub detail: Vec<String>,
}

impl StatusReport {
    #[cfg_attr(target_os = "macos", allow(dead_code))]
    pub fn unmanaged() -> Self {
        Self {
            startup: StatusStartup::Unmanaged,
            runtime: StatusRuntime::Unmanaged,
            detail: Vec::new(),
        }
    }

    pub fn render_human(&self) -> String {
        let mut out = String::new();
        let _ = writeln!(out, "runtime: {}", self.runtime.as_str());
        let _ = writeln!(out, "startup: {}", self.startup.as_str());
        if !self.detail.is_empty() {
            let _ = writeln!(out, "detail:");
            for line in &self.detail {
                let _ = writeln!(out, "  {line}");
            }
        }
        out
    }
}

#[cfg(target_os = "macos")]
impl From<daemon::Inspection> for StatusReport {
    fn from(inspection: daemon::Inspection) -> Self {
        let detail = inspection
            .startup_detail
            .into_iter()
            .chain(inspection.runtime_detail)
            .collect();
        Self {
            startup: inspection.startup.into(),
            runtime: inspection.runtime.into(),
            detail,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use anyhow::anyhow;
    use chrono::TimeZone as _;
    use serde_json::json;

    #[test]
    fn check_report_serializes_expected_shape_in_utc() {
        let jobs = schedule::parse("# name: Weekly greet\n0 9 * * MON echo hi\n").unwrap();
        let expected_id = jobs[0].id.clone();
        let now = Utc.with_ymd_and_hms(2026, 4, 13, 0, 0, 0).unwrap(); // Monday
        let zone: Tz = "America/New_York".parse().unwrap();

        let report = CheckReport::from_jobs(Path::new("/tmp/crontab"), &jobs, zone, 2, now);
        let value = serde_json::to_value(&report).unwrap();

        assert_eq!(
            value,
            json!({
                "crontab": "/tmp/crontab",
                "timezone": "America/New_York",
                "jobs": [{
                    "id": expected_id,
                    "name": "Weekly greet",
                    "line": 2,
                    "schedule": "0 9 * * MON",
                    "command": "echo hi",
                    "next": [
                        "2026-04-13T13:00:00Z",
                        "2026-04-20T13:00:00Z"
                    ]
                }]
            })
        );
    }

    #[test]
    fn check_report_handles_empty_jobs_and_no_upcoming_occurrence() {
        let now = Utc.with_ymd_and_hms(2026, 4, 13, 0, 0, 0).unwrap();
        let empty = CheckReport::from_jobs(Path::new("/tmp/empty"), &[], chrono_tz::UTC, 3, now);
        assert_eq!(
            serde_json::to_value(&empty).unwrap(),
            json!({
                "crontab": "/tmp/empty",
                "timezone": "UTC",
                "jobs": []
            })
        );

        // Feb 30 never occurs.
        let jobs = schedule::parse("0 0 30 2 * echo never\n").unwrap();
        let report = CheckReport::from_jobs(Path::new("/tmp/never"), &jobs, chrono_tz::UTC, 2, now);
        let value = serde_json::to_value(&report).unwrap();
        assert_eq!(value["jobs"][0]["next"], json!([]));
    }

    #[test]
    fn history_report_serializes_populated_and_sparse_runs() {
        let full = ledger::Run {
            key: ledger::Key {
                job: "job-a".to_owned(),
                scheduled: 1_776_000_000,
            },
            command: "echo ok".to_owned(),
            state: ledger::State::Succeeded,
            terminal: Some("t1".to_owned()),
            started: Some(1_776_000_001),
            finished: Some(1_776_000_005),
            exit_code: Some(0),
            signal: None,
            output: Some("ok\n".to_owned()),
            detail: None,
        };
        let sparse = ledger::Run {
            key: ledger::Key {
                job: "job-b".to_owned(),
                scheduled: 1_776_000_060,
            },
            command: "sleep 10".to_owned(),
            state: ledger::State::Skipped,
            terminal: None,
            started: None,
            finished: None,
            exit_code: None,
            signal: None,
            output: None,
            detail: Some("previous run still live".to_owned()),
        };

        let value = serde_json::to_value(HistoryReport::from_runs(vec![full, sparse])).unwrap();
        assert_eq!(
            value,
            json!({
                "runs": [
                    {
                        "job": "job-a",
                        "scheduled": utc_timestamp(1_776_000_000),
                        "state": "succeeded",
                        "command": "echo ok",
                        "terminal": "t1",
                        "started": utc_timestamp(1_776_000_001),
                        "finished": utc_timestamp(1_776_000_005),
                        "exit_code": 0,
                        "signal": null,
                        "detail": null,
                        "output": "ok\n"
                    },
                    {
                        "job": "job-b",
                        "scheduled": utc_timestamp(1_776_000_060),
                        "state": "skipped",
                        "command": "sleep 10",
                        "terminal": null,
                        "started": null,
                        "finished": null,
                        "exit_code": null,
                        "signal": null,
                        "detail": "previous run still live",
                        "output": null
                    }
                ]
            })
        );
    }

    #[test]
    fn history_report_serializes_empty_runs() {
        let value = serde_json::to_value(HistoryReport::from_runs(Vec::new())).unwrap();
        assert_eq!(value, json!({ "runs": [] }));
    }

    #[test]
    fn status_report_serializes_unmanaged_and_human_output() {
        let report = StatusReport::unmanaged();
        assert_eq!(
            serde_json::to_value(&report).unwrap(),
            json!({
                "startup": "unmanaged",
                "runtime": "unmanaged",
                "detail": []
            })
        );
        assert_eq!(
            report.render_human(),
            "runtime: unmanaged\nstartup: unmanaged\n"
        );
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn status_report_maps_daemon_inspection_and_merges_detail() {
        let inspection = daemon::Inspection {
            startup: daemon::Startup::Enabled,
            runtime: daemon::Runtime::Failed,
            startup_detail: vec!["plist ok".to_owned()],
            runtime_detail: vec!["last exit code 1".to_owned()],
        };
        let report = StatusReport::from(inspection);
        assert_eq!(
            serde_json::to_value(&report).unwrap(),
            json!({
                "startup": "enabled",
                "runtime": "failed",
                "detail": ["plist ok", "last exit code 1"]
            })
        );
        assert_eq!(
            report.render_human(),
            "runtime: failed\nstartup: enabled\ndetail:\n  plist ok\n  last exit code 1\n"
        );
    }

    #[test]
    fn cli_error_serializes_hc_json_shape() {
        let err = CliError::new(ErrorKind::Crontab, anyhow!("line 1: bad field"));
        let value: serde_json::Value = serde_json::from_str(&err.to_json()).unwrap();
        assert_eq!(
            value,
            json!({
                "error": {
                    "kind": "crontab",
                    "message": "line 1: bad field"
                }
            })
        );
    }
}
