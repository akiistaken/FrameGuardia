//! Persistent rolling file logger for FrameGuardia (`%LOCALAPPDATA%\FrameGuardia\activity.log`).
//! Appends timestamped entries across sessions and automatically rotates to `activity.log.1`
//! when the active file exceeds `MAX_LOG_BYTES` (512 KB), keeping disk usage bounded (~1 MB max).

use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use windows_sys::Win32::Storage::FileSystem::{
    MoveFileExW, MOVEFILE_REPLACE_EXISTING, MOVEFILE_WRITE_THROUGH,
};

const MAX_LOG_BYTES: u64 = 512 * 1024;

pub struct RollingLogger {
    path: PathBuf,
    max_bytes: u64,
    dir_ensured: bool,
}

impl RollingLogger {
    pub fn default_path() -> PathBuf {
        let base = std::env::var("LOCALAPPDATA").unwrap_or_else(|_| ".".to_string());
        PathBuf::from(base).join("FrameGuardia").join("activity.log")
    }

    pub fn new() -> Self {
        Self::with_path_and_limit(Self::default_path(), MAX_LOG_BYTES)
    }

    pub fn with_path_and_limit(path: PathBuf, max_bytes: u64) -> Self {
        Self {
            path,
            max_bytes: max_bytes.max(1024),
            dir_ensured: false,
        }
    }

    pub fn write_session_banner(&mut self, version: &str) {
        let ts = local_ymd_hms();
        let exe = std::env::current_exe()
            .map(|p| p.display().to_string())
            .unwrap_or_else(|_| "?".into());
        let line = format!("\n=== FrameGuardia v{version} started at {ts} · {exe} ===\n");
        self.append_raw(&line);
    }

    pub fn append(&mut self, level: &str, message: &str) {
        let ts = local_ymd_hms();
        let tag = match level {
            "ok" => "OK  ",
            "warn" => "WARN",
            "err" | "error" => "ERR ",
            _ => "INFO",
        };
        let clean = message.replace(['\r', '\n'], " ");
        let line = format!("[{ts}] [{tag}] {clean}\n");
        self.append_raw(&line);
    }

    fn append_raw(&mut self, text: &str) {
        if !self.dir_ensured {
            if let Some(parent) = self.path.parent() {
                let _ = fs::create_dir_all(parent);
            }
            self.dir_ensured = true;
        }

        if let Ok(meta) = fs::metadata(&self.path) {
            if meta.len().saturating_add(text.len() as u64) > self.max_bytes {
                self.rotate();
            }
        }

        if let Ok(mut file) = OpenOptions::new()
            .create(true)
            .append(true)
            .open(&self.path)
        {
            let _ = file.write_all(text.as_bytes());
        }
    }

    fn rotate(&self) {
        let backup = rotated_path(&self.path);
        let src_w = to_wide(&self.path);
        let dst_w = to_wide(&backup);
        let ok = unsafe {
            MoveFileExW(
                src_w.as_ptr(),
                dst_w.as_ptr(),
                MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH,
            )
        };
        if ok == 0 {
            let _ = fs::remove_file(&backup);
            let _ = fs::rename(&self.path, &backup);
        }
    }
}

fn rotated_path(path: &Path) -> PathBuf {
    let mut os = path.as_os_str().to_os_string();
    os.push(".1");
    PathBuf::from(os)
}

fn to_wide(p: &Path) -> Vec<u16> {
    use std::os::windows::ffi::OsStrExt;
    p.as_os_str()
        .encode_wide()
        .chain(std::iter::once(0))
        .collect()
}

pub fn local_ymd_hms() -> String {
    #[repr(C)]
    struct SystemTime {
        year: u16,
        month: u16,
        dow: u16,
        day: u16,
        hour: u16,
        minute: u16,
        second: u16,
        ms: u16,
    }
    unsafe extern "system" {
        fn GetLocalTime(lp_system_time: *mut SystemTime);
    }
    let mut st = SystemTime {
        year: 0,
        month: 0,
        dow: 0,
        day: 0,
        hour: 0,
        minute: 0,
        second: 0,
        ms: 0,
    };
    unsafe {
        GetLocalTime(&mut st);
    }
    format!(
        "{:04}-{:02}-{:02} {:02}:{:02}:{:02}",
        st.year, st.month, st.day, st.hour, st.minute, st.second
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn appends_and_rotates_cleanly() {
        let dir = std::env::temp_dir().join("frameguardia_logger_test");
        let _ = fs::remove_dir_all(&dir);
        let log_path = dir.join("activity.log");
        let mut logger = RollingLogger::with_path_and_limit(log_path.clone(), 1024);

        logger.write_session_banner("1.1.2");
        for i in 0..16 {
            logger.append("ok", &format!("Test entry number {i} with padding payload"));
        }

        let active = fs::read_to_string(&log_path).expect("active log should exist");
        let backup = fs::read_to_string(rotated_path(&log_path)).expect("rotated log should exist");
        assert!(active.contains("[OK  ]"));
        assert!(backup.contains("=== FrameGuardia v1.1.2 started"));
        assert!(active.len() <= 1024);

        // Writing many more lines should rotate cleanly without exceeding bounds
        for i in 16..50 {
            logger.append("warn", &format!("Second wave entry {i} with padding payload"));
        }
        let active2 = fs::read_to_string(&log_path).expect("active log after 2nd rotation");
        let backup2 = fs::read_to_string(rotated_path(&log_path)).expect("backup log after 2nd rotation");
        assert!(active2.contains("[WARN]"));
        assert!(active2.len() <= 1024);
        assert!(backup2.len() <= 1024);

        let _ = fs::remove_dir_all(&dir);
    }
}
