//! Lightweight Gaming Session History & A/B Performance Comparator.
//! Records per-session FPS, 1% / 0.1% Lows, frametime, stutter spikes, thermal step-downs,
//! PresentMode, and peak GPU temperature to `%LOCALAPPDATA%\FrameGuardia\sessions.json`
//! (capped at 24 sessions, < 15 KB on disk) so users can compare Stock vs. FrameGuardia runs.

use crate::fps::PresentMode;
use crate::telemetry::{BottleneckState, TelemetrySnapshot};
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

const MAX_SESSIONS: usize = 24;
const MIN_AUTO_SAVE_SECS: u64 = 15;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SessionRecord {
    pub id: u64,
    pub game_name: String,
    pub exe: String,
    pub timestamp_label: String,
    pub duration_secs: u64,
    pub optimized: bool,
    pub cpu_cap_mhz: u32,
    pub avg_fps: f32,
    pub avg_1_low: f32,
    pub avg_0_1_low: f32,
    pub avg_frametime_ms: f32,
    pub stutters: u32,
    pub peak_gpu_temp_c: u32,
    pub avg_cpu_mhz: u32,
    pub thermal_step_downs: u32,
    pub present_mode: String,
    #[serde(default)]
    pub dominant_bottleneck: String,
}

#[derive(Debug, Clone, Copy)]
pub struct SessionDiff {
    pub fps_delta_pct: Option<f32>,
    pub low1_delta_pct: Option<f32>,
    pub low01_delta_pct: Option<f32>,
    pub ft_delta_ms: Option<f32>,
    pub temp_delta_c: i32,
    pub stutter_delta: i32,
}

impl SessionDiff {
    /// Computes candidate (B) relative to baseline (A). Positive FPS% = faster; negative temp/ft/stutters = better.
    pub fn compare(baseline_a: &SessionRecord, candidate_b: &SessionRecord) -> Self {
        let pct = |a: f32, b: f32| -> Option<f32> {
            if a > 0.5 && b > 0.5 {
                Some(((b - a) / a) * 100.0)
            } else {
                None
            }
        };
        let ft_delta_ms = if baseline_a.avg_frametime_ms > 0.1 && candidate_b.avg_frametime_ms > 0.1
        {
            Some(candidate_b.avg_frametime_ms - baseline_a.avg_frametime_ms)
        } else {
            None
        };
        Self {
            fps_delta_pct: pct(baseline_a.avg_fps, candidate_b.avg_fps),
            low1_delta_pct: pct(baseline_a.avg_1_low, candidate_b.avg_1_low),
            low01_delta_pct: pct(baseline_a.avg_0_1_low, candidate_b.avg_0_1_low),
            ft_delta_ms,
            temp_delta_c: candidate_b.peak_gpu_temp_c as i32 - baseline_a.peak_gpu_temp_c as i32,
            stutter_delta: candidate_b.stutters as i32 - baseline_a.stutters as i32,
        }
    }
}

/// Zero-allocation running accumulator for the active gaming session.
pub struct ActiveSessionTracker {
    game_name: String,
    exe: String,
    started_id: u64,
    timestamp_label: String,
    duration_secs: u64,
    optimized_ticks: u32,
    total_ticks: u32,
    last_cap_mhz: u32,
    fps_sum: f64,
    fps_cnt: u32,
    low1_sum: f64,
    low1_cnt: u32,
    low01_sum: f64,
    low01_cnt: u32,
    ft_sum: f64,
    ft_cnt: u32,
    max_stutter_window: u32,
    peak_gpu_temp_c: u32,
    cpu_mhz_sum: u64,
    cpu_mhz_cnt: u32,
    thermal_step_downs: u32,
    last_present_mode: PresentMode,
    bnd_counts: [u32; 4], // [Balanced, CpuBound, GpuBound, ThermalBound]
}

impl ActiveSessionTracker {
    pub fn start(game_name: String, exe: String, timestamp_label: String, cap_mhz: u32) -> Self {
        let started_id = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(1);
        Self {
            game_name,
            exe,
            started_id,
            timestamp_label,
            duration_secs: 0,
            optimized_ticks: 0,
            total_ticks: 0,
            last_cap_mhz: cap_mhz,
            fps_sum: 0.0,
            fps_cnt: 0,
            low1_sum: 0.0,
            low1_cnt: 0,
            low01_sum: 0.0,
            low01_cnt: 0,
            ft_sum: 0.0,
            ft_cnt: 0,
            max_stutter_window: 0,
            peak_gpu_temp_c: 0,
            cpu_mhz_sum: 0,
            cpu_mhz_cnt: 0,
            thermal_step_downs: 0,
            last_present_mode: PresentMode::Unknown,
            bnd_counts: [0; 4],
        }
    }

    pub fn record_tick(&mut self, snap: &TelemetrySnapshot, gaming_mode: bool, cap_mhz: u32) {
        self.total_ticks = self.total_ticks.saturating_add(1);
        if gaming_mode {
            self.optimized_ticks = self.optimized_ticks.saturating_add(1);
        }
        self.last_cap_mhz = cap_mhz;
        if let Some(g) = &snap.active_game {
            self.duration_secs = self.duration_secs.max(g.session_secs);
        }
        if let Some(fps) = snap.fps {
            self.fps_sum += fps as f64;
            self.fps_cnt += 1;
        }
        if let Some(l1) = snap.fps_1_low {
            self.low1_sum += l1 as f64;
            self.low1_cnt += 1;
        }
        if let Some(l01) = snap.fps_0_1_low {
            self.low01_sum += l01 as f64;
            self.low01_cnt += 1;
        }
        if let Some(ft) = snap.frametime_ms {
            self.ft_sum += ft as f64;
            self.ft_cnt += 1;
        }
        self.max_stutter_window = self.max_stutter_window.max(snap.stutter_count);
        if snap.gpu_temp_available {
            self.peak_gpu_temp_c = self.peak_gpu_temp_c.max(snap.gpu_temp_c);
        }
        if snap.effective_cpu_mhz > 0 {
            self.cpu_mhz_sum += snap.effective_cpu_mhz as u64;
            self.cpu_mhz_cnt += 1;
        }
        if snap.present_mode != PresentMode::Unknown {
            self.last_present_mode = snap.present_mode;
        }
        match snap.bottleneck {
            BottleneckState::Balanced => self.bnd_counts[0] += 1,
            BottleneckState::CpuBound => self.bnd_counts[1] += 1,
            BottleneckState::GpuBound => self.bnd_counts[2] += 1,
            BottleneckState::ThermalBound => self.bnd_counts[3] += 1,
            BottleneckState::Unknown => {}
        }
    }

    pub fn note_step_down(&mut self) {
        self.thermal_step_downs = self.thermal_step_downs.saturating_add(1);
    }

    pub fn finish(self, min_duration_secs: u64) -> Option<SessionRecord> {
        let dur = self.duration_secs.max(self.total_ticks as u64);
        if dur < min_duration_secs {
            return None;
        }
        let avg = |sum: f64, cnt: u32| -> f32 {
            if cnt > 0 {
                (sum / cnt as f64) as f32
            } else {
                0.0
            }
        };
        let avg_cpu_mhz = if self.cpu_mhz_cnt > 0 {
            (self.cpu_mhz_sum / self.cpu_mhz_cnt as u64) as u32
        } else {
            0
        };
        let dominant_bottleneck = {
            let labels = ["BAL", "CPU-BND", "GPU-BND", "THERM"];
            self.bnd_counts
                .iter()
                .enumerate()
                .max_by_key(|&(_, &c)| c)
                .filter(|&(_, &c)| c > 0)
                .map(|(idx, _)| labels[idx].to_string())
                .unwrap_or_else(|| "--".into())
        };
        Some(SessionRecord {
            id: self.started_id,
            game_name: self.game_name,
            exe: self.exe,
            timestamp_label: self.timestamp_label,
            duration_secs: dur,
            optimized: self.optimized_ticks * 2 >= self.total_ticks.max(1),
            cpu_cap_mhz: self.last_cap_mhz,
            avg_fps: avg(self.fps_sum, self.fps_cnt),
            avg_1_low: avg(self.low1_sum, self.low1_cnt),
            avg_0_1_low: avg(self.low01_sum, self.low01_cnt),
            avg_frametime_ms: avg(self.ft_sum, self.ft_cnt),
            stutters: self.max_stutter_window,
            peak_gpu_temp_c: self.peak_gpu_temp_c,
            avg_cpu_mhz,
            thermal_step_downs: self.thermal_step_downs,
            present_mode: self.last_present_mode.short_label().into(),
            dominant_bottleneck,
        })
    }

    pub fn finish_auto(self) -> Option<SessionRecord> {
        self.finish(MIN_AUTO_SAVE_SECS)
    }
}

pub struct SessionStore {
    pub records: Vec<SessionRecord>,
}

impl SessionStore {
    pub fn default_path() -> PathBuf {
        let base = std::env::var("LOCALAPPDATA").unwrap_or_else(|_| ".".to_string());
        PathBuf::from(base).join("FrameGuardia").join("sessions.json")
    }

    pub fn load() -> Self {
        Self::load_from(&Self::default_path())
    }

    pub fn load_from(path: &Path) -> Self {
        let records = fs::read_to_string(path)
            .ok()
            .and_then(|raw| {
                serde_json::from_str::<Vec<SessionRecord>>(raw.trim_start_matches('\u{FEFF}')).ok()
            })
            .unwrap_or_default();
        Self { records }
    }

    pub fn save(&self) {
        self.save_to(&Self::default_path());
    }

    pub fn save_to(&self, path: &Path) {
        if let Some(dir) = path.parent() {
            let _ = fs::create_dir_all(dir);
        }
        if let Ok(json) = serde_json::to_string_pretty(&self.records) {
            let _ = fs::write(path, json);
        }
    }

    pub fn push(&mut self, rec: SessionRecord) {
        self.records.insert(0, rec);
        if self.records.len() > MAX_SESSIONS {
            self.records.truncate(MAX_SESSIONS);
        }
        self.save();
    }

    pub fn clear(&mut self) {
        self.records.clear();
        self.save();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn session_diff_computes_accurate_ab_deltas() {
        let base = SessionRecord {
            id: 1,
            game_name: "VALORANT".into(),
            exe: "VALORANT-Win64-Shipping.exe".into(),
            timestamp_label: "12:00".into(),
            duration_secs: 600,
            optimized: false,
            cpu_cap_mhz: 0,
            avg_fps: 200.0,
            avg_1_low: 120.0,
            avg_0_1_low: 80.0,
            avg_frametime_ms: 5.0,
            stutters: 9,
            peak_gpu_temp_c: 86,
            avg_cpu_mhz: 3900,
            thermal_step_downs: 0,
            present_mode: "cFLIP".into(),
            dominant_bottleneck: "CPU-BND".into(),
        };
        let opt = SessionRecord {
            id: 2,
            optimized: true,
            cpu_cap_mhz: 3100,
            avg_fps: 220.0,
            avg_1_low: 156.0,
            avg_0_1_low: 112.0,
            avg_frametime_ms: 4.5,
            stutters: 2,
            peak_gpu_temp_c: 76,
            avg_cpu_mhz: 3100,
            thermal_step_downs: 1,
            present_mode: "iFLIP".into(),
            ..base.clone()
        };

        let d = SessionDiff::compare(&base, &opt);
        assert!((d.fps_delta_pct.unwrap() - 10.0).abs() < 0.01);
        assert!((d.low1_delta_pct.unwrap() - 30.0).abs() < 0.01);
        assert!((d.low01_delta_pct.unwrap() - 40.0).abs() < 0.01);
        assert!((d.ft_delta_ms.unwrap() + 0.5).abs() < 0.01);
        assert_eq!(d.temp_delta_c, -10);
        assert_eq!(d.stutter_delta, -7);
    }

    #[test]
    fn store_roundtrips_and_caps_at_max() {
        let dir = std::env::temp_dir().join("frameguardia_sessions_test");
        let path = dir.join("sessions.json");
        let mut store = SessionStore { records: Vec::new() };
        for i in 0..30u64 {
            store.records.insert(
                0,
                SessionRecord {
                    id: i,
                    game_name: format!("Game {i}"),
                    exe: "game.exe".into(),
                    timestamp_label: "13:00".into(),
                    duration_secs: 120,
                    optimized: true,
                    cpu_cap_mhz: 3100,
                    avg_fps: 144.0,
                    avg_1_low: 110.0,
                    avg_0_1_low: 90.0,
                    avg_frametime_ms: 6.9,
                    stutters: 0,
                    peak_gpu_temp_c: 72,
                    avg_cpu_mhz: 3100,
                    thermal_step_downs: 0,
                    present_mode: "iFLIP".into(),
                    dominant_bottleneck: "BAL".into(),
                },
            );
            if store.records.len() > MAX_SESSIONS {
                store.records.truncate(MAX_SESSIONS);
            }
        }
        store.save_to(&path);
        let reloaded = SessionStore::load_from(&path);
        assert_eq!(reloaded.records.len(), MAX_SESSIONS);
        assert_eq!(reloaded.records[0].id, 29);
        let _ = fs::remove_dir_all(&dir);
    }
}
