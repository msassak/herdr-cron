use anyhow::{Context, Result, anyhow, bail};
use serde::Deserialize;
use std::collections::BTreeMap;
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};

const OWNER_LABEL: &str = "herdr-cron-owner";
const OCCURRENCE_LABEL: &str = "herdr-cron-occurrence";
/// On every job terminal, for `hc ls --label herdr-cron=true` across schedules.
const JOB_LABEL: &str = "herdr-cron=true";
const READ_HISTORY_LINES: &str = "1000";
const MAX_OUTPUT_BYTES: usize = 64 * 1024;
const TRUNCATED_MARKER: &str = "[earlier terminal output omitted]";

#[derive(Debug)]
pub enum HcError {
    NotFound(String),
    Blocked(String),
    Finished(String),
    Other(anyhow::Error),
}

impl From<anyhow::Error> for HcError {
    fn from(error: anyhow::Error) -> Self {
        Self::Other(error)
    }
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct LaunchAgentSpec {
    pub argv: Vec<String>,
    pub cwd: Option<PathBuf>,
    pub name: Option<String>,
    pub labels: Vec<(String, String)>,
    pub keep: bool,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct LaunchAgentResult {
    pub address: String,
    pub first_message_sent: Option<bool>,
    pub first_message_reason: Option<String>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct WaitOutcome {
    pub ended: bool,
    pub reason: String,
    pub status: Option<String>,
    pub exit_code: Option<i32>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SendOutcome {
    pub status: Option<String>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct LiveTerminalBrief {
    pub address: String,
    pub name: Option<String>,
    pub status: Option<String>,
    pub where_label: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Terminal {
    pub address: String,
    pub occurrence: String,
    pub finished: bool,
    pub exit_code: Option<i32>,
    pub signal: Option<i32>,
    pub finished_ms: Option<i64>,
}

#[derive(Clone, Debug)]
pub struct Hc {
    binary: OsString,
    env: BTreeMap<String, OsString>,
}

impl Hc {
    pub fn new(binary: OsString) -> Self {
        Self {
            binary,
            env: BTreeMap::new(),
        }
    }

    pub fn with_env(mut self, env: BTreeMap<String, OsString>) -> Self {
        self.env = env;
        self
    }

    pub fn list(&self, owner: &str) -> Result<Vec<Terminal>> {
        let output = self
            .command()
            .arg("ls")
            .arg("--all")
            .arg("--label")
            .arg(format!("{OWNER_LABEL}={owner}"))
            .arg("--json")
            .output()
            .context("failed to run hc ls")?;
        let listing: ListResponse = decode_output(output, "hc ls")?;

        listing
            .terminals
            .into_iter()
            .filter(|brief| local_address(&brief.address))
            .map(|brief| {
                let output = self
                    .command()
                    .arg("get")
                    .arg("--json")
                    .arg(&brief.address)
                    .output()
                    .with_context(|| format!("failed to get terminal {}", brief.address))?;
                let wire: TerminalWire = decode_output(output, "hc get")?;
                anyhow::ensure!(
                    wire.address == brief.address
                        && wire.labels.get(OWNER_LABEL).map(String::as_str) == Some(owner),
                    "terminal {} no longer belongs to this scheduler",
                    brief.address
                );
                wire.try_into()
            })
            .collect()
    }

    pub fn launch(
        &self,
        owner: &str,
        occurrence: &str,
        command: &str,
        cwd: &Path,
    ) -> Result<String> {
        let output = self
            .command()
            .arg("run")
            .arg("--bg")
            .arg("--json")
            .arg("--no-notify")
            .arg("--outlive-parent")
            .arg("--no-parent")
            .arg("--cwd")
            .arg(cwd.as_os_str())
            .arg("--label")
            .arg(format!("{OWNER_LABEL}={owner}"))
            .arg("--label")
            .arg(format!("{OCCURRENCE_LABEL}={occurrence}"))
            .arg("--label")
            .arg(JOB_LABEL)
            .arg("/bin/sh")
            .arg("-c")
            .arg(command)
            .output()
            .context("failed to run hc run")?;
        let launched: LaunchResponse = decode_output(output, "hc run")?;
        anyhow::ensure!(
            local_address(&launched.address),
            "unexpected terminal address from hc run"
        );
        Ok(launched.address)
    }

    pub fn read(&self, address: &str) -> Result<String> {
        let output = self
            .command()
            .arg("read")
            .arg("--json")
            .arg("--lines")
            .arg(READ_HISTORY_LINES)
            .arg(address)
            .output()
            .with_context(|| format!("failed to read terminal {address}"))?;
        let read: ReadResponse = decode_output(output, "hc read")?;
        Ok(read.tail(MAX_OUTPUT_BYTES))
    }

    pub fn kill(&self, address: &str) -> Result<()> {
        let output = self
            .command()
            .arg("kill")
            .arg(address)
            .output()
            .with_context(|| format!("failed to kill terminal {address}"))?;
        check_status(output, "hc kill")
    }

    pub fn remove(&self, address: &str) -> Result<()> {
        let output = self
            .command()
            .arg("rm")
            .arg(address)
            .output()
            .with_context(|| format!("failed to remove terminal {address}"))?;
        check_status(output, "hc rm")
    }

    pub fn run_agent(&self, spec: &LaunchAgentSpec) -> Result<LaunchAgentResult> {
        let mut cmd = self.command();
        cmd.arg("run")
            .arg("--bg")
            .arg("--json")
            .arg("--no-notify")
            .arg("--outlive-parent")
            .arg("--no-parent");
        if spec.keep {
            cmd.arg("--keep");
        }
        if let Some(name) = &spec.name {
            cmd.arg("--name").arg(name);
        }
        if let Some(cwd) = &spec.cwd {
            cmd.arg("--cwd").arg(cwd.as_os_str());
        }
        for (k, v) in &spec.labels {
            cmd.arg("--label").arg(format!("{k}={v}"));
        }
        cmd.arg("--").args(&spec.argv);
        let output = cmd.output().context("failed to run hc run")?;
        let wire: AgentLaunchWire = decode_output(output, "hc run")?;
        Ok(LaunchAgentResult {
            address: wire.address,
            first_message_sent: wire.first_message.as_ref().map(|m| m.sent),
            first_message_reason: wire.first_message.and_then(|m| m.reason),
        })
    }

    pub fn wait_terminal(&self, target: &str, timeout: Option<u64>) -> Result<WaitOutcome> {
        let mut cmd = self.command();
        cmd.arg("wait").arg("--json");
        if let Some(secs) = timeout {
            cmd.arg("--timeout").arg(secs.to_string());
        }
        cmd.arg(target);
        let output = cmd
            .output()
            .with_context(|| format!("failed to wait on terminal {target}"))?;
        let wire: WaitWire = decode_output(output, "hc wait")?;
        Ok(WaitOutcome {
            ended: wire.ended,
            reason: wire.reason,
            status: wire.status,
            exit_code: wire.exit_code,
        })
    }

    pub fn send_message(
        &self,
        target: &str,
        text: &str,
        wait: bool,
        timeout: Option<u64>,
    ) -> std::result::Result<SendOutcome, HcError> {
        let mut cmd = self.command();
        cmd.arg("send").arg("--json");
        if wait {
            cmd.arg("--wait");
            if let Some(secs) = timeout {
                cmd.arg("--timeout").arg(secs.to_string());
            }
        }
        cmd.arg(target).arg(text);
        let output = cmd
            .output()
            .with_context(|| format!("failed to send to terminal {target}"))?;
        if !output.status.success() {
            return Err(classify_hc_error(&output, "hc send"));
        }
        let wire: SendWire =
            serde_json::from_slice(&output.stdout).context("invalid JSON from hc send")?;
        Ok(SendOutcome {
            status: wire.status,
        })
    }

    pub fn list_live_by_labels(
        &self,
        labels: &[(String, String)],
    ) -> Result<Vec<LiveTerminalBrief>> {
        let mut cmd = self.command();
        cmd.arg("ls").arg("--json");
        for (k, v) in labels {
            cmd.arg("--label").arg(format!("{k}={v}"));
        }
        let output = cmd.output().context("failed to run hc ls")?;
        let listing: LiveListResponse = decode_output(output, "hc ls")?;
        Ok(listing
            .terminals
            .into_iter()
            .filter(|t| local_address(&t.address) && t.state.as_deref() != Some("finished"))
            .map(|t| LiveTerminalBrief {
                address: t.address,
                name: t.name,
                status: t.status,
                where_label: t.where_label,
            })
            .collect())
    }

    pub fn events(&self, owner: &str) -> Result<Child> {
        self.command()
            .arg("events")
            .arg("--json")
            .arg("--label")
            .arg(format!("{OWNER_LABEL}={owner}"))
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .context("failed to start hc events")
    }

    fn command(&self) -> Command {
        let mut command = Command::new(&self.binary);
        command.stdin(Stdio::null()).envs(&self.env);
        command
    }
}

fn local_address(address: &str) -> bool {
    address.strip_prefix('t').is_some_and(|id| {
        !id.is_empty()
            && id
                .bytes()
                .all(|b| b.is_ascii_digit() || b.is_ascii_lowercase())
    })
}

#[derive(Deserialize)]
struct ListResponse {
    terminals: Vec<TerminalBrief>,
}

#[derive(Deserialize)]
struct TerminalBrief {
    address: String,
}

#[derive(Deserialize)]
struct LaunchResponse {
    address: String,
}

#[derive(Deserialize)]
struct AgentLaunchWire {
    address: String,
    #[serde(default)]
    first_message: Option<FirstMessageWire>,
}

#[derive(Deserialize)]
struct FirstMessageWire {
    sent: bool,
    #[serde(default)]
    reason: Option<String>,
}

#[derive(Deserialize)]
struct WaitWire {
    ended: bool,
    reason: String,
    #[serde(default)]
    status: Option<String>,
    #[serde(default)]
    exit_code: Option<i32>,
}

#[derive(Deserialize)]
struct SendWire {
    #[serde(default)]
    status: Option<String>,
}

#[derive(Deserialize)]
struct LiveListResponse {
    #[serde(default)]
    terminals: Vec<LiveTerminalWire>,
}

#[derive(Deserialize)]
struct LiveTerminalWire {
    address: String,
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    state: Option<String>,
    #[serde(default)]
    status: Option<String>,
    #[serde(default, rename = "where")]
    where_label: Option<String>,
}

#[derive(Deserialize)]
struct HcErrorWire {
    error: HcErrorBodyWire,
}

#[derive(Deserialize)]
struct HcErrorBodyWire {
    #[serde(default)]
    kind: Option<String>,
    message: String,
}

fn classify_hc_error(output: &std::process::Output, command: &str) -> HcError {
    let stderr = String::from_utf8_lossy(&output.stderr).trim().to_owned();
    let (kind, message) = serde_json::from_str::<HcErrorWire>(&stderr)
        .map(|w| (w.error.kind, w.error.message))
        .unwrap_or_else(|_| {
            let msg = if stderr.is_empty() {
                format!("{command} exited with {}", output.status)
            } else {
                stderr
            };
            (None, msg)
        });
    match (output.status.code(), kind.as_deref()) {
        (Some(3), _) | (_, Some("not_found")) => HcError::NotFound(message),
        (Some(9), _) | (_, Some("blocked")) => HcError::Blocked(message),
        (Some(11), _) | (_, Some("finished")) => HcError::Finished(message),
        _ => HcError::Other(anyhow!("{command} failed: {message}")),
    }
}

#[derive(Deserialize)]
struct ReadResponse {
    #[serde(default = "default_complete")]
    complete: bool,
    text: String,
}

impl ReadResponse {
    fn tail(self, max_bytes: usize) -> String {
        if self.complete && self.text.len() <= max_bytes {
            return self.text;
        }
        let mut start = self
            .text
            .len()
            .saturating_sub(max_bytes.saturating_sub(TRUNCATED_MARKER.len() + 1));
        while !self.text.is_char_boundary(start) {
            start += 1;
        }
        format!("{TRUNCATED_MARKER}\n{}", &self.text[start..])
    }
}

fn default_complete() -> bool {
    true
}

#[derive(Deserialize)]
struct TerminalWire {
    address: String,
    #[serde(default)]
    labels: std::collections::HashMap<String, String>,
    state: String,
    #[serde(default)]
    exit_code: Option<i32>,
    #[serde(default)]
    signal: Option<i32>,
    #[serde(default)]
    finished_ms: Option<i64>,
}

impl TryFrom<TerminalWire> for Terminal {
    type Error = anyhow::Error;

    fn try_from(wire: TerminalWire) -> Result<Self> {
        let finished = match wire.state.as_str() {
            "live" => false,
            "finished" => true,
            other => bail!("unknown hc terminal state: {other}"),
        };
        let occurrence =
            wire.labels.get(OCCURRENCE_LABEL).cloned().ok_or_else(|| {
                anyhow!("terminal {} has no {OCCURRENCE_LABEL} label", wire.address)
            })?;
        Ok(Self {
            address: wire.address,
            occurrence,
            finished,
            exit_code: wire.exit_code,
            signal: wire.signal,
            finished_ms: wire.finished_ms,
        })
    }
}

fn decode_output<T: for<'de> Deserialize<'de>>(
    output: std::process::Output,
    command: &str,
) -> Result<T> {
    check_status_ref(&output, command)?;
    serde_json::from_slice(&output.stdout).with_context(|| format!("invalid JSON from {command}"))
}

fn check_status(output: std::process::Output, command: &str) -> Result<()> {
    check_status_ref(&output, command)
}

fn check_status_ref(output: &std::process::Output, command: &str) -> Result<()> {
    if output.status.success() {
        return Ok(());
    }
    let stderr = String::from_utf8_lossy(&output.stderr).trim().to_owned();
    if stderr.is_empty() {
        bail!("{command} exited with {}", output.status);
    }
    bail!("{command} failed ({}): {stderr}", output.status)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn terminal_wire_format_maps_state_and_labels() {
        let wire: TerminalWire = serde_json::from_str(
            r#"{
            "address":"t1", "state":"finished", "labels":{"herdr-cron-occurrence":"daily-42"},
            "exit_code":7, "signal":null, "finished_ms":1234, "reason":"exited"
        }"#,
        )
        .unwrap();
        let terminal = Terminal::try_from(wire).unwrap();
        assert_eq!(
            terminal,
            Terminal {
                address: "t1".into(),
                occurrence: "daily-42".into(),
                finished: true,
                exit_code: Some(7),
                signal: None,
                finished_ms: Some(1234),
            }
        );
    }

    #[test]
    fn live_terminal_can_have_no_exit_facts() {
        let wire: TerminalWire = serde_json::from_str(
            r#"{
            "address":"t2", "state":"live", "labels":{"herdr-cron-occurrence":"daily-43"},
            "exit_code":null, "signal":null, "finished_ms":null
        }"#,
        )
        .unwrap();
        let terminal = Terminal::try_from(wire).unwrap();
        assert!(!terminal.finished);
        assert_eq!(terminal.exit_code, None);
        assert_eq!(terminal.finished_ms, None);
    }

    #[test]
    fn read_adds_a_marker_for_incomplete_history() {
        let read: ReadResponse =
            serde_json::from_str(r#"{"complete":false,"text":"recent output"}"#).unwrap();
        assert_eq!(read.tail(100), format!("{TRUNCATED_MARKER}\nrecent output"));
        let read = ReadResponse {
            complete: true,
            text: "é".repeat(30),
        };
        let result = read.tail(40);
        assert!(result.len() <= 40 && result.ends_with('é'));
        assert!(!local_address("remote/t7"));
    }

    #[test]
    fn launch_labels_the_owner_occurrence_and_herdr_cron() -> Result<()> {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir()?;
        let fake = dir.path().join("hc");
        let args = dir.path().join("args");
        std::fs::write(
            &fake,
            format!(
                "#!/bin/sh\nprintf '%s\\n' \"$@\" > '{}'\necho '{{\"address\":\"t9\"}}'\n",
                args.display()
            ),
        )?;
        std::fs::set_permissions(&fake, std::fs::Permissions::from_mode(0o700))?;
        let address = Hc::new(fake.into_os_string()).launch("me", "job@60", "true", dir.path())?;
        assert_eq!(address, "t9");
        let args = std::fs::read_to_string(args)?;
        let labels: Vec<_> = args
            .lines()
            .zip(args.lines().skip(1))
            .filter(|(flag, _)| *flag == "--label")
            .map(|(_, label)| label)
            .collect();
        assert_eq!(
            labels,
            [
                "herdr-cron-owner=me",
                "herdr-cron-occurrence=job@60",
                "herdr-cron=true"
            ]
        );
        Ok(())
    }

    #[test]
    fn list_and_launch_json_shapes_are_supported() {
        let list: ListResponse = serde_json::from_str(r#"{"hidden_finished":0,"terminals":[{"address":"t1","state":"finished","exit_code":0}]}"#).unwrap();
        assert_eq!(list.terminals[0].address, "t1");
        let launch: LaunchResponse =
            serde_json::from_str(r#"{"address":"t2","agent":"sh","state":"live","turn":0}"#)
                .unwrap();
        assert_eq!(launch.address, "t2");
    }

    #[test]
    fn checked_in_hc_fixtures_deserialize_into_wire_types() {
        let ls: LiveListResponse =
            serde_json::from_str(include_str!("../tests/fixtures/hc-ls.json")).unwrap();
        assert_eq!(ls.terminals.len(), 2);
        assert_eq!(
            ls.terminals[0].where_label.as_deref(),
            Some("cron-test / poet")
        );
        assert_eq!(ls.terminals[0].name, None);
        assert_eq!(ls.terminals[1].name.as_deref(), Some("triage"));

        let get: TerminalWire =
            serde_json::from_str(include_str!("../tests/fixtures/hc-get.json")).unwrap();
        let terminal = Terminal::try_from(get).unwrap();
        assert_eq!(terminal.address, "t1a");
        assert_eq!(terminal.occurrence, "job1:1776000000");
        assert!(!terminal.finished);

        let run: AgentLaunchWire =
            serde_json::from_str(include_str!("../tests/fixtures/hc-run.json")).unwrap();
        assert_eq!(run.address, "t1a");
        assert_eq!(run.first_message.map(|m| m.sent), Some(true));

        let wait: WaitWire =
            serde_json::from_str(include_str!("../tests/fixtures/hc-wait.json")).unwrap();
        assert!(wait.ended);
        assert_eq!(wait.exit_code, Some(0));

        let send: SendWire =
            serde_json::from_str(include_str!("../tests/fixtures/hc-send.json")).unwrap();
        assert_eq!(send.status.as_deref(), Some("idle"));
    }
}
