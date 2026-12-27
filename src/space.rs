//! Public-API Herdr space resolution (`sp...` ID, `[spaces]` in `config.toml`, or `herdr-app ls`).

use anyhow::{Context, Result, bail};
use serde::Deserialize;
use std::{
    collections::BTreeMap,
    process::{Command, Stdio},
};

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct LiveSpace {
    pub id: String,
    pub name: String,
    pub machine: Option<String>,
}

/// True when `value` looks like a Herdr space ID (`sp` followed by ASCII alphanumerics).
pub fn is_space_id(value: &str) -> bool {
    value
        .strip_prefix("sp")
        .is_some_and(|rest| !rest.is_empty() && rest.bytes().all(|b| b.is_ascii_alphanumeric()))
}

#[derive(Deserialize)]
struct AppLsResponse {
    #[serde(default)]
    spaces: Vec<AppSpaceWire>,
}

#[derive(Deserialize)]
struct AppSpaceWire {
    id: String,
    name: String,
    #[serde(default)]
    machine: Option<String>,
}

pub fn parse_app_ls(bytes: &[u8]) -> Result<Vec<LiveSpace>> {
    let parsed: AppLsResponse =
        serde_json::from_slice(bytes).context("invalid JSON from `herdr-app ls`")?;
    Ok(parsed
        .spaces
        .into_iter()
        .map(|s| LiveSpace {
            id: s.id,
            name: s.name,
            machine: s.machine,
        })
        .collect())
}

/// Queries `herdr-app ls` when Herdr.app is running. Returns `None` if unavailable.
pub fn probe_herdr_app() -> Option<Vec<LiveSpace>> {
    let output = Command::new("herdr-app")
        .arg("ls")
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    parse_app_ls(&output.stdout).ok()
}

/// Pure space resolution:
/// 1. Raw `sp...` ID -> use directly (works offline).
/// 2. `[spaces]` entry in `config.toml` -> use mapped ID (works offline).
/// 3. Local space name from `herdr-app ls` (when Herdr.app is running).
/// 4. Clear error explaining how to configure `[spaces]` or pass a space ID.
pub fn resolve(
    input: &str,
    configured: &BTreeMap<String, String>,
    live: Option<&[LiveSpace]>,
) -> Result<String> {
    let key = input.trim();
    if key.is_empty() {
        bail!("space name or ID must not be empty");
    }
    if is_space_id(key) {
        return Ok(key.to_owned());
    }
    if let Some(id) = configured.get(key) {
        return Ok(id.clone());
    }
    let Some(spaces) = live else {
        bail!(
            "space `{key}` is not mapped in [spaces] in config.toml and Herdr.app is not running; \
             pass a space ID (`sp...`) or map `{key} = \"sp...\"` under [spaces] in config.toml"
        );
    };
    let matches: Vec<&LiveSpace> = spaces
        .iter()
        .filter(|s| s.machine.is_none() && s.name == key)
        .collect();
    match matches.as_slice() {
        [only] => Ok(only.id.clone()),
        [] => bail!(
            "space `{key}` not found in Herdr; run `herdr-app ls` to list spaces \
             or map it under [spaces] in config.toml"
        ),
        many => {
            let ids: Vec<&str> = many.iter().map(|s| s.id.as_str()).collect();
            bail!(
                "multiple local spaces are named `{key}` ({}); pass a space ID directly \
                 or map it under [spaces] in config.toml",
                ids.join(", ")
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn local(id: &str, name: &str) -> LiveSpace {
        LiveSpace {
            id: id.to_owned(),
            name: name.to_owned(),
            machine: None,
        }
    }

    #[test]
    fn space_id_validation() {
        assert!(is_space_id("sp2a3e089871ad2f6351e351596bbca352"));
        assert!(!is_space_id("sp"));
        assert!(!is_space_id("herdr-cron"));
        assert!(!is_space_id("sp-bad"));
        assert!(!is_space_id(""));
    }

    #[test]
    fn resolves_id_then_config_then_live_spaces() {
        let configured = BTreeMap::from([("work".into(), "sp111".into())]);
        let live = vec![
            local("sp222", "herdr-cron"),
            LiveSpace {
                id: "sp999".into(),
                name: "herdr-cron".into(),
                machine: Some("vps".into()),
            },
        ];

        assert_eq!(resolve("sp000abc", &configured, None).unwrap(), "sp000abc");
        assert_eq!(resolve("work", &configured, None).unwrap(), "sp111");
        assert_eq!(
            resolve("herdr-cron", &configured, Some(&live)).unwrap(),
            "sp222"
        );
    }

    #[test]
    fn reports_missing_offline_and_ambiguous_spaces() {
        let empty = BTreeMap::new();
        let offline = resolve("work", &empty, None).unwrap_err();
        assert!(format!("{offline:#}").contains("Herdr.app is not running"));

        let missing = resolve("nope", &empty, Some(&[local("sp1", "other")])).unwrap_err();
        assert!(format!("{missing:#}").contains("not found in Herdr"));

        let dup = resolve(
            "api",
            &empty,
            Some(&[local("sp1", "api"), local("sp2", "api")]),
        )
        .unwrap_err();
        let msg = format!("{dup:#}");
        assert!(
            msg.contains("multiple local spaces") && msg.contains("sp1") && msg.contains("sp2")
        );
    }

    #[test]
    fn parses_herdr_app_ls_json() {
        let raw = br#"{"spaces":[{"id":"sp1","name":"cron","machine":null},{"id":"sp2","name":"vps","machine":"box"}]}"#;
        let parsed = parse_app_ls(raw).unwrap();
        assert_eq!(parsed.len(), 2);
        assert_eq!(parsed[0], local("sp1", "cron"));
        assert_eq!(parsed[1].machine.as_deref(), Some("box"));

        let fixture = parse_app_ls(include_bytes!("../tests/fixtures/herdr-app-ls.json")).unwrap();
        assert_eq!(fixture.len(), 1);
        assert_eq!(fixture[0].name, "cron-test");
        assert!(is_space_id(&fixture[0].id));
    }
}
