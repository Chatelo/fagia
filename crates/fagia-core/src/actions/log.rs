//! The action log: one JSON object per line for every clean, restore and
//! signal, so what fagia did can always be reviewed (and trashed items
//! restored with `fagia undo`).

use super::trash::Trashed;
use crate::model::now_epoch;
use crate::paths::JsonPath;
use crate::{Error, Result};
use serde::{Deserialize, Serialize};
use std::fs::OpenOptions;
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};

/// Rotate to `actions.jsonl.1` beyond this size.
const ROTATE_AT: u64 = 5 << 20;
/// Rotated files kept (`.1` newest .. `.5` oldest). About 15 k entries
/// fit in each, so `undo` and the history reach back roughly 90 k actions;
/// only beyond that does the oldest file go.
const KEEP: u32 = 5;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, schemars::JsonSchema)]
pub struct LogEntry {
    pub time: i64,
    pub run: String,
    pub action: String,
    pub target: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target_bytes: Option<String>,
    pub size: u64,
    pub outcome: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
    /// Where a trashed item went, for restore.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub trash_path: Option<String>,
    /// Exact bytes, base64, when `trash_path` is not UTF-8.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub trash_path_bytes: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub trash_info: Option<String>,
    /// Exact bytes, base64, when `trash_info` is not UTF-8.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub trash_info_bytes: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pid: Option<u32>,
}

impl LogEntry {
    pub fn new(run: &str, action: &str, target: &Path, size: u64, outcome: &str) -> Self {
        let j = JsonPath::new(target);
        Self {
            time: now_epoch(),
            run: run.to_string(),
            action: action.to_string(),
            target: j.path,
            target_bytes: j.path_bytes,
            size,
            outcome: outcome.to_string(),
            detail: None,
            trash_path: None,
            trash_path_bytes: None,
            trash_info: None,
            trash_info_bytes: None,
            pid: None,
        }
    }

    /// Records where the item went, exactly, so undo can find it again.
    pub(super) fn set_trashed(&mut self, t: &Trashed) {
        let path = JsonPath::new(&t.trash_path);
        let info = JsonPath::new(&t.info_path);
        self.trash_path = Some(path.path);
        self.trash_path_bytes = path.path_bytes;
        self.trash_info = Some(info.path);
        self.trash_info_bytes = info.path_bytes;
    }

    pub(super) fn exact_trash_path(&self) -> Option<PathBuf> {
        exact(&self.trash_path, &self.trash_path_bytes)
    }

    pub(super) fn exact_trash_info(&self) -> Option<PathBuf> {
        exact(&self.trash_info, &self.trash_info_bytes)
    }
}

fn exact(path: &Option<String>, path_bytes: &Option<String>) -> Option<PathBuf> {
    path.clone().map(|path| {
        JsonPath {
            path,
            path_bytes: path_bytes.clone(),
        }
        .to_path()
    })
}

#[derive(Debug, Clone)]
pub struct ActionLog {
    path: PathBuf,
    rotate_at: u64,
}

impl ActionLog {
    pub fn default_path(state_dir: &Path) -> PathBuf {
        state_dir.join("fagia/actions.jsonl")
    }

    pub fn new(path: PathBuf) -> Self {
        Self {
            path,
            rotate_at: ROTATE_AT,
        }
    }

    fn rotated(&self, n: u32) -> PathBuf {
        self.path.with_extension(format!("jsonl.{n}"))
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn append(&self, entry: &LogEntry) -> Result<()> {
        let io = |source| Error::Io {
            path: self.path.clone(),
            source,
        };
        if let Some(dir) = self.path.parent() {
            std::fs::create_dir_all(dir).map_err(io)?;
        }
        // The CLI and the TUI may append at once; the lock keeps rotation
        // and the write together. Released when `lock` drops.
        let lock = OpenOptions::new()
            .create(true)
            .append(true)
            .open(self.path.with_extension("jsonl.lock"))
            .map_err(io)?;
        rustix::fs::flock(&lock, rustix::fs::FlockOperation::LockExclusive)
            .map_err(|e| io(e.into()))?;
        if std::fs::metadata(&self.path).is_ok_and(|m| m.len() > self.rotate_at) {
            // Shift .1 -> .2 ... -> .KEEP; the rename onto .KEEP drops the
            // oldest file, the only history ever discarded.
            for n in (1..KEEP).rev() {
                let from = self.rotated(n);
                if from.exists() {
                    std::fs::rename(&from, self.rotated(n + 1)).map_err(io)?;
                }
            }
            std::fs::rename(&self.path, self.rotated(1)).map_err(io)?;
        }
        let mut f = OpenOptions::new()
            .create(true)
            .append(true)
            .open(&self.path)
            .map_err(io)?;
        let mut line = serde_json::to_string(entry).map_err(|e| Error::Other(e.to_string()))?;
        line.push('\n');
        // One write per entry: a line is never split by another writer.
        f.write_all(line.as_bytes()).map_err(io)?;
        f.sync_data().map_err(io)
    }

    /// All entries, oldest first (rotated file included).
    pub fn read(&self) -> Vec<LogEntry> {
        let mut out = Vec::new();
        let files = (1..=KEEP)
            .rev()
            .map(|n| self.rotated(n))
            .chain([self.path.clone()]);
        for p in files {
            if let Ok(f) = std::fs::File::open(&p) {
                out.extend(
                    BufReader::new(f)
                        .lines()
                        .map_while(std::io::Result::ok)
                        .filter_map(|l| serde_json::from_str(&l).ok()),
                );
            }
        }
        out
    }
}

/// `YYYY-MM-DDThh:mm:ss` in UTC.
pub fn format_utc(epoch: i64) -> String {
    let days = epoch.div_euclid(86_400);
    let secs = epoch.rem_euclid(86_400);
    // Howard Hinnant's civil-from-days.
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!(
        "{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}",
        secs / 3600,
        secs % 3600 / 60,
        secs % 60
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn utc_formatting() {
        assert_eq!(format_utc(0), "1970-01-01T00:00:00");
        assert_eq!(format_utc(1_790_000_000), "2026-09-21T14:13:20");
        assert_eq!(format_utc(951_782_400), "2000-02-29T00:00:00");
    }

    #[test]
    fn append_and_read_back() {
        let tmp = tempfile::tempdir().unwrap();
        let log = ActionLog::new(tmp.path().join("s/actions.jsonl"));
        let mut e = LogEntry::new("r1", "trash", Path::new("/x/target"), 42, "ok");
        e.trash_path = Some("/t/files/target".into());
        log.append(&e).unwrap();
        log.append(&LogEntry::new(
            "r1",
            "trash",
            Path::new("/x/y"),
            1,
            "skipped",
        ))
        .unwrap();
        let back = log.read();
        assert_eq!(back.len(), 2);
        assert_eq!(back[0], e);
    }

    /// Rotation keeps KEEP files and reads them back oldest first.
    #[test]
    fn rotation_keeps_history_in_order() {
        let tmp = tempfile::tempdir().unwrap();
        let mut log = ActionLog::new(tmp.path().join("actions.jsonl"));
        log.rotate_at = 1; // rotate before every append after the first
        let n = KEEP as usize + 3;
        for i in 0..n {
            log.append(&LogEntry::new(
                &format!("r{i}"),
                "trash",
                Path::new("/x"),
                1,
                "ok",
            ))
            .unwrap();
        }
        let runs: Vec<String> = log.read().into_iter().map(|e| e.run).collect();
        let want: Vec<String> = (n - KEEP as usize - 1..n)
            .map(|i| format!("r{i}"))
            .collect();
        assert_eq!(runs, want);
    }
}
