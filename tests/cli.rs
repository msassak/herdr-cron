use std::{fs, path::Path, process::Command};

fn cli(home: &Path) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_herdr-cron"));
    command.env("HOME", home).env_remove("TZ");
    for key in [
        "XDG_CONFIG_HOME",
        "XDG_STATE_HOME",
        "XDG_RUNTIME_DIR",
        "HERDR_CRON_HC",
        "HC_SOCKET",
        "HC_SESSION",
        "HC_TERMINAL_ID",
    ] {
        command.env_remove(key);
    }
    command
}

#[test]
fn init_creates_a_working_schedule_in_the_xdg_config_directory() -> anyhow::Result<()> {
    let home = tempfile::tempdir()?;
    let xdg = home.path().join("config");
    let dir = xdg.join("herdr-cron");
    let init = || {
        cli(home.path())
            .env("XDG_CONFIG_HOME", &xdg)
            .arg("init")
            .output()
    };
    let result = init()?;
    assert!(result.status.success(), "{result:?}");
    let report = String::from_utf8(result.stdout)?;
    assert!(
        report.contains("Next: preview the schedule with `herdr-cron check`."),
        "{report}"
    );
    assert!(report.contains("herdr-cron daemon install"), "{report}");
    let config = dir.join("config.toml");
    let crontab = dir.join("crontab");
    assert!(config.is_file());
    assert_eq!(
        fs::read_to_string(&crontab)?,
        "*/5 * * * * echo \"Hello world\"\n"
    );
    assert!(!home.path().join(".config").exists());
    assert!(!home.path().join(".local/state").exists());

    let check = cli(home.path())
        .env("XDG_CONFIG_HOME", &xdg)
        .args(["check", "--timezone", "UTC", "--next", "1"])
        .output()?;
    assert!(check.status.success(), "{check:?}");
    let report = String::from_utf8(check.stdout)?;
    assert!(report.contains("echo \"Hello world\""));
    let next = chrono::DateTime::parse_from_rfc3339(report.lines().last().unwrap().trim())?;
    assert_eq!(next.timestamp() % 300, 0);

    fs::write(&config, "# custom config\n")?;
    fs::write(&crontab, "# custom crontab\n")?;
    let result = init()?;
    assert!(result.status.success(), "{result:?}");
    let report = String::from_utf8(result.stdout)?;
    assert!(report.contains("No files changed."), "{report}");
    assert_eq!(fs::read_to_string(config)?, "# custom config\n");
    assert_eq!(fs::read_to_string(crontab)?, "# custom crontab\n");
    Ok(())
}

#[test]
fn init_leaves_both_paths_alone_if_either_exists() -> anyhow::Result<()> {
    for (existing, missing) in [("config.toml", "crontab"), ("crontab", "config.toml")] {
        let home = tempfile::tempdir()?;
        let dir = home.path().join(".config/herdr-cron");
        fs::create_dir_all(&dir)?;
        fs::write(dir.join(existing), "existing contents\n")?;
        let result = cli(home.path()).arg("init").output()?;
        assert!(result.status.success(), "{result:?}");
        assert_eq!(
            fs::read_to_string(dir.join(existing))?,
            "existing contents\n"
        );
        assert!(!dir.join(missing).exists());
    }
    Ok(())
}

#[test]
fn init_does_not_follow_a_dangling_symlink() -> anyhow::Result<()> {
    let home = tempfile::tempdir()?;
    let dir = home.path().join(".config/herdr-cron");
    fs::create_dir_all(&dir)?;
    let target = home.path().join("missing");
    let crontab = dir.join("crontab");
    std::os::unix::fs::symlink(&target, &crontab)?;
    let result = cli(home.path()).arg("init").output()?;
    assert!(result.status.success(), "{result:?}");
    assert_eq!(fs::read_link(crontab)?, target);
    assert!(!target.exists());
    assert!(!dir.join("config.toml").exists());
    Ok(())
}

#[test]
fn check_lists_upcoming_runs_in_selected_zone() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let crontab = dir.path().join("crontab");
    fs::write(&crontab, "# sample\n*/15 * * * MON-FRI echo hello\n")?;
    let result = cli(dir.path())
        .args(["check", "--timezone", "UTC", "--next", "1"])
        .arg(crontab)
        .output()?;
    assert!(result.status.success(), "{:?}", result);
    let output = String::from_utf8(result.stdout)?;
    assert!(output.contains("line 2: */15 * * * MON-FRI  echo hello"));
    let instant = chrono::DateTime::parse_from_rfc3339(output.lines().last().unwrap().trim())?;
    assert_eq!(instant.timestamp() % 900, 0);
    assert_eq!(instant.offset().local_minus_utc(), 0);
    Ok(())
}

#[test]
fn check_reports_line_and_field_without_creating_state() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let crontab = dir.path().join("crontab");
    let state_dir = dir.path().join("state");
    fs::write(&crontab, "# sample\n61 * * * * echo hello\n")?;
    let result = cli(dir.path())
        .args(["check", "--state-dir"])
        .arg(&state_dir)
        .arg(crontab)
        .output()?;
    assert!(!result.status.success());
    let error = String::from_utf8(result.stderr)?;
    assert!(error.contains("line 2: minute field"), "{error}");
    assert!(!state_dir.exists());
    Ok(())
}

#[test]
fn serve_prefixes_every_line_of_a_startup_error() -> anyhow::Result<()> {
    let home = tempfile::tempdir()?;
    let crontab = home.path().join("missing\ncrontab");
    let result = cli(home.path())
        .env_remove("RUST_LOG")
        .args(["serve", "--timezone", "UTC"])
        .arg(crontab)
        .output()?;
    assert!(!result.status.success(), "{result:?}");
    assert!(result.stdout.is_empty(), "{result:?}");
    let logs = String::from_utf8(result.stderr)?;
    assert_eq!(logs.lines().count(), 2, "{logs}");
    for line in logs.lines() {
        let (timestamp, message) = line.split_once(' ').unwrap();
        let timestamp = chrono::DateTime::parse_from_rfc3339(timestamp)?;
        assert_eq!(timestamp.offset().local_minus_utc(), 0);
        assert!(message.starts_with("herdr-cron ERROR: "), "{line}");
    }
    Ok(())
}

#[test]
fn explicit_history_path_works_without_state_or_valid_settings() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let state_dir = dir.path().join("state");
    let config = dir.path().join(".config/herdr-cron");
    fs::create_dir_all(&config)?;
    fs::write(config.join("config.toml"), "not valid TOML")?;
    let result = cli(dir.path())
        .args(["history", "--state-dir"])
        .arg(&state_dir)
        .output()?;
    assert!(result.status.success(), "{:?}", result);
    assert_eq!(result.stdout, b"No runs recorded.\n");
    assert!(!state_dir.exists());
    Ok(())
}

#[test]
fn check_uses_configured_crontab_without_requiring_hc() -> anyhow::Result<()> {
    let home = tempfile::tempdir()?;
    let config = home.path().join(".config/herdr-cron");
    fs::create_dir_all(&config)?;
    fs::write(
        config.join("config.toml"),
        "crontab = \"weekly.tab\"\ntimezone = \"UTC\"\nhc = \"not-installed/hc\"\n",
    )?;
    fs::write(config.join("weekly.tab"), "0 9 * * MON echo weekly-job\n")?;
    let result = cli(home.path()).args(["check", "--next", "1"]).output()?;
    assert!(result.status.success(), "{result:?}");
    let output = String::from_utf8(result.stdout)?;
    assert!(output.contains("1 job(s) · UTC"));
    assert!(output.contains("line 1: 0 9 * * MON  echo weekly-job"));
    Ok(())
}

#[test]
fn history_does_not_need_a_crontab_or_timezone() -> anyhow::Result<()> {
    let home = tempfile::tempdir()?;
    let config = home.path().join(".config/herdr-cron");
    fs::create_dir_all(&config)?;
    fs::write(config.join("config.toml"), "state_dir = \"runtime\"\n")?;
    let result = cli(home.path())
        .env("TZ", "bad-zone")
        .arg("history")
        .output()?;
    assert!(result.status.success(), "{result:?}");
    assert_eq!(result.stdout, b"No runs recorded.\n");
    assert!(!config.join("runtime").exists());
    Ok(())
}

#[test]
fn daemon_restart_keeps_the_scheduler_when_the_crontab_is_invalid() -> anyhow::Result<()> {
    let home = tempfile::tempdir()?;
    let config = home.path().join(".config/herdr-cron");
    fs::create_dir_all(&config)?;
    fs::write(config.join("crontab"), "61 * * * * echo invalid\n")?;
    let result = cli(home.path())
        .env("TZ", "UTC")
        .args(["daemon", "restart"])
        .output()?;
    assert!(!result.status.success(), "{result:?}");
    let error = String::from_utf8(result.stderr)?;
    assert!(
        error.contains("not restarted") && error.contains("line 1: minute field"),
        "{error}"
    );
    Ok(())
}

#[test]
fn doctor_reports_missing_agent_without_starting_core_or_creating_files() -> anyhow::Result<()> {
    use std::os::unix::fs::PermissionsExt as _;

    let home = tempfile::tempdir()?;
    let config = home.path().join(".config/herdr-cron");
    let hc = home.path().join("hc");
    fs::create_dir_all(&config)?;
    fs::write(
        config.join("crontab"),
        "* * * * * echo this-command-must-stay-private\n",
    )?;
    fs::write(&hc, "#!/bin/sh\n: > \"$HOME/hc-ran\"\nexit 1\n")?;
    fs::set_permissions(&hc, fs::Permissions::from_mode(0o700))?;
    let result = cli(home.path())
        .env("HERDR_CRON_HC", &hc)
        .env("TZ", "UTC")
        .arg("doctor")
        .output()?;
    assert!(!result.status.success(), "{result:?}");
    let report = String::from_utf8(result.stdout)?;
    let expected_missing = if cfg!(target_os = "macos") {
        "LaunchAgent not installed"
    } else {
        "systemd user unit not installed"
    };
    assert!(
        report.contains(expected_missing) || report.contains("no supported user service manager"),
        "{report}"
    );
    // Test binaries live in Cargo's target directory.
    assert!(report.contains("build output"), "{report}");
    assert!(!report.contains('\x1b'));
    assert!(!result.stderr.contains(&0x1b));
    assert!(!report.contains("this-command-must-stay-private"));
    assert!(!home.path().join("hc-ran").exists());
    assert!(!home.path().join(".local/state").exists());
    assert!(!home.path().join("Library").exists());
    Ok(())
}

#[test]
#[ignore = "slow: waits for the supervisor's 10 s crontab polls"]
fn serve_reloads_a_valid_crontab_and_warns_until_an_invalid_one_is_fixed() -> anyhow::Result<()> {
    use std::{
        os::unix::fs::PermissionsExt,
        process::Stdio,
        time::{Duration, Instant},
    };

    struct Running(std::process::Child);
    impl Drop for Running {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }

    fn wait_for(log: &Path, done: impl Fn(&str) -> bool) -> anyhow::Result<String> {
        let deadline = Instant::now() + Duration::from_secs(30);
        loop {
            let text = fs::read_to_string(log)?;
            if done(&text) {
                return Ok(text);
            }
            anyhow::ensure!(Instant::now() < deadline, "timed out; log:\n{text}");
            std::thread::sleep(Duration::from_millis(200));
        }
    }

    const WARNING: &str = "still serving the previous crontab (1 job(s))";
    let home = tempfile::tempdir()?;
    let hc = home.path().join("fake-hc");
    fs::write(
        &hc,
        "#!/bin/sh\ncase \"$1\" in\n  ls) echo '{\"terminals\":[]}' ;;\n  events) exec sleep 600 ;;\n  *) exit 1 ;;\nesac\n",
    )?;
    fs::set_permissions(&hc, fs::Permissions::from_mode(0o700))?;
    let crontab = home.path().join("crontab");
    // January 1 at midnight: never due during the test.
    fs::write(&crontab, "0 0 1 1 * echo first\n")?;
    let log = home.path().join("serve.log");
    let _serve = Running(
        cli(home.path())
            .env("HERDR_CRON_HC", &hc)
            .env("RUST_LOG", "info")
            .args(["serve", "--timezone", "UTC", "--state-dir"])
            .arg(home.path().join("state"))
            .arg(&crontab)
            .stdout(Stdio::null())
            .stderr(fs::File::create(&log)?)
            .spawn()?,
    );
    wait_for(&log, |text| text.contains("serving 1 job(s)"))?;

    fs::write(&crontab, "61 * * * * echo broken\n")?;
    let text = wait_for(&log, |text| text.matches(WARNING).count() >= 2)?;
    let warning = text.lines().find(|line| line.contains(WARNING)).unwrap();
    assert!(warning.contains(" WARN: "), "{warning}");
    assert!(warning.contains("line 1: minute field"), "{warning}");

    fs::write(&crontab, "0 0 1 1 * echo second\n0 0 2 1 * echo third\n")?;
    wait_for(&log, |text| {
        text.contains("reloaded crontab") && text.contains("2 job(s), 2 added, 1 removed")
    })?;
    std::thread::sleep(Duration::from_secs(12));
    let text = fs::read_to_string(&log)?;
    let after = text.split("reloaded crontab").nth(1).unwrap();
    assert!(!after.contains(" WARN: "), "{text}");
    Ok(())
}

#[test]
fn check_json_emits_schedule_with_utc_timestamps() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let crontab = dir.path().join("crontab");
    fs::write(&crontab, "# name: Say hello\n*/15 * * * * echo hello\n")?;
    let result = cli(dir.path())
        .args([
            "check",
            "--json",
            "--timezone",
            "America/New_York",
            "--next",
            "2",
        ])
        .arg(&crontab)
        .output()?;
    assert!(result.status.success(), "{result:?}");
    assert!(result.stderr.is_empty(), "{result:?}");
    let value: serde_json::Value = serde_json::from_slice(&result.stdout)?;
    assert_eq!(value["crontab"], crontab.to_string_lossy().as_ref());
    assert_eq!(value["timezone"], "America/New_York");
    let jobs = value["jobs"].as_array().unwrap();
    assert_eq!(jobs.len(), 1);
    assert_eq!(jobs[0]["name"], "Say hello");
    assert_eq!(jobs[0]["line"], 2);
    assert_eq!(jobs[0]["schedule"], "*/15 * * * *");
    assert_eq!(jobs[0]["command"], "echo hello");

    // Plain check prints the name too.
    let plain = cli(dir.path())
        .args(["check", "--timezone", "UTC", "--next", "1"])
        .arg(&crontab)
        .output()?;
    assert!(plain.status.success(), "{plain:?}");
    let plain_out = String::from_utf8(plain.stdout)?;
    assert!(
        plain_out.contains("line 2 (Say hello): */15 * * * *  echo hello"),
        "{plain_out}"
    );
    assert!(jobs[0]["id"].as_str().is_some_and(|s| !s.is_empty()));
    let next = jobs[0]["next"].as_array().unwrap();
    assert_eq!(next.len(), 2);
    for ts in next {
        let s = ts.as_str().unwrap();
        assert!(s.ends_with('Z'), "expected UTC RFC 3339: {s}");
        let parsed = chrono::DateTime::parse_from_rfc3339(s)?;
        assert_eq!(parsed.timestamp() % 900, 0);
    }
    Ok(())
}

#[test]
fn check_json_errors_emit_hc_error_json_on_stderr() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let crontab = dir.path().join("crontab");
    fs::write(&crontab, "61 * * * * echo bad\n")?;
    let result = cli(dir.path())
        .args(["check", "--json", "--timezone", "UTC"])
        .arg(&crontab)
        .output()?;
    assert!(!result.status.success(), "{result:?}");
    assert!(result.stdout.is_empty(), "{result:?}");
    let err: serde_json::Value = serde_json::from_slice(&result.stderr)?;
    assert_eq!(err["error"]["kind"], "crontab");
    assert!(
        err["error"]["message"]
            .as_str()
            .is_some_and(|m| m.contains("line 1: minute field")),
        "{err}"
    );

    let config = dir.path().join(".config/herdr-cron");
    fs::create_dir_all(&config)?;
    fs::write(config.join("config.toml"), "not valid TOML")?;
    let result = cli(dir.path()).args(["check", "--json"]).output()?;
    assert!(!result.status.success(), "{result:?}");
    assert!(result.stdout.is_empty(), "{result:?}");
    let err: serde_json::Value = serde_json::from_slice(&result.stderr)?;
    assert_eq!(err["error"]["kind"], "config");
    assert!(
        err["error"]["message"]
            .as_str()
            .is_some_and(|m| !m.is_empty())
    );
    Ok(())
}

#[test]
fn history_json_returns_empty_without_state_and_formats_runs() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let state_dir = dir.path().join("state");
    let result = cli(dir.path())
        .args(["history", "--json", "--state-dir"])
        .arg(&state_dir)
        .output()?;
    assert!(result.status.success(), "{result:?}");
    assert!(result.stderr.is_empty(), "{result:?}");
    assert!(!state_dir.exists());
    let value: serde_json::Value = serde_json::from_slice(&result.stdout)?;
    assert_eq!(value, serde_json::json!({ "runs": [] }));

    // Seed a run directly in SQLite and verify JSON output.
    fs::create_dir_all(&state_dir)?;
    let db = rusqlite::Connection::open(state_dir.join("runs.sqlite3"))?;
    db.execute_batch(
        "CREATE TABLE runs (
            job_id TEXT NOT NULL,
            scheduled INTEGER NOT NULL,
            command TEXT NOT NULL,
            state TEXT NOT NULL,
            terminal TEXT,
            started INTEGER,
            finished INTEGER,
            exit_code INTEGER,
            signal INTEGER,
            output TEXT,
            detail TEXT,
            PRIMARY KEY (job_id, scheduled)
        );
        INSERT INTO runs VALUES (
            'job1', 1776000000, 'echo hi', 'succeeded', 't4',
            1776000001, 1776000002, 0, NULL, 'hi\n', NULL
        );",
    )?;
    drop(db);

    let result = cli(dir.path())
        .args(["history", "--json", "--limit", "5", "--state-dir"])
        .arg(&state_dir)
        .output()?;
    assert!(result.status.success(), "{result:?}");
    assert!(result.stderr.is_empty(), "{result:?}");
    let value: serde_json::Value = serde_json::from_slice(&result.stdout)?;
    let runs = value["runs"].as_array().unwrap();
    assert_eq!(runs.len(), 1);
    assert_eq!(runs[0]["job"], "job1");
    assert_eq!(runs[0]["state"], "succeeded");
    assert_eq!(runs[0]["command"], "echo hi");
    assert_eq!(runs[0]["terminal"], "t4");
    assert_eq!(runs[0]["exit_code"], 0);
    assert_eq!(runs[0]["signal"], serde_json::Value::Null);
    assert_eq!(runs[0]["detail"], serde_json::Value::Null);
    assert_eq!(runs[0]["output"], "hi\n");
    assert!(runs[0]["scheduled"].as_str().unwrap().ends_with('Z'));
    assert!(runs[0]["started"].as_str().unwrap().ends_with('Z'));
    assert!(runs[0]["finished"].as_str().unwrap().ends_with('Z'));

    // Add more runs across two jobs and verify --per-job caps each independently.
    let db = rusqlite::Connection::open(state_dir.join("runs.sqlite3"))?;
    db.execute_batch(
        "INSERT INTO runs VALUES
            ('job1', 1776000060, 'echo hi', 'succeeded', 't5', 1776000061, 1776000062, 0, NULL, 'hi2\n', NULL),
            ('job1', 1776000120, 'echo hi', 'failed', 't6', 1776000121, 1776000122, 1, NULL, 'err\n', NULL),
            ('job2', 1775999000, 'echo slow', 'succeeded', 't7', 1775999001, 1775999002, 0, NULL, 'slow\n', NULL);",
    )?;
    drop(db);

    let result = cli(dir.path())
        .args(["history", "--json", "--per-job", "2", "--state-dir"])
        .arg(&state_dir)
        .output()?;
    assert!(result.status.success(), "{result:?}");
    let value: serde_json::Value = serde_json::from_slice(&result.stdout)?;
    let runs = value["runs"].as_array().unwrap();
    assert_eq!(runs.len(), 3);
    let job1_count = runs.iter().filter(|r| r["job"] == "job1").count();
    let job2_count = runs.iter().filter(|r| r["job"] == "job2").count();
    assert_eq!(job1_count, 2);
    assert_eq!(job2_count, 1);
    Ok(())
}

#[test]
fn history_json_broken_config_emits_error_json() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let config = dir.path().join(".config/herdr-cron");
    fs::create_dir_all(&config)?;
    fs::write(config.join("config.toml"), "not valid TOML")?;
    let result = cli(dir.path()).args(["history", "--json"]).output()?;
    assert!(!result.status.success(), "{result:?}");
    assert!(result.stdout.is_empty(), "{result:?}");
    let err: serde_json::Value = serde_json::from_slice(&result.stderr)?;
    assert_eq!(err["error"]["kind"], "config");
    Ok(())
}

#[test]
fn status_fails_when_config_is_missing_or_broken() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;

    // Missing config.toml: human mode prints plain text on stderr.
    let result = cli(dir.path()).env("TZ", "UTC").arg("status").output()?;
    assert!(!result.status.success(), "{result:?}");
    assert!(result.stdout.is_empty(), "{result:?}");
    let stderr = String::from_utf8(result.stderr)?;
    assert!(stderr.starts_with("herdr-cron: "), "{stderr}");
    assert!(stderr.contains("config file not found"), "{stderr}");

    // Missing config.toml: JSON mode prints hc-shaped error on stderr.
    let result = cli(dir.path())
        .env("TZ", "UTC")
        .args(["status", "--json"])
        .output()?;
    assert!(!result.status.success(), "{result:?}");
    assert!(result.stdout.is_empty(), "{result:?}");
    let err: serde_json::Value = serde_json::from_slice(&result.stderr)?;
    assert_eq!(err["error"]["kind"], "config");
    assert!(
        err["error"]["message"]
            .as_str()
            .is_some_and(|m| m.contains("config file not found")),
        "{err}"
    );

    // Broken config.toml: JSON mode prints hc-shaped error on stderr.
    let config = dir.path().join(".config/herdr-cron");
    fs::create_dir_all(&config)?;
    fs::write(config.join("config.toml"), "not valid TOML")?;
    let result = cli(dir.path())
        .env("TZ", "UTC")
        .args(["status", "--json"])
        .output()?;
    assert!(!result.status.success(), "{result:?}");
    assert!(result.stdout.is_empty(), "{result:?}");
    let err: serde_json::Value = serde_json::from_slice(&result.stderr)?;
    assert_eq!(err["error"]["kind"], "config");
    Ok(())
}

#[test]
fn status_reports_human_and_json_with_valid_config() -> anyhow::Result<()> {
    use std::os::unix::fs::PermissionsExt as _;

    let home = tempfile::tempdir()?;
    let config = home.path().join(".config/herdr-cron");
    fs::create_dir_all(&config)?;
    fs::write(config.join("config.toml"), "timezone = \"UTC\"\n")?;
    // Invalid crontab should not stop status from reporting scheduler state.
    fs::write(config.join("crontab"), "61 * * * * echo invalid\n")?;
    let hc = home.path().join("hc");
    fs::write(&hc, "#!/bin/sh\nexit 0\n")?;
    fs::set_permissions(&hc, fs::Permissions::from_mode(0o700))?;

    let human = cli(home.path())
        .env("HERDR_CRON_HC", &hc)
        .arg("status")
        .output()?;
    assert!(human.status.success(), "{human:?}");
    let text = String::from_utf8(human.stdout)?;
    assert!(text.contains("runtime: "), "{text}");
    assert!(text.contains("startup: "), "{text}");

    let json_out = cli(home.path())
        .env("HERDR_CRON_HC", &hc)
        .args(["status", "--json"])
        .output()?;
    assert!(json_out.status.success(), "{json_out:?}");
    assert!(json_out.stderr.is_empty(), "{json_out:?}");
    let value: serde_json::Value = serde_json::from_slice(&json_out.stdout)?;
    assert!(
        matches!(value["startup"].as_str(), Some("missing" | "unmanaged")),
        "{value}"
    );
    assert!(value["runtime"].as_str().is_some(), "{value}");
    assert!(value["detail"].is_array());
    Ok(())
}

#[test]
fn events_json_once_times_out_and_detects_crontab_change() -> anyhow::Result<()> {
    use std::os::unix::fs::PermissionsExt as _;

    let home = tempfile::tempdir()?;
    let config = home.path().join(".config/herdr-cron");
    fs::create_dir_all(&config)?;
    fs::write(config.join("config.toml"), "timezone = \"UTC\"\n")?;
    let crontab = config.join("crontab");
    fs::write(&crontab, "0 9 * * * echo one\n")?;
    let hc = home.path().join("hc");
    fs::write(&hc, "#!/bin/sh\nexit 0\n")?;
    fs::set_permissions(&hc, fs::Permissions::from_mode(0o700))?;

    // No change within timeout: exits 0 with empty stdout.
    let quiet = cli(home.path())
        .env("HERDR_CRON_HC", &hc)
        .args(["events", "--json", "--once", "--timeout", "1"])
        .output()?;
    assert!(quiet.status.success(), "{quiet:?}");
    assert!(quiet.stdout.is_empty(), "{quiet:?}");
    assert!(quiet.stderr.is_empty(), "{quiet:?}");

    // Modify crontab while events is waiting: emits crontab_changed and exits 0.
    let child = cli(home.path())
        .env("HERDR_CRON_HC", &hc)
        .args(["events", "--json", "--once", "--timeout", "5"])
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()?;
    std::thread::sleep(std::time::Duration::from_millis(250));
    fs::write(&crontab, "*/5 * * * * echo two\n")?;
    let out = child.wait_with_output()?;
    assert!(out.status.success(), "{out:?}");
    assert!(out.stderr.is_empty(), "{out:?}");
    let event: serde_json::Value = serde_json::from_slice(&out.stdout)?;
    assert_eq!(event["event"], "crontab_changed");
    assert_eq!(event["crontab"], crontab.to_string_lossy().as_ref());
    assert!(event["timestamp"].as_str().unwrap().ends_with('Z'));
    Ok(())
}

#[test]
fn events_json_fails_on_missing_config() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let result = cli(dir.path())
        .env("TZ", "UTC")
        .args(["events", "--json", "--once", "--timeout", "1"])
        .output()?;
    assert!(!result.status.success(), "{result:?}");
    assert!(result.stdout.is_empty(), "{result:?}");
    let err: serde_json::Value = serde_json::from_slice(&result.stderr)?;
    assert_eq!(err["error"]["kind"], "config");
    Ok(())
}

#[test]
fn fresh_json_and_plain_use_configured_space_and_fake_hc() -> anyhow::Result<()> {
    use std::os::unix::fs::PermissionsExt as _;

    let home = tempfile::tempdir()?;
    let config = home.path().join(".config/herdr-cron");
    fs::create_dir_all(&config)?;
    fs::write(
        config.join("config.toml"),
        "timezone = \"UTC\"\nfresh_mode = \"open\"\n\n[spaces]\nwork = \"sp123abc\"\n",
    )?;
    let hc = home.path().join("fake-hc");
    fs::write(
        &hc,
        "#!/bin/sh\necho '{\"address\":\"t42\",\"first_message\":{\"sent\":true}}'\n",
    )?;
    fs::set_permissions(&hc, fs::Permissions::from_mode(0o700))?;

    let json_res = cli(home.path())
        .env("HERDR_CRON_HC", &hc)
        .args([
            "fresh",
            "--json",
            "--template",
            "reviewer",
            "--space",
            "work",
            "Review commits",
        ])
        .output()?;
    assert!(json_res.status.success(), "{json_res:?}");
    assert!(json_res.stderr.is_empty(), "{json_res:?}");
    let value: serde_json::Value = serde_json::from_slice(&json_res.stdout)?;
    assert_eq!(value["terminal"], "t42");
    assert_eq!(value["space"], "sp123abc");
    assert_eq!(value["mode"], "open");
    assert_eq!(value["cleaned_up"], false);

    let plain_res = cli(home.path())
        .env("HERDR_CRON_HC", &hc)
        .args([
            "fresh",
            "--template",
            "reviewer",
            "--space",
            "work",
            "Review commits",
        ])
        .output()?;
    assert!(plain_res.status.success(), "{plain_res:?}");
    let text = String::from_utf8(plain_res.stdout)?;
    assert!(text.contains("terminal: t42"), "{text}");
    assert!(text.contains("space: sp123abc"), "{text}");
    assert!(text.contains("mode: open"), "{text}");
    Ok(())
}

#[test]
fn send_json_reports_blocked_error_kind() -> anyhow::Result<()> {
    use std::os::unix::fs::PermissionsExt as _;

    let home = tempfile::tempdir()?;
    let config = home.path().join(".config/herdr-cron");
    fs::create_dir_all(&config)?;
    fs::write(config.join("config.toml"), "timezone = \"UTC\"\n")?;
    let hc = home.path().join("fake-hc");
    fs::write(
        &hc,
        "#!/bin/sh\necho '{\"error\":{\"kind\":\"blocked\",\"message\":\"waiting for approval\"}}' >&2\nexit 9\n",
    )?;
    fs::set_permissions(&hc, fs::Permissions::from_mode(0o700))?;

    let result = cli(home.path())
        .env("HERDR_CRON_HC", &hc)
        .args(["send", "--json", "--agent", "triage", "Check CI"])
        .output()?;
    assert!(!result.status.success(), "{result:?}");
    assert!(result.stdout.is_empty(), "{result:?}");
    let err: serde_json::Value = serde_json::from_slice(&result.stderr)?;
    assert_eq!(err["error"]["kind"], "blocked");
    assert!(
        err["error"]["message"]
            .as_str()
            .is_some_and(|m| m.contains("refusing to force-send")),
        "{err}"
    );
    Ok(())
}

#[test]
#[ignore = "requires installed hc; starts a private local core"]
fn fresh_and_send_work_against_real_core() -> anyhow::Result<()> {
    use std::{os::unix::fs::PermissionsExt as _, path::PathBuf};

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
        .prefix("cron-agent-hc-")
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
    let started = Command::new(&private.0)
        .args(["server", "start"])
        .output()?;
    anyhow::ensure!(
        started.status.success(),
        "private core startup: {started:?}"
    );

    let home = dir.path().join("home");
    let cfg = home.join(".config/herdr-cron");
    fs::create_dir_all(&cfg)?;
    fs::write(
        cfg.join("config.toml"),
        "timezone = \"UTC\"\nfresh_mode = \"open\"\n\n[spaces]\nwork = \"sp123abc\"\n",
    )?;

    // 1. fresh --detach into configured space `work` (`sp123abc`).
    let woke = cli(&home)
        .env("HERDR_CRON_HC", &wrapper)
        .args([
            "fresh",
            "--json",
            "--space",
            "work",
            "--name",
            "listener",
            "--detach",
            "--command",
            "/bin/sh",
            "-c",
            "read -r line; echo GOT:$line",
        ])
        .output()?;
    assert!(woke.status.success(), "{woke:?}");
    let woke_json: serde_json::Value = serde_json::from_slice(&woke.stdout)?;
    let listener_id = woke_json["terminal"].as_str().unwrap().to_owned();
    assert_eq!(woke_json["space"], "sp123abc");
    assert_eq!(woke_json["cleaned_up"], false);

    let got = Command::new(&private.0)
        .args(["get", "--json", &listener_id])
        .output()?;
    assert!(got.status.success(), "{got:?}");
    let got_json: serde_json::Value = serde_json::from_slice(&got.stdout)?;
    assert_eq!(got_json["labels"]["herdr.space"], "sp123abc");

    // 2. send targeting by --space + --agent delivers message to the live terminal.
    let sent = cli(&home)
        .env("HERDR_CRON_HC", &wrapper)
        .args([
            "send",
            "--json",
            "--space",
            "work",
            "--agent",
            "listener",
            "hello-from-cron",
        ])
        .output()?;
    assert!(sent.status.success(), "{sent:?}");
    let sent_json: serde_json::Value = serde_json::from_slice(&sent.stdout)?;
    assert_eq!(sent_json["terminal"], listener_id);
    assert_eq!(sent_json["spawned"], false);

    let waited = Command::new(&private.0)
        .args(["wait", "--json", "--timeout", "10", &listener_id])
        .output()?;
    assert!(waited.status.success(), "{waited:?}");
    let wait_live: serde_json::Value = serde_json::from_slice(&waited.stdout)?;
    let wait_fixture: serde_json::Value =
        serde_json::from_str(include_str!("fixtures/hc-wait.json"))?;
    assert_same_object_keys("hc-wait.json", &wait_fixture, &wait_live);

    let read_out = Command::new(&private.0)
        .args(["read", "--lines", "20", &listener_id])
        .output()?;
    let read_text = String::from_utf8(read_out.stdout)?;
    assert!(read_text.contains("GOT:hello-from-cron"), "{read_text}");

    // 3. Bare `send --agent poet` resolves a Herdr.app-shaped terminal (name: null, where: "cron-test / poet").
    let tab_run = Command::new(&private.0)
        .args([
            "run",
            "--bg",
            "--json",
            "--outlive-parent",
            "--no-parent",
            "--label",
            "herdr.space=sp123abc",
            "--label",
            "where=cron-test / poet",
            "--label",
            "role=bard",
            "--",
            "/bin/sh",
            "-c",
            "read -r a; read -r b; echo BARD:$a:$b",
        ])
        .output()?;
    assert!(tab_run.status.success(), "{tab_run:?}");
    let tab_json: serde_json::Value = serde_json::from_slice(&tab_run.stdout)?;
    let tab_id = tab_json["address"].as_str().unwrap().to_owned();

    let bare_sent = cli(&home)
        .env("HERDR_CRON_HC", &wrapper)
        .args(["send", "--json", "--agent", "poet", "line1"])
        .output()?;
    assert!(bare_sent.status.success(), "{bare_sent:?}");
    let bare_json: serde_json::Value = serde_json::from_slice(&bare_sent.stdout)?;
    assert_eq!(bare_json["terminal"], tab_id);

    // 4. `send --label role=bard` resolves by custom label.
    let label_sent = cli(&home)
        .env("HERDR_CRON_HC", &wrapper)
        .args(["send", "--json", "--label", "role=bard", "line2"])
        .output()?;
    assert!(label_sent.status.success(), "{label_sent:?}");
    let label_json: serde_json::Value = serde_json::from_slice(&label_sent.stdout)?;
    assert_eq!(label_json["terminal"], tab_id);

    let tab_waited = Command::new(&private.0)
        .args(["wait", "--json", "--timeout", "10", &tab_id])
        .output()?;
    assert!(tab_waited.status.success(), "{tab_waited:?}");
    let tab_read = Command::new(&private.0)
        .args(["read", "--lines", "20", &tab_id])
        .output()?;
    let tab_text = String::from_utf8(tab_read.stdout)?;
    assert!(tab_text.contains("BARD:line1:line2"), "{tab_text}");

    // 5. send to a missing agent maps real hc exit 3 to kind=not_found.
    let missing = cli(&home)
        .env("HERDR_CRON_HC", &wrapper)
        .args(["send", "--json", "--agent", "no-such-agent", "hi"])
        .output()?;
    assert!(!missing.status.success(), "{missing:?}");
    let missing_err: serde_json::Value = serde_json::from_slice(&missing.stderr)?;
    assert_eq!(missing_err["error"]["kind"], "not_found");

    // 6. Real hc template (emitting OSC 7501 idle readiness) + `send --ensure` + `fresh --template`.
    let tpl_dir = dir.path().join("config/herdr-core/templates");
    fs::create_dir_all(&tpl_dir)?;
    let fake_agent = dir.path().join("fake-agent.sh");
    fs::write(
        &fake_agent,
        "#!/bin/sh\nprintf '\\033]7501;state=idle\\007'\nread -r line\nprintf '\\033]7501;state=done\\007'\necho \"TPL:$line\"\n",
    )?;
    fs::set_permissions(&fake_agent, fs::Permissions::from_mode(0o700))?;
    fs::write(
        tpl_dir.join("echo-tpl.md"),
        format!(
            "---\nname: echo-tpl\ndescription: Fake OSC 7501 agent\ncommand: {}\n---\nEcho template.\n",
            fake_agent.display()
        ),
    )?;
    let ensured = cli(&home)
        .env("HERDR_CRON_HC", &wrapper)
        .args([
            "send",
            "--json",
            "--space",
            "work",
            "--agent",
            "respawned",
            "--ensure",
            "echo-tpl",
            "hello-template",
        ])
        .output()?;
    assert!(ensured.status.success(), "{ensured:?}");
    let ensured_json: serde_json::Value = serde_json::from_slice(&ensured.stdout)?;
    assert_eq!(ensured_json["spawned"], true);
    assert_eq!(ensured_json["space"], "sp123abc");

    let woke_tpl = cli(&home)
        .env("HERDR_CRON_HC", &wrapper)
        .args([
            "fresh",
            "--json",
            "--template",
            "echo-tpl",
            "--space",
            "work",
            "hello-fresh",
        ])
        .output()?;
    assert!(woke_tpl.status.success(), "{woke_tpl:?}");
    let woke_tpl_json: serde_json::Value = serde_json::from_slice(&woke_tpl.stdout)?;
    assert_eq!(woke_tpl_json["space"], "sp123abc");
    assert_eq!(woke_tpl_json["mode"], "open");

    // 7. fresh --wait captures output and cleans up the terminal on completion.
    let synced = cli(&home)
        .env("HERDR_CRON_HC", &wrapper)
        .args([
            "fresh",
            "--json",
            "--wait",
            "--timeout",
            "10",
            "--command",
            "/bin/sh",
            "-c",
            "echo waited-ok",
        ])
        .output()?;
    assert!(synced.status.success(), "{synced:?}");
    let synced_json: serde_json::Value = serde_json::from_slice(&synced.stdout)?;
    assert_eq!(synced_json["mode"], "wait");
    assert_eq!(synced_json["cleaned_up"], true);
    assert!(
        synced_json["output"]
            .as_str()
            .is_some_and(|s| s.contains("waited-ok")),
        "{synced_json}"
    );
    let gone = Command::new(&private.0)
        .args(["get", "--json", synced_json["terminal"].as_str().unwrap()])
        .output()?;
    assert_eq!(gone.status.code(), Some(3), "{gone:?}");

    // 8. fresh --wait propagates nonzero exit code as failure with output tail.
    let failed = cli(&home)
        .env("HERDR_CRON_HC", &wrapper)
        .args([
            "fresh",
            "--json",
            "--wait",
            "--timeout",
            "10",
            "--command",
            "/bin/sh",
            "-c",
            "echo boom-msg; exit 7",
        ])
        .output()?;
    assert!(!failed.status.success(), "{failed:?}");
    let failed_err: serde_json::Value = serde_json::from_slice(&failed.stderr)?;
    let msg = failed_err["error"]["message"].as_str().unwrap();
    assert!(
        msg.contains("exited with code 7") && msg.contains("boom-msg"),
        "{msg}"
    );
    Ok(())
}

fn assert_same_object_keys(label: &str, expected: &serde_json::Value, actual: &serde_json::Value) {
    use std::collections::BTreeSet;

    let exp = expected
        .as_object()
        .unwrap_or_else(|| panic!("{label}: expected fixture to be a JSON object"));
    let act = actual
        .as_object()
        .unwrap_or_else(|| panic!("{label}: expected live output to be a JSON object"));
    let exp_keys: BTreeSet<&str> = exp.keys().map(String::as_str).collect();
    let act_keys: BTreeSet<&str> = act.keys().map(String::as_str).collect();
    let missing: Vec<_> = exp_keys.difference(&act_keys).copied().collect();
    let added: Vec<_> = act_keys.difference(&exp_keys).copied().collect();
    assert!(
        missing.is_empty() && added.is_empty(),
        "{label} drifted from live output! missing={missing:?}, added={added:?}"
    );
}

#[test]
#[ignore = "requires installed hc"]
fn hc_schema_matches_wire_types() -> anyhow::Result<()> {
    // Verify `hc schema` still defines every field our wire types depend on.
    let schema_out = Command::new("hc").arg("schema").output()?;
    assert!(
        schema_out.status.success(),
        "hc schema failed: {schema_out:?}"
    );
    let schema: serde_json::Value = serde_json::from_slice(&schema_out.stdout)?;
    let schemas = schema["components"]["schemas"].as_object().unwrap();

    for (name, fields) in [
        ("ListResult", &["terminals", "hidden_finished"][..]),
        (
            "Terminal",
            &[
                "address",
                "labels",
                "state",
                "exit_code",
                "signal",
                "finished_ms",
                "name",
                "status",
            ][..],
        ),
        ("RunResult", &["address", "first_message"][..]),
        (
            "WaitResult",
            &["terminal", "ended", "reason", "status", "exit_code"][..],
        ),
        ("SendResult", &["status", "turn"][..]),
    ] {
        let props = schemas[name]["properties"]
            .as_object()
            .unwrap_or_else(|| panic!("hc schema missing {name}.properties"));
        for field in fields {
            assert!(
                props.contains_key(*field),
                "hc schema {name} no longer defines `{field}`"
            );
        }
    }
    Ok(())
}

#[cfg(target_os = "macos")]
#[test]
#[ignore = "requires running Herdr.app"]
fn herdr_app_ls_matches_fixture() -> anyhow::Result<()> {
    // Verify `herdr-app ls` (must be running; fails if not) matches `herdr-app-ls.json` key shape.
    let app_out = Command::new("herdr-app").arg("ls").output()?;
    assert!(
        app_out.status.success(),
        "herdr-app ls failed (is Herdr.app running?): {app_out:?}"
    );
    let live_app: serde_json::Value = serde_json::from_slice(&app_out.stdout)?;
    let fixture_app: serde_json::Value =
        serde_json::from_str(include_str!("fixtures/herdr-app-ls.json"))?;
    assert_same_object_keys("herdr-app-ls.json root", &fixture_app, &live_app);

    let live_spaces = live_app["spaces"].as_array().unwrap();
    assert!(
        !live_spaces.is_empty(),
        "herdr-app ls returned no spaces; open at least one space to verify schema"
    );
    assert_same_object_keys(
        "herdr-app-ls.json spaces[0]",
        &fixture_app["spaces"][0],
        &live_spaces[0],
    );
    if let Some(live_tab) = live_spaces
        .iter()
        .filter_map(|s| s["tabs"].as_array()?.first())
        .next()
    {
        assert_same_object_keys(
            "herdr-app-ls.json tabs[0]",
            &fixture_app["spaces"][0]["tabs"][0],
            live_tab,
        );
        if let Some(live_term) = live_tab["terminals"].as_array().and_then(|t| t.first()) {
            assert_same_object_keys(
                "herdr-app-ls.json terminals[0]",
                &fixture_app["spaces"][0]["tabs"][0]["terminals"][0],
                live_term,
            );
        }
    }
    Ok(())
}

#[test]
fn events_json_once_detects_run_changed() -> anyhow::Result<()> {
    use std::os::unix::fs::PermissionsExt as _;

    let home = tempfile::tempdir()?;
    let config = home.path().join(".config/herdr-cron");
    let state_dir = home.path().join(".local/state/herdr-cron");
    fs::create_dir_all(&config)?;
    fs::create_dir_all(&state_dir)?;
    fs::write(config.join("config.toml"), "timezone = \"UTC\"\n")?;
    fs::write(config.join("crontab"), "0 9 * * * echo one\n")?;
    let hc = home.path().join("hc");
    fs::write(&hc, "#!/bin/sh\nexit 0\n")?;
    fs::set_permissions(&hc, fs::Permissions::from_mode(0o700))?;

    let db = rusqlite::Connection::open(state_dir.join("runs.sqlite3"))?;
    db.execute_batch(
        "CREATE TABLE runs (
            job_id TEXT NOT NULL,
            scheduled INTEGER NOT NULL,
            command TEXT NOT NULL,
            state TEXT NOT NULL,
            terminal TEXT,
            started INTEGER,
            finished INTEGER,
            exit_code INTEGER,
            signal INTEGER,
            output TEXT,
            detail TEXT,
            PRIMARY KEY (job_id, scheduled)
        );",
    )?;

    let child = cli(home.path())
        .env("HERDR_CRON_HC", &hc)
        .args(["events", "--json", "--once", "--timeout", "5"])
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()?;
    std::thread::sleep(std::time::Duration::from_millis(250));
    db.execute(
        "INSERT INTO runs VALUES ('job1', 1776000000, 'echo one', 'succeeded', 't1', 1776000001, 1776000002, 0, NULL, 'one\n', NULL)",
        [],
    )?;
    drop(db);

    let out = child.wait_with_output()?;
    assert!(out.status.success(), "{out:?}");
    assert!(out.stderr.is_empty(), "{out:?}");
    let event: serde_json::Value = serde_json::from_slice(&out.stdout)?;
    assert_eq!(event["event"], "run_changed");
    assert!(event["timestamp"].as_str().unwrap().ends_with('Z'));
    Ok(())
}

#[test]
fn doctor_warns_about_unverified_spaces_when_herdr_app_is_unavailable() -> anyhow::Result<()> {
    use std::os::unix::fs::PermissionsExt as _;

    let home = tempfile::tempdir()?;
    let config = home.path().join(".config/herdr-cron");
    fs::create_dir_all(&config)?;
    fs::write(
        config.join("config.toml"),
        "timezone = \"UTC\"\n\n[spaces]\nwork = \"sp11111111111111111111111111111111\"\n",
    )?;
    fs::write(config.join("crontab"), "* * * * * echo hi\n")?;
    let hc = home.path().join("hc");
    fs::write(&hc, "#!/bin/sh\nexit 0\n")?;
    fs::set_permissions(&hc, fs::Permissions::from_mode(0o700))?;

    let result = cli(home.path())
        .env("HERDR_CRON_HC", &hc)
        .env("PATH", "/nonexistent")
        .arg("doctor")
        .output()?;
    let report = String::from_utf8(result.stdout)?;
    assert!(
        report.contains("[spaces] has 1 mapping(s) that could not be verified"),
        "{report}"
    );
    Ok(())
}

#[test]
fn skill_flag_prints_agent_manual_and_exits_zero() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let result = cli(dir.path()).arg("--skill").output()?;
    assert!(result.status.success(), "{result:?}");
    assert!(result.stderr.is_empty(), "{result:?}");
    let manual = String::from_utf8(result.stdout)?;
    assert!(manual.contains("herdr-cron fresh"), "{manual}");
    assert!(manual.contains("herdr-cron send"), "{manual}");
    assert!(manual.contains("# name:"), "{manual}");
    assert!(manual.contains("--json"), "{manual}");
    Ok(())
}

#[test]
fn history_prune_deletes_old_runs_in_plain_and_json_modes() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let missing_state = dir.path().join("absent-state");
    let absent = cli(dir.path())
        .args(["history", "prune", "--json", "--state-dir"])
        .arg(&missing_state)
        .output()?;
    assert!(absent.status.success(), "{absent:?}");
    let absent_val: serde_json::Value = serde_json::from_slice(&absent.stdout)?;
    assert_eq!(absent_val["deleted"], 0);
    assert!(!missing_state.exists());

    let state_dir = dir.path().join("state");
    fs::create_dir_all(&state_dir)?;
    let db = rusqlite::Connection::open(state_dir.join("runs.sqlite3"))?;
    let now = chrono::Utc::now().timestamp();
    db.execute_batch(
        "CREATE TABLE runs (
            job_id TEXT NOT NULL,
            scheduled INTEGER NOT NULL,
            command TEXT NOT NULL,
            state TEXT NOT NULL,
            terminal TEXT,
            started INTEGER,
            finished INTEGER,
            exit_code INTEGER,
            signal INTEGER,
            output TEXT,
            detail TEXT,
            PRIMARY KEY (job_id, scheduled)
        );",
    )?;
    for offset in [10, 20, 30, 40] {
        db.execute(
            "INSERT INTO runs VALUES ('job1', ?1, 'echo hi', 'succeeded', 't1', ?1, ?1, 0, NULL, 'hi\n', NULL)",
            [now - offset],
        )?;
    }
    drop(db);

    // Honors config.toml retention even when TZ is invalid.
    let cfg_dir = dir.path().join(".config/herdr-cron");
    fs::create_dir_all(&cfg_dir)?;
    fs::write(
        cfg_dir.join("config.toml"),
        format!(
            "state_dir = \"{}\"\nhistory_keep_per_job = 3\nhistory_max_days = 0\n",
            state_dir.display()
        ),
    )?;
    let from_cfg = cli(dir.path())
        .env("TZ", "invalid-zone")
        .args(["history", "prune", "--json"])
        .output()?;
    assert!(from_cfg.status.success(), "{from_cfg:?}");
    let cfg_val: serde_json::Value = serde_json::from_slice(&from_cfg.stdout)?;
    assert_eq!(cfg_val["deleted"], 1);
    assert_eq!(cfg_val["keep_per_job"], 3);
    assert_eq!(cfg_val["max_days"], 0);

    let json_out = cli(dir.path())
        .args([
            "history",
            "prune",
            "--keep-per-job",
            "2",
            "--older-than",
            "0",
            "--json",
            "--state-dir",
        ])
        .arg(&state_dir)
        .output()?;
    assert!(json_out.status.success(), "{json_out:?}");
    assert!(json_out.stderr.is_empty(), "{json_out:?}");
    let val: serde_json::Value = serde_json::from_slice(&json_out.stdout)?;
    assert_eq!(val["deleted"], 1);
    assert_eq!(val["keep_per_job"], 2);
    assert_eq!(val["max_days"], 0);

    let plain_out = cli(dir.path())
        .args([
            "history",
            "prune",
            "--keep-per-job",
            "1",
            "--older-than",
            "0",
            "--state-dir",
        ])
        .arg(&state_dir)
        .output()?;
    assert!(plain_out.status.success(), "{plain_out:?}");
    let text = String::from_utf8(plain_out.stdout)?;
    assert!(text.contains("Pruned 1 run(s)"), "{text}");
    Ok(())
}

#[test]
fn serve_log_file_writes_and_rotates_oversized_log() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let cfg_dir = dir.path().join(".config/herdr-cron");
    fs::create_dir_all(&cfg_dir)?;
    fs::write(
        cfg_dir.join("config.toml"),
        "timezone = \"UTC\"\nlog_max_bytes = 4096\nlog_backups = 2\n",
    )?;
    let log = dir.path().join("daemon.log");
    fs::write(&log, vec![b'x'; 5000])?;

    // Missing crontab triggers a startup log::error! which should rotate the oversized
    // daemon.log to daemon.log.1 and write the error into the fresh daemon.log.
    let result = cli(dir.path())
        .env_remove("RUST_LOG")
        .args(["serve", "--log-file"])
        .arg(&log)
        .arg(dir.path().join("missing-crontab"))
        .output()?;
    assert!(!result.status.success(), "{result:?}");
    assert!(result.stderr.is_empty(), "{result:?}");

    let rotated = dir.path().join("daemon.log.1");
    assert!(rotated.is_file(), "expected rotated backup");
    assert_eq!(fs::metadata(&rotated)?.len(), 5000);
    let current = fs::read_to_string(&log)?;
    assert!(
        current.contains("herdr-cron ERROR: ") && current.contains("missing-crontab"),
        "{current}"
    );
    Ok(())
}

#[cfg(target_os = "linux")]
#[test]
#[ignore = "requires live systemd --user session (e.g. OrbStack Ubuntu VM)"]
fn daemon_lifecycle_works_with_real_systemd_user() -> anyhow::Result<()> {
    use std::os::unix::fs::PermissionsExt as _;

    // Copy the test binary outside Cargo's target dir so `build_output_dir` accepts it.
    let bin_dir = tempfile::Builder::new()
        .prefix("herdr-cron-bin-")
        .tempdir_in("/tmp")?;
    let installed_bin = bin_dir.path().join("herdr-cron");
    // Copy via a child process so this test process never holds a write FD to the executable
    // (avoids Linux ETXTBSY under parallel `cargo test` fork/exec).
    let cp = Command::new("cp")
        .arg(env!("CARGO_BIN_EXE_herdr-cron"))
        .arg(&installed_bin)
        .output()?;
    anyhow::ensure!(cp.status.success(), "cp test binary: {cp:?}");
    fs::set_permissions(&installed_bin, fs::Permissions::from_mode(0o755))?;

    let real_home = std::path::PathBuf::from(std::env::var("HOME")?);
    let unit_path = real_home.join(".config/systemd/user/herdr-cron.service");
    anyhow::ensure!(
        !unit_path.exists(),
        "refusing to run live systemd test while {} already exists",
        unit_path.display()
    );

    struct Cleanup(std::path::PathBuf);
    impl Drop for Cleanup {
        fn drop(&mut self) {
            let _ = Command::new(&self.0).args(["daemon", "uninstall"]).output();
        }
    }
    let _cleanup = Cleanup(installed_bin.clone());

    let cfg_dir = real_home.join(".config/herdr-cron");
    let cfg_existed = cfg_dir.exists();
    if !cfg_existed {
        fs::create_dir_all(&cfg_dir)?;
        fs::write(cfg_dir.join("config.toml"), "timezone = \"UTC\"\n")?;
        fs::write(cfg_dir.join("crontab"), "0 0 1 1 * echo systemd-e2e\n")?;
    }

    let run_bin = |args: &[&str]| Command::new(&installed_bin).args(args).output();

    // Install & verify running.
    let install = run_bin(&["daemon", "install"])?;
    assert!(install.status.success(), "{install:?}");
    let status = run_bin(&["status", "--json"])?;
    assert!(status.status.success(), "{status:?}");
    let val: serde_json::Value = serde_json::from_slice(&status.stdout)?;
    assert_eq!(val["startup"], "enabled", "{val}");
    assert_eq!(val["runtime"], "running", "{val}");

    // Stop & verify stopped.
    let stop = run_bin(&["daemon", "stop"])?;
    assert!(stop.status.success(), "{stop:?}");
    let status = run_bin(&["status", "--json"])?;
    let val: serde_json::Value = serde_json::from_slice(&status.stdout)?;
    assert_eq!(val["runtime"], "stopped", "{val}");

    // Restart & verify running again.
    let restart = run_bin(&["daemon", "restart"])?;
    assert!(restart.status.success(), "{restart:?}");
    let status = run_bin(&["status", "--json"])?;
    let val: serde_json::Value = serde_json::from_slice(&status.stdout)?;
    assert_eq!(val["runtime"], "running", "{val}");

    // Uninstall & verify missing.
    let uninstall = run_bin(&["daemon", "uninstall"])?;
    assert!(uninstall.status.success(), "{uninstall:?}");
    let status = run_bin(&["status", "--json"])?;
    let val: serde_json::Value = serde_json::from_slice(&status.stdout)?;
    assert_eq!(val["startup"], "missing", "{val}");
    assert!(!unit_path.exists());

    if !cfg_existed {
        let _ = fs::remove_dir_all(&cfg_dir);
    }
    Ok(())
}
