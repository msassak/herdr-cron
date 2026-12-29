//! Pure `fresh` and `send` agent workflows over an injected `AgentCore`.

use crate::{
    config::FreshMode,
    hc::{
        Hc, HcError, LaunchAgentResult, LaunchAgentSpec, LiveTerminalBrief, SendOutcome,
        WaitOutcome,
    },
    output::{CliError, ErrorKind},
};
use anyhow::{Result, anyhow};
use serde::Serialize;
use std::{fmt::Write as _, path::PathBuf};

pub const HERDR_SPACE_LABEL: &str = "herdr.space";

pub trait AgentCore {
    fn run_agent(&self, spec: &LaunchAgentSpec) -> Result<LaunchAgentResult>;
    fn wait_terminal(&self, target: &str, timeout: Option<u64>) -> Result<WaitOutcome>;
    fn send_message(
        &self,
        target: &str,
        text: &str,
        wait: bool,
        timeout: Option<u64>,
    ) -> std::result::Result<SendOutcome, HcError>;
    fn read(&self, address: &str) -> Result<String>;
    fn kill(&self, address: &str) -> Result<()>;
    fn remove(&self, address: &str) -> Result<()>;
    fn list_live_by_labels(&self, labels: &[(String, String)]) -> Result<Vec<LiveTerminalBrief>>;
}

impl AgentCore for Hc {
    fn run_agent(&self, spec: &LaunchAgentSpec) -> Result<LaunchAgentResult> {
        Hc::run_agent(self, spec)
    }
    fn wait_terminal(&self, target: &str, timeout: Option<u64>) -> Result<WaitOutcome> {
        Hc::wait_terminal(self, target, timeout)
    }
    fn send_message(
        &self,
        target: &str,
        text: &str,
        wait: bool,
        timeout: Option<u64>,
    ) -> std::result::Result<SendOutcome, HcError> {
        Hc::send_message(self, target, text, wait, timeout)
    }
    fn read(&self, address: &str) -> Result<String> {
        Hc::read(self, address)
    }
    fn kill(&self, address: &str) -> Result<()> {
        Hc::kill(self, address)
    }
    fn remove(&self, address: &str) -> Result<()> {
        Hc::remove(self, address)
    }
    fn list_live_by_labels(&self, labels: &[(String, String)]) -> Result<Vec<LiveTerminalBrief>> {
        Hc::list_live_by_labels(self, labels)
    }
}

#[derive(Clone, Debug)]
pub struct FreshRequest {
    pub template: Option<String>,
    pub command: Vec<String>,
    pub task: Option<String>,
    pub space: Option<String>,
    pub cwd: Option<PathBuf>,
    pub name: Option<String>,
    pub mode: FreshMode,
    pub timeout: Option<u64>,
    pub keep: bool,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct FreshReport {
    pub terminal: String,
    pub space: Option<String>,
    pub mode: FreshMode,
    pub status: Option<String>,
    pub exit_code: Option<i32>,
    pub cleaned_up: bool,
    pub output: Option<String>,
}

impl FreshReport {
    pub fn render_human(&self) -> String {
        let mut out = String::new();
        let _ = writeln!(out, "terminal: {}", self.terminal);
        if let Some(space) = &self.space {
            let _ = writeln!(out, "space: {space}");
        }
        let _ = writeln!(out, "mode: {}", self.mode.as_str());
        if let Some(status) = &self.status {
            let _ = writeln!(out, "status: {status}");
        }
        if let Some(code) = self.exit_code {
            let _ = writeln!(out, "exit_code: {code}");
        }
        let _ = writeln!(out, "cleaned_up: {}", self.cleaned_up);
        if let Some(output) = self.output.as_deref().filter(|s| !s.is_empty()) {
            let _ = writeln!(out, "output:");
            for line in output.lines() {
                let _ = writeln!(out, "  {line}");
            }
        }
        out
    }
}

pub fn fresh(
    core: &impl AgentCore,
    req: &FreshRequest,
) -> std::result::Result<FreshReport, CliError> {
    let mut argv = match (&req.template, req.command.is_empty()) {
        (Some(template), true) => vec![template.clone()],
        (None, false) => req.command.clone(),
        (Some(_), false) => {
            return Err(CliError::new(
                ErrorKind::Config,
                anyhow!("pass either --template or --command, not both"),
            ));
        }
        (None, true) => {
            return Err(CliError::new(
                ErrorKind::Config,
                anyhow!("pass --template <name> or --command <program>"),
            ));
        }
    };
    if let Some(task) = &req.task {
        argv.push(task.clone());
    }

    let mut labels = Vec::new();
    if let Some(space) = &req.space {
        labels.push((HERDR_SPACE_LABEL.to_owned(), space.clone()));
    }

    let spec = LaunchAgentSpec {
        argv,
        cwd: req.cwd.clone(),
        name: req.name.clone(),
        labels,
        keep: req.keep,
    };
    let launched = core.run_agent(&spec)?;
    if launched.first_message_sent == Some(false) {
        let reason = launched
            .first_message_reason
            .unwrap_or_else(|| "unknown reason".to_owned());
        return Err(CliError::new(
            ErrorKind::Error,
            anyhow!(
                "first message was not delivered to {} ({reason}); terminal left running for inspection",
                launched.address
            ),
        ));
    }

    if req.mode == FreshMode::Open {
        return Ok(FreshReport {
            terminal: launched.address,
            space: req.space.clone(),
            mode: FreshMode::Open,
            status: None,
            exit_code: None,
            cleaned_up: false,
            output: None,
        });
    }

    let waited = core.wait_terminal(&launched.address, req.timeout)?;
    let output = core.read(&launched.address)?;
    let nonzero_exit = waited.exit_code.filter(|&code| code != 0);
    let needs_attention =
        !waited.ended || matches!(waited.status.as_deref(), Some("blocked" | "error"));
    let cleaned_up = if needs_attention {
        false
    } else {
        if waited.reason != "exit" {
            core.kill(&launched.address)?;
        }
        core.remove(&launched.address)?;
        true
    };

    if let Some(code) = nonzero_exit {
        let detail = output.trim();
        let msg = if detail.is_empty() {
            format!("terminal {} exited with code {code}", launched.address)
        } else {
            format!(
                "terminal {} exited with code {code}\n{detail}",
                launched.address
            )
        };
        return Err(CliError::new(ErrorKind::Error, anyhow!("{msg}")));
    }

    if waited.status.as_deref() == Some("error") {
        let detail = output.trim();
        let msg = if detail.is_empty() {
            format!(
                "terminal {} reported error status; left running for inspection",
                launched.address
            )
        } else {
            format!(
                "terminal {} reported error status; left running for inspection\n{detail}",
                launched.address
            )
        };
        return Err(CliError::new(ErrorKind::Error, anyhow!("{msg}")));
    }

    Ok(FreshReport {
        terminal: launched.address,
        space: req.space.clone(),
        mode: FreshMode::Wait,
        status: waited.status.or(Some(waited.reason)),
        exit_code: waited.exit_code,
        cleaned_up,
        output: Some(output),
    })
}

#[derive(Clone, Debug)]
pub struct SendRequest {
    pub agent: Option<String>,
    pub labels: Vec<(String, String)>,
    pub space: Option<String>,
    pub text: String,
    pub wait: bool,
    pub timeout: Option<u64>,
    pub ensure_template: Option<String>,
    pub cwd: Option<PathBuf>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct SendReport {
    pub terminal: String,
    pub space: Option<String>,
    pub spawned: bool,
    pub status: Option<String>,
    pub output: Option<String>,
}

impl SendReport {
    pub fn render_human(&self) -> String {
        let mut out = String::new();
        let _ = writeln!(out, "terminal: {}", self.terminal);
        if let Some(space) = &self.space {
            let _ = writeln!(out, "space: {space}");
        }
        let _ = writeln!(out, "spawned: {}", self.spawned);
        if let Some(status) = &self.status {
            let _ = writeln!(out, "status: {status}");
        }
        if let Some(output) = self.output.as_deref().filter(|s| !s.is_empty()) {
            let _ = writeln!(out, "output:");
            for line in output.lines() {
                let _ = writeln!(out, "  {line}");
            }
        }
        out
    }
}

fn tab_name(where_label: &str) -> Option<&str> {
    where_label.rsplit_once(" / ").map(|(_, tab)| tab)
}

fn narrow_to_single_agent(matches: Vec<LiveTerminalBrief>) -> Vec<LiveTerminalBrief> {
    if matches.len() <= 1 {
        return matches;
    }
    let agents: Vec<_> = matches
        .iter()
        .filter(|t| t.status.is_some())
        .cloned()
        .collect();
    if agents.len() == 1 { agents } else { matches }
}

fn ambiguous_error(many: &[LiveTerminalBrief]) -> CliError {
    let addrs: Vec<&str> = many.iter().map(|t| t.address.as_str()).collect();
    CliError::new(
        ErrorKind::Config,
        anyhow!(
            "multiple live terminals match ({}); disambiguate with --space, a unique `hc` --name, \
             or a label (`hc label {} role=<name>` + `--label role=<name>`)",
            addrs.join(", "),
            addrs[0]
        ),
    )
}

fn resolve_target(
    core: &impl AgentCore,
    req: &SendRequest,
) -> std::result::Result<Option<String>, CliError> {
    if req.agent.is_none() && req.labels.is_empty() && req.space.is_none() {
        return Err(CliError::new(
            ErrorKind::Config,
            anyhow!("specify --agent, --label, or --space to target a terminal"),
        ));
    }
    if req.labels.is_empty() && req.space.is_none() {
        let name = req.agent.as_deref().unwrap();
        if let Ok(live) = core.list_live_by_labels(&[]) {
            if live
                .iter()
                .any(|t| t.name.as_deref() == Some(name) || t.address == name)
            {
                return Ok(Some(name.to_owned()));
            }
            let by_tab = narrow_to_single_agent(
                live.into_iter()
                    .filter(|t| t.where_label.as_deref().and_then(tab_name) == Some(name))
                    .collect(),
            );
            match by_tab.as_slice() {
                [] => {}
                [only] => return Ok(Some(only.address.clone())),
                many => return Err(ambiguous_error(many)),
            }
        }
        return Ok(Some(name.to_owned()));
    }

    let mut query_labels = req.labels.clone();
    if let Some(space) = &req.space {
        query_labels.push((HERDR_SPACE_LABEL.to_owned(), space.clone()));
    }
    let mut matches = core.list_live_by_labels(&query_labels)?;
    if let Some(name) = &req.agent {
        matches.retain(|t| {
            t.name.as_deref() == Some(name.as_str())
                || t.address == *name
                || t.where_label.as_deref().and_then(tab_name) == Some(name.as_str())
        });
    }
    let matches = narrow_to_single_agent(matches);
    match matches.as_slice() {
        [] => Ok(None),
        [only] => Ok(Some(only.address.clone())),
        many => Err(ambiguous_error(many)),
    }
}

fn ensure_spawn(
    core: &impl AgentCore,
    req: &SendRequest,
    template: &str,
) -> std::result::Result<SendReport, CliError> {
    let mut labels = req.labels.clone();
    if let Some(space) = &req.space {
        labels.push((HERDR_SPACE_LABEL.to_owned(), space.clone()));
    }
    let spec = LaunchAgentSpec {
        argv: vec![template.to_owned(), req.text.clone()],
        cwd: req.cwd.clone(),
        name: req.agent.clone(),
        labels,
        keep: true,
    };
    let launched = core.run_agent(&spec)?;
    if launched.first_message_sent == Some(false) {
        let reason = launched
            .first_message_reason
            .unwrap_or_else(|| "unknown reason".to_owned());
        return Err(CliError::new(
            ErrorKind::Error,
            anyhow!(
                "first message was not delivered to {} ({reason}); terminal left running",
                launched.address
            ),
        ));
    }
    let (status, output) = if req.wait {
        let waited = core.wait_terminal(&launched.address, req.timeout)?;
        let out = core.read(&launched.address)?;
        (waited.status.or(Some(waited.reason)), Some(out))
    } else {
        (None, None)
    };
    Ok(SendReport {
        terminal: launched.address,
        space: req.space.clone(),
        spawned: true,
        status,
        output,
    })
}

pub fn send(core: &impl AgentCore, req: &SendRequest) -> std::result::Result<SendReport, CliError> {
    let Some(target) = resolve_target(core, req)? else {
        if let Some(template) = &req.ensure_template {
            return ensure_spawn(core, req, template);
        }
        return Err(CliError::new(
            ErrorKind::NotFound,
            anyhow!("no live terminal matches target"),
        ));
    };

    match core.send_message(&target, &req.text, req.wait, req.timeout) {
        Ok(outcome) => {
            let output = if req.wait {
                Some(core.read(&target)?)
            } else {
                None
            };
            Ok(SendReport {
                terminal: target,
                space: req.space.clone(),
                spawned: false,
                status: outcome.status,
                output,
            })
        }
        Err(HcError::Blocked(msg)) => Err(CliError::new(
            ErrorKind::Blocked,
            anyhow!(
                "terminal {target} is blocked waiting for human input ({msg}); refusing to force-send"
            ),
        )),
        Err(HcError::NotFound(msg)) => {
            if let Some(template) = &req.ensure_template {
                ensure_spawn(core, req, template)
            } else {
                Err(CliError::new(
                    ErrorKind::NotFound,
                    anyhow!("terminal {target} not found ({msg})"),
                ))
            }
        }
        Err(HcError::Finished(msg)) => Err(CliError::new(
            ErrorKind::Error,
            anyhow!("terminal {target} is already finished ({msg})"),
        )),
        Err(HcError::Other(err)) => Err(CliError::new(ErrorKind::Error, err)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;

    #[derive(Default)]
    struct FakeCore {
        launched: RefCell<Vec<LaunchAgentSpec>>,
        killed: RefCell<Vec<String>>,
        removed: RefCell<Vec<String>>,
        launch_result: RefCell<Option<LaunchAgentResult>>,
        wait_result: RefCell<Option<WaitOutcome>>,
        send_result: RefCell<Option<std::result::Result<SendOutcome, HcError>>>,
        read_output: RefCell<String>,
        live_list: RefCell<Vec<LiveTerminalBrief>>,
    }

    impl AgentCore for FakeCore {
        fn run_agent(&self, spec: &LaunchAgentSpec) -> Result<LaunchAgentResult> {
            self.launched.borrow_mut().push(spec.clone());
            Ok(self
                .launch_result
                .borrow()
                .clone()
                .unwrap_or(LaunchAgentResult {
                    address: "t99".into(),
                    first_message_sent: Some(true),
                    first_message_reason: None,
                }))
        }
        fn wait_terminal(&self, _target: &str, _timeout: Option<u64>) -> Result<WaitOutcome> {
            Ok(self.wait_result.borrow().clone().unwrap_or(WaitOutcome {
                ended: true,
                reason: "status".into(),
                status: Some("done".into()),
                exit_code: None,
            }))
        }
        fn send_message(
            &self,
            _target: &str,
            _text: &str,
            _wait: bool,
            _timeout: Option<u64>,
        ) -> std::result::Result<SendOutcome, HcError> {
            self.send_result
                .borrow_mut()
                .take()
                .unwrap_or(Ok(SendOutcome {
                    status: Some("done".into()),
                }))
        }
        fn read(&self, _address: &str) -> Result<String> {
            Ok(self.read_output.borrow().clone())
        }
        fn kill(&self, address: &str) -> Result<()> {
            self.killed.borrow_mut().push(address.to_owned());
            Ok(())
        }
        fn remove(&self, address: &str) -> Result<()> {
            self.removed.borrow_mut().push(address.to_owned());
            Ok(())
        }
        fn list_live_by_labels(
            &self,
            _labels: &[(String, String)],
        ) -> Result<Vec<LiveTerminalBrief>> {
            Ok(self.live_list.borrow().clone())
        }
    }

    #[test]
    fn fresh_open_attaches_space_and_checks_first_message() {
        let core = FakeCore::default();
        let req = FreshRequest {
            template: Some("reviewer".into()),
            command: vec![],
            task: Some("Review PR".into()),
            space: Some("sp123".into()),
            cwd: Some(PathBuf::from("/tmp")),
            name: Some("review".into()),
            mode: FreshMode::Open,
            timeout: None,
            keep: false,
        };
        let report = fresh(&core, &req).unwrap();
        assert_eq!(report.terminal, "t99");
        assert_eq!(report.mode, FreshMode::Open);
        assert!(!report.cleaned_up);
        assert!(core.killed.borrow().is_empty());
        assert_eq!(
            core.launched.borrow()[0].labels,
            vec![("herdr.space".into(), "sp123".into())]
        );

        *core.launch_result.borrow_mut() = Some(LaunchAgentResult {
            address: "t100".into(),
            first_message_sent: Some(false),
            first_message_reason: Some("trust dialog".into()),
        });
        let err = fresh(&core, &req).unwrap_err();
        assert!(format!("{:#}", err.source).contains("trust dialog"));
    }

    #[test]
    fn fresh_wait_cleans_up_on_done_and_preserves_blocked() {
        let core = FakeCore::default();
        *core.read_output.borrow_mut() = "summary line".into();
        let req = FreshRequest {
            template: Some("reviewer".into()),
            command: vec![],
            task: Some("Review".into()),
            space: Some("sp123".into()),
            cwd: None,
            name: None,
            mode: FreshMode::Wait,
            timeout: Some(60),
            keep: false,
        };
        let report = fresh(&core, &req).unwrap();
        assert!(report.cleaned_up);
        assert_eq!(report.output.as_deref(), Some("summary line"));
        assert_eq!(*core.killed.borrow(), vec!["t99".to_owned()]);
        assert_eq!(*core.removed.borrow(), vec!["t99".to_owned()]);

        let blocked_core = FakeCore::default();
        *blocked_core.wait_result.borrow_mut() = Some(WaitOutcome {
            ended: true,
            reason: "status".into(),
            status: Some("blocked".into()),
            exit_code: None,
        });
        let report = fresh(&blocked_core, &req).unwrap();
        assert!(!report.cleaned_up);
        assert_eq!(report.status.as_deref(), Some("blocked"));
        assert!(blocked_core.killed.borrow().is_empty());
        assert!(blocked_core.removed.borrow().is_empty());

        // Nonzero exit code cleans up finished terminal and returns Err with output.
        let failed_core = FakeCore::default();
        *failed_core.read_output.borrow_mut() = "OAuth refresh failed\n".into();
        *failed_core.wait_result.borrow_mut() = Some(WaitOutcome {
            ended: true,
            reason: "exit".into(),
            status: None,
            exit_code: Some(1),
        });
        let err = fresh(&failed_core, &req).unwrap_err();
        let msg = format!("{:#}", err.source);
        assert!(
            msg.contains("exited with code 1") && msg.contains("OAuth refresh failed"),
            "{msg}"
        );
        assert!(failed_core.killed.borrow().is_empty());
        assert_eq!(*failed_core.removed.borrow(), vec!["t99".to_owned()]);
    }

    #[test]
    fn send_refuses_blocked_and_supports_ensure_on_not_found() {
        let core = FakeCore::default();
        *core.send_result.borrow_mut() = Some(Err(HcError::Blocked("permission".into())));
        let req = SendRequest {
            agent: Some("triage".into()),
            labels: vec![],
            space: None,
            text: "Check CI".into(),
            wait: false,
            timeout: None,
            ensure_template: None,
            cwd: None,
        };
        let err = send(&core, &req).unwrap_err();
        assert_eq!(err.kind, ErrorKind::Blocked);

        // NotFound without --ensure fails with NotFound.
        *core.send_result.borrow_mut() = Some(Err(HcError::NotFound("no terminal".into())));
        let err = send(&core, &req).unwrap_err();
        assert_eq!(err.kind, ErrorKind::NotFound);

        // NotFound with --ensure launches the template with keep=true.
        *core.send_result.borrow_mut() = Some(Err(HcError::NotFound("no terminal".into())));
        let ensure_req = SendRequest {
            space: Some("sp1".into()),
            ensure_template: Some("triage-tpl".into()),
            ..req
        };
        let report = send(&core, &ensure_req).unwrap();
        assert!(report.spawned);
        assert_eq!(report.terminal, "t99");
        assert!(core.launched.borrow()[0].keep);
    }

    #[test]
    fn send_resolves_herdr_tab_name_and_rejects_ambiguous_panes() {
        let core = FakeCore::default();
        *core.live_list.borrow_mut() = vec![
            LiveTerminalBrief {
                address: "t15j".into(),
                name: None,
                status: Some("idle".into()),
                where_label: Some("cron-test / poet".into()),
            },
            LiveTerminalBrief {
                address: "t15s".into(),
                name: None,
                status: None, // plain shell in same tab
                where_label: Some("cron-test / poet".into()),
            },
        ];
        let req = SendRequest {
            agent: Some("poet".into()),
            labels: vec![],
            space: Some("sp5d98".into()),
            text: "Write a sonnet".into(),
            wait: false,
            timeout: None,
            ensure_template: None,
            cwd: None,
        };
        let report = send(&core, &req).unwrap();
        assert_eq!(report.terminal, "t15j");

        // Bare --agent without --space also resolves unique Herdr tab name.
        let bare_req = SendRequest {
            space: None,
            ..req.clone()
        };
        let report = send(&core, &bare_req).unwrap();
        assert_eq!(report.terminal, "t15j");

        // Two agents in the same tab: refuse to guess and report disambiguation hint.
        core.live_list.borrow_mut()[1].status = Some("idle".into());
        let err = send(&core, &req).unwrap_err();
        assert_eq!(err.kind, ErrorKind::Config);
        let msg = format!("{:#}", err.source);
        assert!(
            msg.contains("t15j") && msg.contains("t15s") && msg.contains("hc label"),
            "{msg}"
        );
    }
}
