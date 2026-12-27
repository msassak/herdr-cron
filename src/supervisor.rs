use crate::{
    config,
    hc::{Hc, Terminal},
    ledger::{self, Completion, Key, Ledger, State},
    schedule::Job,
};
use anyhow::{Context, Result, ensure};
use chrono::{DateTime, SecondsFormat, Utc};
use chrono_tz::Tz;
use std::{
    collections::HashSet,
    fmt::Write as _,
    fs,
    io::{self, BufRead, BufReader},
    path::{Path, PathBuf},
    process::Child,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc::{self, RecvTimeoutError, SyncSender},
    },
    time::{Duration, Instant},
};

const MINUTE: i64 = 60;
const RECHECK: Duration = Duration::from_secs(10);
const RECONNECT: Duration = Duration::from_secs(5);
const SETTLE: Duration = Duration::from_millis(200);
const PRUNE_INTERVAL: Duration = Duration::from_secs(24 * 3600);

/// Crontab bytes; `None` when the file does not exist.
type Contents = Option<Vec<u8>>;

/// Where the running scheduler rereads its crontab.
pub trait Source {
    fn path(&self) -> &Path;
    fn read(&self) -> io::Result<Contents>;
    /// Waits before a confirming read so that a save in progress can finish.
    fn settle(&self);
}

pub struct CrontabFile(pub PathBuf);

impl Source for CrontabFile {
    fn path(&self) -> &Path {
        &self.0
    }
    fn read(&self) -> io::Result<Contents> {
        match fs::read(&self.0) {
            Ok(bytes) => Ok(Some(bytes)),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(error) => Err(error),
        }
    }
    fn settle(&self) {
        std::thread::sleep(SETTLE);
    }
}

/// The jobs being served and the crontab contents they came from.
pub struct Schedule {
    contents: Contents,
    jobs: Vec<Job>,
}

impl Schedule {
    pub fn new(contents: Vec<u8>, jobs: Vec<Job>) -> Self {
        Self {
            contents: Some(contents),
            jobs,
        }
    }
}

enum Review {
    Unchanged,
    Replaced(Schedule),
    Rejected(String),
}

/// Decides what to serve after a crontab read. `second` is a confirming read, called only
/// when `first` differs from the served contents.
fn review(
    current: &Schedule,
    path: &Path,
    first: io::Result<Contents>,
    second: impl FnOnce() -> io::Result<Contents>,
) -> Review {
    let unreadable =
        |error: io::Error| Review::Rejected(format!("read {}: {error}", path.display()));
    let contents = match first {
        Ok(contents) if contents == current.contents => return Review::Unchanged,
        Ok(contents) => contents,
        Err(error) => return unreadable(error),
    };
    match second() {
        Ok(again) if again == contents => {}
        Ok(_) => return Review::Unchanged, // Still being written; look again next wake.
        Err(error) => return unreadable(error),
    }
    match contents {
        None => Review::Replaced(Schedule {
            contents: None,
            jobs: Vec::new(),
        }),
        Some(bytes) => match config::parse_crontab(path, &bytes) {
            Ok(jobs) => Review::Replaced(Schedule::new(bytes, jobs)),
            Err(error) => Review::Rejected(format!("{error:#}")),
        },
    }
}

/// Counts job identities in `new` but not `old`, and in `old` but not `new`.
fn changes(old: &[Job], new: &[Job]) -> (usize, usize) {
    let ids = |jobs: &[Job]| {
        jobs.iter()
            .map(|job| job.id.clone())
            .collect::<HashSet<_>>()
    };
    let (old, new) = (ids(old), ids(new));
    (new.difference(&old).count(), old.difference(&new).count())
}

/// Rereads the crontab and returns the schedule to serve next. An unusable crontab
/// warns on every call until it is fixed.
fn refresh(current: Schedule, source: &impl Source) -> Schedule {
    let path = source.path();
    let second = || {
        source.settle();
        source.read()
    };
    match review(&current, path, source.read(), second) {
        Review::Unchanged => current,
        Review::Rejected(message) => {
            log::warn!(
                "{message}; still serving the previous crontab ({} job(s))",
                current.jobs.len()
            );
            current
        }
        Review::Replaced(next) => {
            let (added, removed) = changes(&current.jobs, &next.jobs);
            if next.contents.is_none() {
                log::warn!("crontab {} not found; serving 0 jobs", path.display());
            } else {
                log::info!(
                    "reloaded crontab {}: {} job(s), {added} added, {removed} removed",
                    path.display(),
                    next.jobs.len()
                );
            }
            next
        }
    }
}

trait Core {
    fn list(&self, owner: &str) -> Result<Vec<Terminal>>;
    fn launch(&self, owner: &str, occurrence: &str, command: &str, cwd: &Path) -> Result<String>;
    fn read(&self, address: &str) -> Result<String>;
    fn remove(&self, address: &str) -> Result<()>;
}

impl Core for Hc {
    fn list(&self, owner: &str) -> Result<Vec<Terminal>> {
        self.list(owner)
    }
    fn launch(&self, owner: &str, occurrence: &str, command: &str, cwd: &Path) -> Result<String> {
        self.launch(owner, occurrence, command, cwd)
    }
    fn read(&self, address: &str) -> Result<String> {
        self.read(address)
    }
    fn remove(&self, address: &str) -> Result<()> {
        self.remove(address)
    }
}

fn run_message(
    status: &str,
    scheduled: i64,
    command: &str,
    terminal: Option<&str>,
    outcome: Option<&str>,
) -> String {
    let scheduled = DateTime::from_timestamp(scheduled, 0).map_or_else(
        || scheduled.to_string(),
        |time| time.to_rfc3339_opts(SecondsFormat::Secs, true),
    );
    let mut line = format!("{status} (scheduled {scheduled}");
    if let Some(terminal) = terminal {
        let _ = write!(line, ", terminal {terminal}");
    }
    if let Some(outcome) = outcome {
        let _ = write!(line, ", {outcome}");
    }
    line.push_str("): ");
    for c in command.chars() {
        if c.is_control() {
            line.extend(c.escape_debug());
        } else {
            line.push(c);
        }
    }
    line
}

fn completion_message(scheduled: i64, command: &str, result: &Completion<'_>) -> String {
    let outcome = match (result.signal, result.exit_code) {
        (Some(signal), _) => format!("signal {signal}"),
        (None, Some(code)) => format!("exit {code}"),
        (None, None) => "no exit status".into(),
    };
    run_message(
        result.state.as_str(),
        scheduled,
        command,
        Some(result.terminal),
        Some(&outcome),
    )
}

fn reconcile(db: &Ledger, core: &impl Core, owner: &str, now: i64) -> Result<HashSet<String>> {
    let terminals = core.list(owner)?;
    let mut seen = HashSet::new();
    for terminal in &terminals {
        ensure!(
            seen.insert(terminal.occurrence.as_str()),
            "multiple terminals claim occurrence {}",
            terminal.occurrence
        );
    }
    let mut busy = HashSet::new();
    for terminal in &terminals {
        let Some(key) = Key::from_label(&terminal.occurrence) else {
            continue;
        };
        let Some(run) = db.get(&key)? else {
            continue; // A label alone does not authorize removal.
        };
        ensure!(
            run.terminal
                .as_deref()
                .is_none_or(|s| s == terminal.address),
            "terminal address changed for occurrence {}",
            key.label()
        );
        if !terminal.finished {
            busy.insert(key.job.clone());
            if matches!(run.state, State::Launching | State::Unknown) && run.output.is_none() {
                db.running(&key, &terminal.address)?;
            }
        } else if run.state != State::Skipped {
            if run.output.is_none() {
                let output = match core.read(&terminal.address) {
                    Ok(output) => output,
                    Err(error) => {
                        log::warn!("collect {}: {error:#}", terminal.address);
                        continue;
                    }
                };
                let (state, detail) = match (terminal.exit_code, terminal.signal) {
                    (Some(0), None) => (State::Succeeded, None),
                    (Some(_), _) | (None, Some(_)) => (State::Failed, None),
                    (None, None) => (State::Unknown, Some("core reported no exit status")),
                };
                let result = Completion {
                    state,
                    terminal: &terminal.address,
                    finished: terminal.finished_ms.map_or(now, |ms| ms.div_euclid(1000)),
                    exit_code: terminal.exit_code,
                    signal: terminal.signal,
                    output: &output,
                    detail,
                };
                let message = completion_message(key.scheduled, &run.command, &result);
                db.collect(&key, result)?;
                match state {
                    State::Succeeded => log::info!("{message}"),
                    State::Failed => log::error!("{message}"),
                    _ => log::warn!("{message}"),
                }
            }
            // If the process died after persisting output, this is safe to retry.
            if let Err(error) = core.remove(&terminal.address) {
                log::warn!("remove {}: {error:#}", terminal.address);
            }
        }
    }
    for run in db.active()? {
        if !seen.contains(run.key.label().as_str()) {
            db.unknown(&run.key, now, "no matching terminal in core; not retried")?;
        }
    }
    Ok(busy)
}

struct Dispatch<'a> {
    db: &'a Ledger,
    cwd: &'a Path,
    owner: &'a str,
    zone: Tz,
}

impl Dispatch<'_> {
    fn minute(
        &self,
        core: &impl Core,
        scheduled: i64,
        jobs: &[Job],
        busy: &HashSet<String>,
        stop: &AtomicBool,
    ) -> Result<()> {
        let instant =
            DateTime::from_timestamp(scheduled, 0).context("invalid scheduled instant")?;
        for job in jobs.iter().filter(|job| job.matches(instant, self.zone)) {
            if stop.load(Ordering::Relaxed) {
                break;
            }
            let key = Key {
                job: job.id.clone(),
                scheduled,
            };
            let overlap = busy.contains(&job.id);
            if self
                .db
                .claim(&key, &job.command, Utc::now().timestamp(), overlap)?
            {
                match core.launch(self.owner, &key.label(), &job.command, self.cwd) {
                    Ok(address) => {
                        self.db.running(&key, &address)?;
                        log::info!(
                            "{}",
                            run_message("started", scheduled, &job.command, Some(&address), None)
                        );
                    }
                    Err(error) => {
                        // The request may have reached core. Keep the claim and reconcile.
                        let message =
                            run_message("launch unconfirmed", scheduled, &job.command, None, None);
                        log::warn!("{message}; {error:#}");
                    }
                }
            }
        }
        Ok(())
    }
}

// The event contents are not authoritative; every wake triggers a fresh list.
struct Events {
    child: Child,
    closed: Arc<AtomicBool>,
}

impl Events {
    fn start(core: &Hc, owner: &str, wake: SyncSender<()>) -> Result<Self> {
        let mut child = core.events(owner)?;
        let stdout = child.stdout.take().expect("event stdout is piped");
        let stderr = child.stderr.take().expect("event stderr is piped");
        std::thread::spawn(move || {
            for bytes in BufReader::new(stderr).split(b'\n').map_while(Result::ok) {
                let line = String::from_utf8_lossy(&bytes);
                if !line.trim_end().is_empty() {
                    log::warn!("hc events: {}", line.trim_end());
                }
            }
        });
        let closed = Arc::new(AtomicBool::new(false));
        let reader_closed = Arc::clone(&closed);
        std::thread::spawn(move || {
            let mut reader = BufReader::new(stdout);
            let mut line = Vec::new();
            while reader.read_until(b'\n', &mut line).is_ok_and(|n| n > 0) {
                let _ = wake.try_send(());
                line.clear();
            }
            reader_closed.store(true, Ordering::Release);
            let _ = wake.try_send(());
        });
        Ok(Self { child, closed })
    }
}

impl Drop for Events {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn minute_at(now: i64) -> i64 {
    now.div_euclid(MINUTE) * MINUTE
}

fn report_gap(previous: i64, current: i64) {
    if current - previous > MINUTE {
        log::info!(
            "skipped {} elapsed schedule minute(s); no catch-up",
            (current - previous) / MINUTE - 1
        );
    }
}

pub fn serve(
    core: &Hc,
    state_dir: &Path,
    cwd: &Path,
    schedule: Schedule,
    source: &impl Source,
    zone: Tz,
    retention: crate::config::HistoryRetention,
) -> Result<()> {
    let _lock = ledger::serve_lock(state_dir)?;
    let db = Ledger::open(state_dir)?;
    let owner = db.owner()?;
    let dispatch = Dispatch {
        db: &db,
        cwd,
        owner: &owner,
        zone,
    };
    let mut schedule = schedule;
    let (wake, inbox) = mpsc::sync_channel(1);
    let stopping = Arc::new(AtomicBool::new(false));
    let stop = Arc::clone(&stopping);
    let wake_on_stop = wake.clone();
    ctrlc::set_handler(move || {
        stop.store(true, Ordering::Relaxed);
        let _ = wake_on_stop.try_send(());
    })
    .context("install shutdown handler")?;

    // The current minute predates this process: only future minutes are due.
    let mut cursor = minute_at(Utc::now().timestamp());
    if let Some(previous) = db.last_minute()? {
        report_gap(previous, cursor + MINUTE);
        cursor = cursor.max(previous);
    }
    db.remember_minute(cursor)?;
    log::info!(
        "serving {} job(s) in {zone}; state: {}",
        schedule.jobs.len(),
        state_dir.display()
    );

    let mut events: Option<Events> = None;
    let mut retry_at = Instant::now();
    let mut next_prune = Instant::now();
    let mut last_core_error = None;
    while !stopping.load(Ordering::Relaxed) {
        if Instant::now() >= next_prune {
            match db.prune(retention, Utc::now().timestamp()) {
                Ok(0) => {}
                Ok(n) => log::info!("pruned {n} old run(s) from history"),
                Err(error) => log::warn!("prune history: {error:#}"),
            }
            next_prune = Instant::now() + PRUNE_INTERVAL;
        }
        if events
            .as_ref()
            .is_some_and(|e| e.closed.load(Ordering::Acquire))
        {
            events = None;
        }
        if events.is_none() && Instant::now() >= retry_at {
            match Events::start(core, &owner, wake.clone()) {
                Ok(listener) => events = Some(listener),
                Err(error) => log::warn!("watch core: {error:#}"),
            }
            retry_at = Instant::now() + RECONNECT;
        }
        // Before dispatch, so an edit saved before a minute boundary applies to that minute.
        schedule = refresh(schedule, source);
        let now = Utc::now().timestamp();
        let minute = minute_at(now);
        match reconcile(&db, core, &owner, now) {
            Ok(busy) => {
                last_core_error = None;
                // Dispatch the current minute only, even if reconciliation crossed a boundary.
                let current = minute_at(Utc::now().timestamp());
                if current > cursor {
                    report_gap(cursor, current);
                    dispatch.minute(core, current, &schedule.jobs, &busy, &stopping)?;
                    db.remember_minute(current)?;
                    cursor = current;
                }
            }
            Err(error) => {
                let message = format!("{error:#}");
                if last_core_error.as_ref() != Some(&message) {
                    log::warn!("reconcile core (dispatch paused): {message}");
                    last_core_error = Some(message);
                }
                // No dispatch without a fresh view of existing runs.
                if minute > cursor {
                    report_gap(cursor, minute);
                    log::warn!("skipped schedule minute {minute}: core state unavailable");
                    db.remember_minute(minute)?;
                    cursor = minute;
                }
            }
        }
        let ms = Utc::now().timestamp_millis();
        let until_minute = Duration::from_millis((60_000 - ms.rem_euclid(60_000)) as u64);
        match inbox.recv_timeout(RECHECK.min(until_minute)) {
            Ok(()) | Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => break,
        }
    }
    log::info!("stopped; jobs already running continue");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::{Cell, RefCell};

    #[test]
    fn start_log_shows_the_command_time_and_terminal_on_one_line() {
        let message = run_message("started", 60, "echo \"Hello world\"", Some("t3g"), None);
        assert_eq!(
            message,
            "started (scheduled 1970-01-01T00:01:00Z, terminal t3g): echo \"Hello world\""
        );
        let message = run_message("started", 60, "echo 'a\nb\u{1b}'", Some("t3g"), None);
        assert!(message.ends_with(r"echo 'a\nb\u{1b}'"));
    }

    #[test]
    fn completion_log_shows_the_result_but_not_the_job_output() {
        for (state, exit_code, signal, outcome) in [
            (State::Succeeded, Some(0), None, "exit 0"),
            (State::Failed, Some(7), None, "exit 7"),
            (State::Failed, None, Some(15), "signal 15"),
            (State::Unknown, None, None, "no exit status"),
        ] {
            let result = Completion {
                state,
                terminal: "t3g",
                finished: 61,
                exit_code,
                signal,
                output: "private job output",
                detail: None,
            };
            assert_eq!(
                completion_message(60, "echo example", &result),
                format!(
                    "{} (scheduled 1970-01-01T00:01:00Z, terminal t3g, {outcome}): echo example",
                    state.as_str()
                )
            );
        }
    }

    #[derive(Default)]
    struct Fake {
        terminals: RefCell<Vec<Terminal>>,
        launched: Cell<usize>,
        fail_read: Cell<bool>,
        removed: RefCell<Vec<String>>,
    }

    impl Core for Fake {
        fn list(&self, _: &str) -> Result<Vec<Terminal>> {
            Ok(self.terminals.borrow().clone())
        }
        fn launch(&self, _: &str, _: &str, _: &str, _: &Path) -> Result<String> {
            self.launched.set(self.launched.get() + 1);
            anyhow::bail!("ambiguous reply")
        }
        fn read(&self, _: &str) -> Result<String> {
            ensure!(!self.fail_read.get(), "read failed");
            Ok("transcript".into())
        }
        fn remove(&self, address: &str) -> Result<()> {
            self.removed.borrow_mut().push(address.into());
            self.terminals.borrow_mut().retain(|t| t.address != address);
            Ok(())
        }
    }

    fn terminal(key: &Key, finished: bool) -> Terminal {
        Terminal {
            address: "t7".into(),
            occurrence: key.label(),
            finished,
            exit_code: finished.then_some(7),
            signal: None,
            finished_ms: finished.then_some(65_000),
        }
    }

    #[test]
    fn adopts_then_collects_after_restart_and_keeps_terminal_on_read_failure() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let key = Key {
            job: "job".into(),
            scheduled: 60,
        };
        Ledger::open(dir.path())?.claim(&key, "command", 60, false)?;
        let db = Ledger::open(dir.path())?;
        let core = Fake::default();
        core.terminals.borrow_mut().push(terminal(&key, false));
        assert!(reconcile(&db, &core, "owner", 62)?.contains("job"));
        assert_eq!(db.get(&key)?.unwrap().terminal.as_deref(), Some("t7"));
        core.terminals.replace(vec![terminal(&key, true)]);
        core.fail_read.set(true);
        assert!(reconcile(&db, &core, "owner", 66)?.is_empty());
        assert!(core.removed.borrow().is_empty());
        core.fail_read.set(false);
        reconcile(&db, &core, "owner", 67)?;
        let run = db.get(&key)?.unwrap();
        assert_eq!(run.state, State::Failed);
        assert_eq!(run.finished, Some(65));
        assert_eq!(run.output.as_deref(), Some("transcript"));
        assert_eq!(*core.removed.borrow(), ["t7"]);
        Ok(())
    }

    #[test]
    #[ignore = "requires installed hc; starts a private local core"]
    fn real_core_recovers_and_collects_two_runs() -> Result<()> {
        use std::{fs, os::unix::fs::PermissionsExt, path::PathBuf, process::Command};

        struct PrivateCore(PathBuf);
        impl Drop for PrivateCore {
            fn drop(&mut self) {
                let _ = Command::new(&self.0).args(["server", "stop"]).output();
            }
        }

        fn shell_quote(path: &Path) -> String {
            format!("'{}'", path.display().to_string().replace('\'', "'\\''"))
        }

        let dir = tempfile::Builder::new()
            .prefix("cron-hc-")
            .tempdir_in("/tmp")?;
        let wrapper = dir.path().join("private-hc");
        let mut script = String::from("#!/bin/sh\nunset HC_TERMINAL_ID\n");
        for (key, name) in [
            ("HC_SOCKET", "core.sock"),
            ("HC_SESSION", "session"),
            ("XDG_CONFIG_HOME", "config"),
            ("XDG_STATE_HOME", "state"),
            ("XDG_DATA_HOME", "data"),
            ("XDG_CACHE_HOME", "cache"),
            ("XDG_RUNTIME_DIR", "runtime"),
        ] {
            let value = if key == "HC_SESSION" {
                dir.path()
                    .file_name()
                    .unwrap()
                    .to_string_lossy()
                    .into_owned()
            } else {
                shell_quote(&dir.path().join(name))
            };
            script.push_str(&format!("export {key}={value}\n"));
        }
        script.push_str("exec hc \"$@\"\n");
        fs::write(&wrapper, script)?;
        fs::set_permissions(&wrapper, fs::Permissions::from_mode(0o700))?;
        let private = PrivateCore(wrapper.clone());
        let result = Command::new(&private.0)
            .args(["server", "start"])
            .output()?;
        ensure!(result.status.success(), "private core startup: {result:?}");
        let work = dir.path();
        let state = work.join("scheduler");
        let core = Hc::new(wrapper.into_os_string());
        let long = Key {
            job: "long".into(),
            scheduled: 60,
        };
        let short = Key {
            job: "short".into(),
            scheduled: 60,
        };
        let (owner, long_t, short_t) = {
            let _lock = ledger::serve_lock(&state)?;
            let db = Ledger::open(&state)?;
            let owner = db.owner()?;
            let start = |key: &Key, command: &str| {
                ensure!(db.claim(key, command, 60, false)?, "expected a new claim");
                core.launch(&owner, &key.label(), command, work)
            };
            let long_t = start(&long, "read -r input; echo long-output")?;
            let short_t = start(&short, "echo short-output; exit 7")?;
            // Lose both launch addresses before recording them.
            (owner, long_t, short_t)
        };
        let _lock = ledger::serve_lock(&state)?;
        let db = Ledger::open(&state)?;
        assert!(reconcile(&db, &core, &owner, 61)?.contains("long"));
        assert_eq!(
            db.get(&long)?.unwrap().terminal.as_deref(),
            Some(long_t.as_str())
        );
        assert!(!db.claim(&long, "duplicate", 62, false)?);
        let keys = Command::new(&private.0)
            .args(["keys", &long_t, "enter"])
            .output()?;
        ensure!(keys.status.success(), "release long terminal: {keys:?}");
        if core
            .list(&owner)?
            .iter()
            .any(|terminal| terminal.address == short_t)
        {
            let result = Command::new(&private.0)
                .args(["wait", "--json", "--timeout", "5", &short_t])
                .output()?;
            let value: serde_json::Value = serde_json::from_slice(&result.stdout)?;
            assert_eq!(value["exit_code"], 7, "{result:?}");
        }
        let result = Command::new(&private.0)
            .args(["wait", "--json", "--timeout", "5", &long_t])
            .output()?;
        let value: serde_json::Value = serde_json::from_slice(&result.stdout)?;
        assert_eq!(value["exit_code"], 0, "{result:?}");
        reconcile(&db, &core, &owner, 63)?;
        let long = db.get(&long)?.unwrap();
        let short = db.get(&short)?.unwrap();
        assert_eq!(long.state, State::Succeeded);
        assert!(long.output.unwrap().contains("long-output"));
        assert_eq!(short.exit_code, Some(7));
        assert!(short.output.unwrap().contains("short-output"));
        assert!(core.list(&owner)?.is_empty());
        Ok(())
    }

    fn schedule(text: &str) -> Schedule {
        let jobs = crate::schedule::parse(text).unwrap();
        Schedule::new(text.into(), jobs)
    }

    fn found(text: &str) -> io::Result<Contents> {
        Ok(Some(text.into()))
    }

    fn not_called() -> io::Result<Contents> {
        panic!("confirming read not expected")
    }

    fn path() -> &'static Path {
        Path::new("/cron/crontab")
    }

    #[test]
    fn review_ignores_unchanged_and_half_written_contents() {
        let current = schedule("* * * * * a\n");
        assert!(matches!(
            review(&current, path(), found("* * * * * a\n"), not_called),
            Review::Unchanged
        ));
        assert!(matches!(
            review(&current, path(), found("* * * * * b\n"), || found(
                "* * * * * b\n* *"
            )),
            Review::Unchanged
        ));
    }

    #[test]
    fn review_replaces_on_a_valid_change_and_counts_identities() {
        let current = schedule("* * * * * a\n* * * * * b\n");
        let text = "* * * * * b\n0 * * * * c\n0 * * * * d\n";
        let Review::Replaced(next) = review(&current, path(), found(text), || found(text)) else {
            panic!("expected a reload");
        };
        assert_eq!(next.jobs.len(), 3);
        assert_eq!(changes(&current.jobs, &next.jobs), (2, 1));
        assert!(matches!(
            review(&next, path(), found(text), not_called),
            Review::Unchanged
        ));
    }

    #[test]
    fn invalid_or_unreadable_crontab_keeps_the_schedule_and_is_rejected_every_time() {
        let current = schedule("* * * * * a\n");
        let bad = "61 * * * * a\n";
        for _ in 0..2 {
            let Review::Rejected(message) = review(&current, path(), found(bad), || found(bad))
            else {
                panic!("expected a rejection");
            };
            assert!(
                message.contains("/cron/crontab") && message.contains("line 1: minute field"),
                "{message}"
            );
        }
        let Review::Rejected(message) = review(
            &current,
            path(),
            Err(io::Error::from(io::ErrorKind::PermissionDenied)),
            not_called,
        ) else {
            panic!("expected a rejection");
        };
        assert!(message.starts_with("read /cron/crontab: "), "{message}");
        let good = "0 * * * * b\n";
        assert!(matches!(
            review(&current, path(), found(good), || found(good)),
            Review::Replaced(_)
        ));
    }

    #[test]
    fn deleted_crontab_serves_no_jobs() {
        let current = schedule("* * * * * a\n");
        let Review::Replaced(next) = review(&current, path(), Ok(None), || Ok(None)) else {
            panic!("expected a reload");
        };
        assert!(next.jobs.is_empty());
        assert!(matches!(
            review(&next, path(), Ok(None), not_called),
            Review::Unchanged
        ));
        assert!(matches!(
            review(&next, path(), found(""), || found("")),
            Review::Replaced(_)
        ));
    }

    struct FakeSource(RefCell<Vec<io::Result<Contents>>>);

    impl Source for FakeSource {
        fn path(&self) -> &Path {
            path()
        }
        fn read(&self) -> io::Result<Contents> {
            self.0.borrow_mut().remove(0)
        }
        fn settle(&self) {}
    }

    #[test]
    fn edited_crontab_dispatches_the_new_jobs_only() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let db = Ledger::open(dir.path())?;
        let core = Fake::default();
        let dispatch = Dispatch {
            db: &db,
            cwd: dir.path(),
            owner: "owner",
            zone: chrono_tz::UTC,
        };
        let old = schedule("* * * * * old\n");
        let old_id = old.jobs[0].id.clone();
        let text = "* * * * * new\n";
        let source = FakeSource(RefCell::new(vec![found(text), found(text)]));
        let current = refresh(old, &source);
        assert!(source.0.borrow().is_empty());
        let stop = AtomicBool::new(false);
        dispatch.minute(&core, 60, &current.jobs, &HashSet::new(), &stop)?;
        assert_eq!(core.launched.get(), 1);
        let key = |job: &str| Key {
            job: job.into(),
            scheduled: 60,
        };
        assert!(db.get(&key(&current.jobs[0].id))?.is_some());
        assert!(db.get(&key(&old_id))?.is_none());
        Ok(())
    }

    #[test]
    fn rejected_crontab_keeps_dispatching_the_previous_jobs() {
        let old = schedule("* * * * * old\n");
        let bad = "nonsense\n";
        let source = FakeSource(RefCell::new(vec![found(bad), found(bad)]));
        let current = refresh(old, &source);
        assert_eq!(current.jobs[0].command, "old");
        assert_eq!(current.contents.as_deref(), Some(&b"* * * * * old\n"[..]));
    }

    #[test]
    fn skips_overlap_and_never_retries_an_ambiguous_occurrence() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let db = Ledger::open(dir.path())?;
        let core = Fake::default();
        let jobs = crate::schedule::parse("* * * * * example")?;
        let dispatch = Dispatch {
            db: &db,
            cwd: dir.path(),
            owner: "owner",
            zone: chrono_tz::UTC,
        };
        let stop = AtomicBool::new(false);
        let job = jobs[0].id.clone();
        dispatch.minute(&core, 60, &jobs, &HashSet::from([job.clone()]), &stop)?;
        assert_eq!(
            db.get(&Key {
                job: job.clone(),
                scheduled: 60
            })?
            .unwrap()
            .state,
            State::Skipped
        );
        let busy = reconcile(&db, &core, "owner", 120)?;
        dispatch.minute(&core, 120, &jobs, &busy, &stop)?;
        reconcile(&db, &core, "owner", 121)?;
        dispatch.minute(&core, 120, &jobs, &busy, &stop)?;
        assert_eq!(core.launched.get(), 1);
        assert_eq!(
            db.get(&Key {
                job,
                scheduled: 120
            })?
            .unwrap()
            .state,
            State::Unknown
        );
        Ok(())
    }
}
