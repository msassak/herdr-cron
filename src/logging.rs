//! Log `serve` diagnostics to stderr or a self-rotating log file.

use anyhow::{Context, Result};
use std::{
    fs::{self, DirBuilder, File, OpenOptions},
    io::{self, Write},
    os::unix::fs::{DirBuilderExt as _, OpenOptionsExt as _},
    path::{Path, PathBuf},
};

const LOG_DIR_MODE: u32 = 0o700;
const LOG_FILE_MODE: u32 = 0o600;

/// Size-bounded rotating file writer (`path` -> `path.1` .. `path.<backups>`).
pub struct RotatingFile {
    path: PathBuf,
    max_bytes: u64,
    backups: u32,
    file: File,
    written: u64,
}

impl RotatingFile {
    pub fn open(path: PathBuf, max_bytes: u64, backups: u32) -> Result<Self> {
        if let Some(parent) = path.parent() {
            DirBuilder::new()
                .recursive(true)
                .mode(LOG_DIR_MODE)
                .create(parent)
                .with_context(|| format!("create log directory {}", parent.display()))?;
        }
        let file =
            open_append(&path).with_context(|| format!("open log file {}", path.display()))?;
        let written = file
            .metadata()
            .with_context(|| format!("inspect log file {}", path.display()))?
            .len();
        let mut writer = Self {
            path,
            max_bytes: max_bytes.max(1),
            backups,
            file,
            written,
        };
        if writer.written >= writer.max_bytes {
            writer
                .rotate()
                .with_context(|| format!("rotate log file {}", writer.path.display()))?;
        }
        Ok(writer)
    }

    fn rotate(&mut self) -> io::Result<()> {
        self.file.flush()?;
        if self.backups == 0 {
            self.file = open_truncate(&self.path)?;
            self.written = 0;
            return Ok(());
        }
        let oldest = backup_path(&self.path, self.backups);
        match fs::remove_file(&oldest) {
            Ok(()) => {}
            Err(err) if err.kind() == io::ErrorKind::NotFound => {}
            Err(err) => return Err(err),
        }
        for index in (1..self.backups).rev() {
            let src = backup_path(&self.path, index);
            let dst = backup_path(&self.path, index + 1);
            match fs::rename(&src, &dst) {
                Ok(()) => {}
                Err(err) if err.kind() == io::ErrorKind::NotFound => {}
                Err(err) => return Err(err),
            }
        }
        match fs::rename(&self.path, backup_path(&self.path, 1)) {
            Ok(()) => {}
            Err(err) if err.kind() == io::ErrorKind::NotFound => {}
            Err(err) => return Err(err),
        }
        self.file = open_truncate(&self.path)?;
        self.written = 0;
        Ok(())
    }
}

impl Write for RotatingFile {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        if self.written > 0 && self.written.saturating_add(buf.len() as u64) > self.max_bytes {
            self.rotate()?;
        }
        let n = self.file.write(buf)?;
        self.written = self.written.saturating_add(n as u64);
        Ok(n)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.file.flush()
    }
}

fn backup_path(path: &Path, index: u32) -> PathBuf {
    let mut os = path.as_os_str().to_os_string();
    os.push(format!(".{index}"));
    PathBuf::from(os)
}

fn open_append(path: &Path) -> io::Result<File> {
    OpenOptions::new()
        .create(true)
        .append(true)
        .mode(LOG_FILE_MODE)
        .open(path)
}

fn open_truncate(path: &Path) -> io::Result<File> {
    OpenOptions::new()
        .create(true)
        .write(true)
        .truncate(true)
        .mode(LOG_FILE_MODE)
        .open(path)
}

pub fn init(file: Option<(&Path, u64, u32)>) -> Result<()> {
    let mut builder =
        env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("info"));
    if let Some((path, max_bytes, backups)) = file {
        let writer = RotatingFile::open(path.to_path_buf(), max_bytes, backups)?;
        builder.target(env_logger::Target::Pipe(Box::new(writer)));
    } else {
        builder.target(env_logger::Target::Stderr);
    }
    builder
        .format(|buf, record| {
            let timestamp = buf.timestamp_millis();
            let level = record.level();
            for line in record.args().to_string().lines() {
                writeln!(buf, "{timestamp} herdr-cron {level}: {line}")?;
            }
            Ok(())
        })
        .init();
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rotating_file_rolls_over_and_caps_backup_count() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("daemon.log");
        let mut log = RotatingFile::open(path.clone(), 20, 2).unwrap();

        for i in 0..6 {
            writeln!(log, "entry-{i:02}-padding").unwrap();
        }
        log.flush().unwrap();

        assert!(path.is_file());
        assert!(backup_path(&path, 1).is_file());
        assert!(backup_path(&path, 2).is_file());
        assert!(!backup_path(&path, 3).exists());

        let current = fs::read_to_string(&path).unwrap();
        assert!(current.contains("entry-05"), "{current}");
        let prev = fs::read_to_string(backup_path(&path, 1)).unwrap();
        assert!(prev.contains("entry-04"), "{prev}");
    }

    #[test]
    fn rotating_file_with_zero_backups_truncates_in_place() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("daemon.log");
        let mut log = RotatingFile::open(path.clone(), 16, 0).unwrap();

        writeln!(log, "first-line-12345").unwrap();
        writeln!(log, "second-line-6789").unwrap();
        log.flush().unwrap();

        assert!(!backup_path(&path, 1).exists());
        let contents = fs::read_to_string(&path).unwrap();
        assert!(contents.contains("second-line"), "{contents}");
        assert!(!contents.contains("first-line"), "{contents}");
    }

    #[test]
    fn rotating_file_rotates_preexisting_oversized_file_on_open() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("daemon.log");
        fs::write(&path, "already-exceeds-the-limit-on-disk\n").unwrap();

        let mut log = RotatingFile::open(path.clone(), 16, 2).unwrap();
        writeln!(log, "fresh").unwrap();
        log.flush().unwrap();

        assert_eq!(fs::read_to_string(&path).unwrap(), "fresh\n");
        assert_eq!(
            fs::read_to_string(backup_path(&path, 1)).unwrap(),
            "already-exceeds-the-limit-on-disk\n"
        );
    }
}
