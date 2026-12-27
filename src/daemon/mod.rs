//! Per-user login service management: LaunchAgent on macOS, `systemd --user` on Linux.

pub mod linux;
#[cfg(target_os = "macos")]
mod macos;

use anyhow::{Result, ensure};
use serde::Serialize;
use std::{
    collections::BTreeMap,
    ffi::OsString,
    fs,
    path::{Path, PathBuf},
};

/// First line of a cache directory tag, which Cargo writes into its build output directory.
const CACHEDIR_SIGNATURE: &[u8] = b"Signature: 8a477f597d28d172789f06886806bc55";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AgentSpec {
    pub home: PathBuf,
    pub program: PathBuf,
    pub environment: BTreeMap<String, OsString>,
}

impl AgentSpec {
    #[cfg(target_os = "macos")]
    pub fn plist_path(&self) -> PathBuf {
        macos::plist_path(&self.home)
    }

    pub fn log_path(&self) -> PathBuf {
        log_path(&self.home)
    }
}

pub fn service_path(home: &Path) -> PathBuf {
    #[cfg(target_os = "macos")]
    {
        macos::plist_path(home)
    }
    #[cfg(not(target_os = "macos"))]
    {
        linux::unit_path(home, None)
    }
}

pub fn log_path(home: &Path) -> PathBuf {
    #[cfg(target_os = "macos")]
    {
        macos::log_path(home)
    }
    #[cfg(not(target_os = "macos"))]
    {
        linux::log_path(home, None)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Inspection {
    pub startup: Startup,
    pub runtime: Runtime,
    pub startup_detail: Vec<String>,
    pub runtime_detail: Vec<String>,
}

/// Whether the service will start at the next login.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Startup {
    /// No service definition file.
    Missing,
    /// Valid service definition, but disabled in the service manager.
    Disabled,
    /// Valid service definition and enabled.
    Enabled,
    /// Valid service definition (or unusable expected settings), but state could not be confirmed.
    Unverifiable,
    /// Service definition is foreign, edited, stale, unsafe, or names a missing program.
    Invalid,
    /// No supported user service manager (e.g. non-systemd Linux).
    Unmanaged,
}

/// What the user service manager reports right now.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Runtime {
    Running,
    /// Not loaded, never exited, or last exited successfully.
    Stopped,
    /// Last exit was nonzero or by signal.
    Failed,
    /// The user has no desktop (Aqua) session, so no agent is expected to run.
    #[cfg_attr(not(target_os = "macos"), allow(dead_code))]
    NoGui,
    Unverifiable,
    /// No supported user service manager (e.g. non-systemd Linux).
    Unmanaged,
}

/// Outcome of `stop`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Stop {
    Stopped,
    /// Nothing was running; the reason says why.
    NotRunning(String),
}

/// The build output directory (such as Cargo's `target/`) that holds `program`, if any. A rebuild
/// or `cargo clean` can replace or delete files there, so the service must not run from it.
pub fn build_output_dir(program: &Path) -> Option<PathBuf> {
    let tagged = |dir: &Path| {
        fs::read(dir.join("CACHEDIR.TAG")).is_ok_and(|tag| tag.starts_with(CACHEDIR_SIGNATURE))
    };
    [Some(program.to_path_buf()), program.canonicalize().ok()]
        .into_iter()
        .flatten()
        .find_map(|path| {
            path.ancestors()
                .skip(1)
                .find(|dir| tagged(dir))
                .map(Path::to_path_buf)
        })
}

pub(crate) fn login_uid() -> Result<u32> {
    let (real, effective) = (nix::unistd::getuid(), nix::unistd::geteuid());
    ensure!(
        !effective.is_root() && !real.is_root(),
        "run as your login user, not root or sudo; the service belongs to your user session"
    );
    ensure!(
        real == effective,
        "real and effective user differ; run as your login user"
    );
    Ok(real.as_raw())
}

pub fn install(spec: &AgentSpec) -> Result<bool> {
    #[cfg(target_os = "macos")]
    {
        macos::install(spec)
    }
    #[cfg(not(target_os = "macos"))]
    {
        linux::install(spec)
    }
}

pub fn restart(home: &Path) -> Result<bool> {
    #[cfg(target_os = "macos")]
    {
        macos::restart(home)
    }
    #[cfg(not(target_os = "macos"))]
    {
        linux::restart(home)
    }
}

pub fn stop(home: &Path) -> Result<Stop> {
    #[cfg(target_os = "macos")]
    {
        macos::stop(home)
    }
    #[cfg(not(target_os = "macos"))]
    {
        linux::stop(home)
    }
}

pub fn uninstall(home: &Path) -> Result<bool> {
    #[cfg(target_os = "macos")]
    {
        macos::uninstall(home)
    }
    #[cfg(not(target_os = "macos"))]
    {
        linux::uninstall(home)
    }
}

pub fn inspect(spec: &AgentSpec) -> Inspection {
    #[cfg(target_os = "macos")]
    {
        macos::inspect(spec)
    }
    #[cfg(not(target_os = "macos"))]
    {
        linux::inspect(spec)
    }
}
