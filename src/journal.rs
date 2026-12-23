//! Crash-safe atomic Write-Ahead Session Journal.
//! Persists pre-gaming OS power state to `%LOCALAPPDATA%\FrameGuardia\session_journal.json`
//! before applying Gaming Mode changes, and deletes it on clean exit.
//! If Windows crashes, loses power, or the process is killed mid-game, FrameGuardia
//! automatically replays the rollback on next launch (or immediately via `--restore`).

use crate::power::PowerManager;
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};
use windows_sys::Win32::Storage::FileSystem::{
    MoveFileExW, MOVEFILE_REPLACE_EXISTING, MOVEFILE_WRITE_THROUGH,
};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct SessionJournal {
    pub version: u32,
    pub pid: u32,
    pub started_unix_s: u64,
    pub previous_plan_guid: Option<String>,
    pub gaming_plan_guid: Option<String>,
    pub original_gaming_cap_mhz: Option<u32>,
    pub timer_resolution_boosted: bool,
    pub active_game_name: Option<String>,
}

impl SessionJournal {
    pub fn default_path() -> PathBuf {
        let base = std::env::var("LOCALAPPDATA").unwrap_or_else(|_| ".".to_string());
        PathBuf::from(base)
            .join("FrameGuardia")
            .join("session_journal.json")
    }

    pub fn capture(
        power: &PowerManager,
        active_game_name: Option<String>,
        timer_resolution_boosted: bool,
    ) -> Self {
        let started_unix_s = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        let gaming_plan_guid = power.gaming_plan_guid_str();
        let original_gaming_cap_mhz = power
            .gaming_plan_guid
            .as_ref()
            .map(|g| power.read_max_cpu_mhz(g));
        Self {
            version: 1,
            pid: std::process::id(),
            started_unix_s,
            previous_plan_guid: power.previous_or_active_non_gaming_plan_guid_str(),
            gaming_plan_guid,
            original_gaming_cap_mhz,
            timer_resolution_boosted,
            active_game_name,
        }
    }

    /// Atomically writes the journal to disk via a temp file + `MoveFileExW(REPLACE_EXISTING | WRITE_THROUGH)`.
    pub fn write_atomic(&self, path: &Path) -> Result<(), String> {
        let json = serde_json::to_string_pretty(self).map_err(|e| e.to_string())?;
        atomic_write_file(path, json.as_bytes())
    }

    pub fn load_from(path: &Path) -> Option<Self> {
        let raw = fs::read_to_string(path).ok()?;
        serde_json::from_str::<SessionJournal>(raw.trim_start_matches('\u{FEFF}')).ok()
    }

    pub fn clear_at(path: &Path) {
        let _ = fs::remove_file(path);
        let _ = fs::remove_file(path.with_extension("json.tmp"));
    }

    pub fn commit(&self) -> Result<(), String> {
        self.write_atomic(&Self::default_path())
    }

    pub fn clear() {
        Self::clear_at(&Self::default_path());
    }

    /// Checks for a leftover session journal from an interrupted session, replays power plan
    /// and CPU ceiling restoration, removes the journal, and returns a status summary.
    pub fn recover_if_present(power: &mut PowerManager) -> Option<String> {
        let path = Self::default_path();
        let journal = Self::load_from(&path)?;

        let mut actions: Vec<String> = Vec::new();
        if let Some(ref cap_guid) = journal.gaming_plan_guid {
            if let Some(cap) = journal.original_gaming_cap_mhz {
                if power.write_max_cpu_mhz_by_str(cap_guid, cap) {
                    actions.push(format!("restored gaming cap ({cap} MHz)"));
                }
            }
        }
        if let Some(ref prev_guid) = journal.previous_plan_guid {
            if let Some(msg) = power.restore_scheme_by_str(prev_guid) {
                actions.push(msg);
            }
        } else if let Some(msg) = power.restore_previous() {
            actions.push(msg);
        }

        Self::clear_at(&path);

        let game = journal
            .active_game_name
            .as_deref()
            .unwrap_or("previous gaming session");
        if actions.is_empty() {
            Some(format!(
                "Crash-safe journal recovered after interrupted session ({game})"
            ))
        } else {
            Some(format!(
                "Crash-safe journal recovered ({game}): {}",
                actions.join(" · ")
            ))
        }
    }
}

/// Atomically writes `bytes` to `path` via a sibling `.tmp` file +
/// `MoveFileExW(MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH)`.
pub fn atomic_write_file(path: &Path, bytes: &[u8]) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    let tmp = {
        let mut os = path.as_os_str().to_os_string();
        os.push(".tmp");
        PathBuf::from(os)
    };
    fs::write(&tmp, bytes).map_err(|e| e.to_string())?;

    let src_w = to_wide(&tmp);
    let dst_w = to_wide(path);
    let ok = unsafe {
        MoveFileExW(
            src_w.as_ptr(),
            dst_w.as_ptr(),
            MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH,
        )
    };
    if ok == 0 {
        let _ = fs::remove_file(&tmp);
        return Err(format!("MoveFileExW failed while writing {}", path.display()));
    }
    Ok(())
}

fn to_wide(p: &Path) -> Vec<u16> {
    use std::os::windows::ffi::OsStrExt;
    p.as_os_str()
        .encode_wide()
        .chain(std::iter::once(0))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn atomic_write_load_and_clear_roundtrip() {
        let dir = std::env::temp_dir().join("frameguardia_journal_test");
        let path = dir.join("session_journal.json");
        let j = SessionJournal {
            version: 1,
            pid: 12345,
            started_unix_s: 1_700_000_000,
            previous_plan_guid: Some("381b4222-f694-41f0-9685-ff5bb260df2e".into()),
            gaming_plan_guid: Some("11111111-2222-3333-4444-555555555555".into()),
            original_gaming_cap_mhz: Some(3100),
            timer_resolution_boosted: true,
            active_game_name: Some("VALORANT".into()),
        };

        j.write_atomic(&path).expect("atomic journal write failed");
        let loaded = SessionJournal::load_from(&path).expect("journal load failed");
        assert_eq!(loaded, j);
        assert!(!path.with_extension("json.tmp").exists());

        SessionJournal::clear_at(&path);
        assert!(!path.exists());
        let _ = fs::remove_dir_all(&dir);
    }
}
