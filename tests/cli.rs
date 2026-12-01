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
    assert!(output.contains("line 2: echo hello"));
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
    assert!(output.contains("line 1: echo weekly-job"));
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

#[cfg(target_os = "macos")]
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
    assert!(report.contains("LaunchAgent not installed"), "{report}");
    assert!(!report.contains('\x1b'));
    assert!(!result.stderr.contains(&0x1b));
    assert!(!report.contains("this-command-must-stay-private"));
    assert!(!home.path().join("hc-ran").exists());
    assert!(!home.path().join(".local/state").exists());
    assert!(!home.path().join("Library").exists());
    Ok(())
}
