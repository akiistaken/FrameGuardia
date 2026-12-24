use crate::config::{
    AppConfig, CoreMode, CrosshairConfig, GameArchetype, GameProfile, OverlayConfig,
    OverlayVisibility,
};
use crate::fps::FpsMonitor;
use crate::journal::SessionJournal;
use crate::logger::RollingLogger;
use crate::ping::PingMonitor;
use crate::power::{cpu_ceiling_scale, CpuCeilingScale, PowerManager};
use crate::sessions::{ActiveSessionTracker, SessionStore};
use crate::system::{
    audit_windows_gaming_health, clean_temp_directories, is_autostart_enabled,
    is_mouse_acceleration_enabled, list_pickable_processes, purge_standby_memory, set_autostart,
    set_ifeo_high_priority_for_exes, set_mouse_acceleration, set_windows_game_mode, BoostOutcome,
    GameBooster, HealthCheckItem, ProcessTamer, RunningAppInfo,
};
use crate::telemetry::{HardwareInfo, TelemetryMonitor, TelemetrySnapshot};
use std::collections::VecDeque;
use std::sync::{Arc, Mutex};
use std::time::Instant;

#[derive(Debug, Clone)]
pub struct HistoryPoint {
    pub cpu_mhz: u32,
    pub gpu_temp: u32,
}

#[derive(Debug, Clone)]
pub struct LogEntry {
    pub time: String,
    pub level: String,
    pub message: String,
}

#[derive(Debug, Clone)]
pub struct ToastPayload {
    pub title: String,
    pub subtitle: String,
    pub accent_emerald: bool,
}

#[derive(Debug, Clone)]
pub struct TickOutcome {
    pub visual: TrayVisualState,
    pub tooltip: String,
    pub toast: Option<ToastPayload>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TrayVisualState {
    Standby,
    ActiveCool,
    ThermalGuard,
}

pub struct FrameGuardiaEngine {
    pub config: AppConfig,
    pub power: PowerManager,
    pub tamer: ProcessTamer,
    pub booster: GameBooster,
    pub monitor: TelemetryMonitor,
    pub fps_monitor: FpsMonitor,
    pub ping_monitor: PingMonitor,
    pub last_snapshot: TelemetrySnapshot,
    pub gaming_mode_active: bool,
    pub manual_override: bool,
    pub overlay_manual_toggle: Option<bool>,
    pub crosshair_manual_toggle: Option<bool>,
    pub current_effective_cap_mhz: u32,
    pub autostart_enabled: bool,
    was_game_running: bool,
    game_absent_since: Option<Instant>,
    etw_admin_warned: bool,
    etw_error_logged: Option<String>,
    active_profile_id: Option<String>,
    active_game_exe: Option<String>,
    last_step_down: Option<Instant>,
    last_bg_sweep: Instant,
    last_on_ac_power: bool,
    cool_recovery_ticks: u32,
    pub history: VecDeque<HistoryPoint>,
    pub logs: VecDeque<LogEntry>,
    file_logger: RollingLogger,
    pub sessions: SessionStore,
    active_session: Option<ActiveSessionTracker>,
    pub health_audit: Vec<HealthCheckItem>,
    async_logs: Arc<Mutex<Vec<(String, String)>>>,
}

impl FrameGuardiaEngine {
    pub fn new() -> Self {
        let config = AppConfig::load();
        let mut power = PowerManager::new();
        let journal_recovery = SessionJournal::recover_if_present(&mut power);
        let tamer = ProcessTamer::new();
        let booster = GameBooster::new();
        let mut monitor = TelemetryMonitor::new();
        let (plan_name, plan_cap) = power.active_plan_info();
        let (initial_snap, initial_prof_id) = monitor.sample(&config, plan_name, plan_cap);
        let target_mhz = config.target_cpu_mhz;
        let autostart_enabled = is_autostart_enabled();
        let health_audit = audit_windows_gaming_health(power.gaming_plan_guid.is_some());
        let sessions = SessionStore::load();

        let initial_ac = initial_snap.on_ac_power;
        let mut engine = Self {
            config,
            power,
            tamer,
            booster,
            monitor,
            fps_monitor: FpsMonitor::new(),
            ping_monitor: PingMonitor::new(),
            last_snapshot: initial_snap,
            gaming_mode_active: false,
            manual_override: false,
            overlay_manual_toggle: None,
            crosshair_manual_toggle: None,
            current_effective_cap_mhz: target_mhz,
            autostart_enabled,
            was_game_running: false,
            game_absent_since: None,
            etw_admin_warned: false,
            etw_error_logged: None,
            active_profile_id: None,
            active_game_exe: None,
            last_step_down: None,
            last_bg_sweep: Instant::now() - std::time::Duration::from_secs(10),
            last_on_ac_power: initial_ac,
            cool_recovery_ticks: 0,
            history: VecDeque::with_capacity(64),
            logs: VecDeque::with_capacity(84),
            file_logger: RollingLogger::new(),
            sessions,
            active_session: None,
            health_audit,
            async_logs: Arc::new(Mutex::new(Vec::new())),
        };

        engine
            .file_logger
            .write_session_banner(env!("CARGO_PKG_VERSION"));

        engine.log(
            "info",
            format!(
                "FrameGuardia v{} ready ({} mode · {}) · {} profiles · build {}",
                env!("CARGO_PKG_VERSION"),
                if engine.monitor.hw.is_elevated { "Admin" } else { "Standard" },
                engine.booster.topology_label(),
                engine.config.games.len(),
                option_env!("FG_GIT_HASH").unwrap_or("nogit")
            ),
        );
        engine.log(
            "info",
            format!(
                "Hardware: {} ({}T) · {} [{}]",
                engine.monitor.hw.cpu_name,
                engine.monitor.hw.cpu_cores,
                engine.monitor.hw.gpu_name,
                engine.monitor.hw.gpu_backend
            ),
        );
        if let Some(rec) = journal_recovery {
            engine.log("warn", rec);
        }
        engine.log(
            "ok",
            "FrameGuardia Core & Thermal auto-engine armed (zero-injection user-mode).",
        );

        // If a game is ALREADY running when FrameGuardia starts, engage all optimizations immediately!
        if let Some(g) = engine.last_snapshot.active_game.clone() {
            engine.was_game_running = true;
            engine.active_profile_id = initial_prof_id.clone();
            engine.active_game_exe = Some(g.exe.clone());
            let prof = initial_prof_id
                .as_deref()
                .and_then(|id| engine.config.games.iter().find(|p| p.id == id));
            let target = engine.effective_desired_cap(prof, engine.last_snapshot.on_ac_power);
            engine.log(
                "ok",
                format!(
                    "{} already running (PID {}) — auto-engaging full optimization suite{}",
                    g.name,
                    g.pid,
                    if !engine.last_snapshot.on_ac_power {
                        format!(" [Battery Guard {target} MHz]")
                    } else {
                        String::new()
                    }
                ),
            );
            engine.active_session = Some(ActiveSessionTracker::start(
                g.name.clone(),
                g.exe.clone(),
                local_hm(),
                target,
            ));
            engine.activate_gaming_mode(target, Some(g.pid), Some(g.exe.as_str()), true);
            engine.sync_overlay_collectors();
        }
        engine
    }

    /// Computes the desired CPU ceiling in MHz for the active profile and power source.
    /// On battery power, enforces the thermal/battery safety cap even for uncapped `cpu_bound` games.
    fn effective_desired_cap(&self, prof: Option<&GameProfile>, on_ac: bool) -> u32 {
        if !on_ac {
            return self.config.step_down_floor_mhz.clamp(2200, 3200);
        }
        self.config.effective_cpu_mhz(prof)
    }

    /// Finalizes and persists any active gaming session tracker (if it meets the minimum duration).
    fn finalize_active_session(&mut self) {
        if let Some(tracker) = self.active_session.take() {
            if let Some(rec) = tracker.finish_auto() {
                let msg = if rec.avg_fps > 0.5 {
                    format!(
                        "Session saved: {} ({}m {:02}s · Avg {:.0} FPS · 1%L {:.0} · 0.1%L {:.0} · Stutters {} · Peak {}°C · {} · {})",
                        rec.game_name,
                        rec.duration_secs / 60,
                        rec.duration_secs % 60,
                        rec.avg_fps,
                        rec.avg_1_low,
                        rec.avg_0_1_low,
                        rec.stutters,
                        rec.peak_gpu_temp_c,
                        rec.present_mode,
                        rec.dominant_bottleneck,
                    )
                } else {
                    format!(
                        "Session saved: {} ({}m {:02}s · Peak {}°C · {})",
                        rec.game_name,
                        rec.duration_secs / 60,
                        rec.duration_secs % 60,
                        rec.peak_gpu_temp_c,
                        rec.dominant_bottleneck,
                    )
                };
                self.sessions.push(rec);
                self.log("ok", msg);
            }
        }
    }

    pub fn hardware(&self) -> &HardwareInfo {
        &self.monitor.hw
    }

    pub fn cpu_scale(&self) -> CpuCeilingScale {
        cpu_ceiling_scale(self.monitor.hw.cpu_base_mhz)
    }

    pub fn refresh_health_audit(&mut self) {
        self.health_audit = audit_windows_gaming_health(self.power.gaming_plan_guid.is_some());
    }

    /// Reacts to AC ↔ Battery transitions (called from both `WM_POWERBROADCAST` and `tick()`).
    pub fn handle_power_source_change(&mut self, on_ac: bool) -> Option<ToastPayload> {
        if on_ac == self.last_on_ac_power {
            return None;
        }
        self.last_on_ac_power = on_ac;
        if !self.gaming_mode_active {
            self.log(
                "info",
                if on_ac {
                    "Power source → AC Adapter"
                } else {
                    "Power source → Battery"
                },
            );
            return None;
        }

        if !on_ac {
            let bat_cap = self.config.step_down_floor_mhz.clamp(2200, 3200);
            self.current_effective_cap_mhz = bat_cap;
            self.power.apply_live_cap(bat_cap);
            self.log(
                "warn",
                format!("Unplugged → Battery Power: stepped CPU ceiling to {bat_cap} MHz for thermal & battery safety"),
            );
            if self.config.show_optimization_toast {
                return Some(ToastPayload {
                    title: "Battery Power Guard".into(),
                    subtitle: format!("Unplugged · Cooling cap {bat_cap} MHz engaged"),
                    accent_emerald: false,
                });
            }
        } else {
            let prof = self
                .active_profile_id
                .as_deref()
                .and_then(|id| self.config.games.iter().find(|g| g.id == id));
            let desired = self.config.effective_cpu_mhz(prof);
            self.current_effective_cap_mhz = desired;
            self.power.apply_live_cap(desired);
            self.log(
                "ok",
                format!(
                    "AC Power connected — restored full Gaming ceiling ({})",
                    format_mhz(desired)
                ),
            );
            if self.config.show_optimization_toast {
                return Some(ToastPayload {
                    title: "AC Power Restored".into(),
                    subtitle: format!("Full Gaming Mode · Cap {}", format_mhz(desired)),
                    accent_emerald: true,
                });
            }
        }
        None
    }

    pub fn handle_power_broadcast(&mut self) -> Option<ToastPayload> {
        let (on_ac, pct) = crate::system::get_ac_battery_status();
        self.last_snapshot.on_ac_power = on_ac;
        self.last_snapshot.battery_pct = pct;
        self.handle_power_source_change(on_ac)
    }

    pub fn toggle_health_item(&mut self, id: &str) {
        match id {
            "game_mode" => {
                let cur_on = self
                    .health_audit
                    .iter()
                    .find(|i| i.id == "game_mode")
                    .map(|i| i.status == crate::system::HealthStatus::Optimal)
                    .unwrap_or(true);
                if set_windows_game_mode(!cur_on) {
                    self.log(
                        "ok",
                        format!(
                            "Windows Game Mode {}",
                            if !cur_on { "enabled" } else { "disabled" }
                        ),
                    );
                }
            }
            "mouse_accel" => {
                let cur_accel = is_mouse_acceleration_enabled();
                if set_mouse_acceleration(!cur_accel) {
                    self.log(
                        "ok",
                        if cur_accel {
                            "Enhance Pointer Precision disabled (1:1 Raw Mouse Precision active)"
                        } else {
                            "Enhance Pointer Precision re-enabled"
                        },
                    );
                }
            }
            _ => {}
        }
        self.refresh_health_audit();
    }

    pub fn clear_sessions(&mut self) {
        self.sessions.clear();
        self.log("info", "Cleared saved gaming session history");
    }

    pub fn save_current_session_snapshot(&mut self) -> bool {
        if let Some(tracker) = self.active_session.take() {
            let name = self
                .last_snapshot
                .active_game
                .as_ref()
                .map(|g| g.name.clone())
                .unwrap_or_else(|| "Manual Snapshot".into());
            let exe = self
                .last_snapshot
                .active_game
                .as_ref()
                .map(|g| g.exe.clone())
                .unwrap_or_default();
            if let Some(rec) = tracker.finish(1) {
                self.sessions.push(rec);
                self.log("ok", format!("Saved session snapshot for {name}"));
                // Re-arm tracker if the game is still running
                if self.last_snapshot.active_game.is_some() {
                    self.active_session = Some(ActiveSessionTracker::start(
                        name,
                        exe,
                        local_hm(),
                        self.current_effective_cap_mhz,
                    ));
                }
                return true;
            }
        }
        false
    }

    pub fn log(&mut self, level: &str, message: impl Into<String>) {
        let msg = message.into();
        self.file_logger.append(level, &msg);
        let now = local_hms();
        self.logs.push_back(LogEntry {
            time: now,
            level: level.to_string(),
            message: msg,
        });
        while self.logs.len() > 80 {
            self.logs.pop_front();
        }
    }

    fn drain_async_logs(&mut self) {
        let pending = {
            if let Ok(mut q) = self.async_logs.lock() {
                if q.is_empty() {
                    return;
                }
                std::mem::take(&mut *q)
            } else {
                return;
            }
        };
        for (lvl, msg) in pending {
            self.log(&lvl, msg);
        }
    }

    pub fn should_show_overlay(&self) -> bool {
        if let Some(forced) = self.overlay_manual_toggle {
            return forced;
        }
        match self.config.overlay.visibility {
            OverlayVisibility::Off => false,
            OverlayVisibility::AlwaysOn => true,
            OverlayVisibility::GamingOnly => {
                self.gaming_mode_active || self.last_snapshot.active_game.is_some()
            }
        }
    }

    pub fn should_show_crosshair(&self) -> bool {
        if let Some(forced) = self.crosshair_manual_toggle {
            return forced;
        }
        match self.config.crosshair.visibility {
            OverlayVisibility::Off => false,
            OverlayVisibility::AlwaysOn => true,
            OverlayVisibility::GamingOnly => {
                self.gaming_mode_active || self.last_snapshot.active_game.is_some()
            }
        }
    }

    pub fn needs_raw_input_sink(&self) -> bool {
        let want_inp = self.should_show_overlay()
            && self.config.overlay.metrics.input_latency
            && self.monitor.hw.is_elevated
            && self.last_snapshot.active_game.is_some();
        let want_ads = self.should_show_crosshair() && self.config.crosshair.hide_on_ads;
        want_inp || want_ads
    }

    pub fn toggle_overlay_manual(&mut self) -> bool {
        let next = !self.should_show_overlay();
        self.overlay_manual_toggle = Some(next);
        self.sync_overlay_collectors();
        self.log(
            "info",
            if next {
                "Performance Overlay enabled"
            } else {
                "Performance Overlay hidden"
            },
        );
        next
    }

    pub fn toggle_crosshair_manual(&mut self) -> bool {
        let next = !self.should_show_crosshair();
        self.crosshair_manual_toggle = Some(next);
        self.log(
            "info",
            if next {
                "Crosshair Overlay enabled"
            } else {
                "Crosshair Overlay hidden"
            },
        );
        next
    }

    /// Log ETW collector errors once per distinct failure streak (retries run every 5s
    /// and would otherwise flood activity.log with identical WARN lines).
    fn drain_fps_error(&mut self) {
        if self.fps_monitor.healthy() {
            self.etw_error_logged = None;
            return;
        }
        if let Some(err) = self.fps_monitor.take_error() {
            if self.etw_error_logged.as_deref() != Some(err.as_str()) {
                self.etw_error_logged = Some(err.clone());
                self.log("warn", format!("ETW FPS collector: {err}"));
            }
        }
    }

    pub fn sync_overlay_collectors(&mut self) {
        let ov_vis = self.should_show_overlay();
        let game_running = self.last_snapshot.active_game.is_some();
        let wants_frame_metrics = {
            let m = &self.config.overlay.metrics;
            ov_vis
                && (m.fps
                    || m.fps_1_low
                    || m.fps_0_1_low
                    || m.frametime
                    || m.frametime_graph
                    || m.present_mode
                    || m.render_latency
                    || m.input_latency)
        };
        let needs_etw = game_running || wants_frame_metrics;
        let want_ping = ov_vis && self.config.overlay.metrics.network_ping;
        if needs_etw && !self.monitor.hw.is_elevated && !self.etw_admin_warned {
            self.etw_admin_warned = true;
            self.log(
                "warn",
                "FPS/Frametime/Session ETW telemetry requires Administrator mode",
            );
        }
        let want_etw = needs_etw && self.monitor.hw.is_elevated;
        let game_pid = self.last_snapshot.active_game.as_ref().map(|g| g.pid);
        self.fps_monitor.set_enabled(want_etw, game_pid);
        self.drain_fps_error();

        self.ping_monitor.set_enabled(want_ping, &self.config.overlay.ping_host);
    }

    pub fn tick(&mut self) -> TickOutcome {
        self.drain_async_logs();

        let (plan_name, plan_cap) = self.power.active_plan_info();
        let (mut snap, matched_profile_id) = self.monitor.sample(&self.config, plan_name, plan_cap);

        let game_running = snap.active_game.is_some();
        let active_pid = snap.active_game.as_ref().map(|g| g.pid);
        let active_exe = snap.active_game.as_ref().map(|g| g.exe.clone());
        let active_name = snap.active_game.as_ref().map(|g| g.name.clone());

        let mut toast: Option<ToastPayload> = None;

        // 0. AC ↔ Battery Power Guard transition check
        if snap.on_ac_power != self.last_on_ac_power {
            if let Some(pt) = self.handle_power_source_change(snap.on_ac_power) {
                toast = Some(pt);
            }
        }

        // 1. Game launch / exit transitions
        if game_running {
            self.game_absent_since = None;
        }
        if game_running && !self.was_game_running {
            self.was_game_running = true;
            self.active_profile_id = matched_profile_id.clone();
            self.active_game_exe = active_exe.clone();
            self.last_bg_sweep = Instant::now();
            // Reset any prior desktop manual hide/show override so GamingOnly visibility works reliably
            if self.config.overlay.visibility == OverlayVisibility::GamingOnly {
                self.overlay_manual_toggle = None;
            }
            if self.config.crosshair.visibility == OverlayVisibility::GamingOnly {
                self.crosshair_manual_toggle = None;
            }
            let prof = matched_profile_id
                .as_deref()
                .and_then(|id| self.config.games.iter().find(|g| g.id == id));
            let target = self.effective_desired_cap(prof, snap.on_ac_power);
            self.current_effective_cap_mhz = target;
            self.cool_recovery_ticks = 0;

            let gname = active_name.as_deref().unwrap_or("Game");
            let gpid = active_pid.unwrap_or(0);
            let tag = if snap
                .active_game
                .as_ref()
                .map(|g| g.auto_discovered)
                .unwrap_or(false)
            {
                " [Auto-Detected]"
            } else {
                ""
            };
            self.log(
                "ok",
                format!(
                    "{gname}{tag} detected (PID {gpid}) — engaging Gaming Mode{}",
                    if !snap.on_ac_power {
                        format!(" [Battery Guard {target} MHz]")
                    } else {
                        String::new()
                    }
                ),
            );
            self.active_session = Some(ActiveSessionTracker::start(
                gname.to_string(),
                active_exe.clone().unwrap_or_default(),
                local_hm(),
                target,
            ));
            self.activate_gaming_mode(target, active_pid, active_exe.as_deref(), true);

            if self.config.show_optimization_toast {
                let mut actions: Vec<String> = Vec::with_capacity(5);
                actions.push(format!("Cap {}", format_mhz(target)));
                if self.config.auto_boost_game_priority {
                    actions.push("High Priority".into());
                }
                if self.config.auto_clean_temp {
                    actions.push("Temp Cleaned".into());
                }
                if self.config.auto_purge_standby_ram {
                    actions.push("RAM Purged".into());
                }
                if self.config.pcore_scheduling {
                    actions.push("Cores Unparked".into());
                }
                toast = Some(ToastPayload {
                    title: format!("Optimizing for {gname}"),
                    subtitle: actions.join(" · "),
                    accent_emerald: true,
                });
            }
        } else if !game_running && self.was_game_running {
            // Debounce brief absences: some launchers hand off stub -> real renderer
            // with a ~10s gap where no matching process exists yet (e.g. Apex).
            // Only finalize/deactivate once the game has stayed gone for 15s, so the
            // handoff takes the exe-changed path instead of a full close/reopen flap.
            let absent_for = self
                .game_absent_since
                .get_or_insert_with(Instant::now)
                .elapsed();
            if absent_for < std::time::Duration::from_secs(15) {
                // Still within grace window: keep session + gaming mode alive.
            } else {
            self.game_absent_since = None;
            self.was_game_running = false;
            self.active_profile_id = None;
            self.active_game_exe = None;
            if self.config.overlay.visibility == OverlayVisibility::GamingOnly {
                self.overlay_manual_toggle = None;
            }
            if self.config.crosshair.visibility == OverlayVisibility::GamingOnly {
                self.crosshair_manual_toggle = None;
            }
            self.finalize_active_session();
            self.log("info", "Game closed — restoring normal Windows state");
            if !self.manual_override {
                self.deactivate_gaming_mode();
            } else {
                self.booster.restore();
            }
            }
        } else if game_running && self.gaming_mode_active {
            // If the active executable switched (e.g., stub -> main game renderer), update profile & session cleanly
            let exe_changed = match (&self.active_game_exe, &active_exe) {
                (Some(prev), Some(cur)) => !prev.eq_ignore_ascii_case(cur),
                (None, Some(_)) => true,
                _ => false,
            };
            if exe_changed {
                self.finalize_active_session();
                self.active_profile_id = matched_profile_id.clone();
                self.active_game_exe = active_exe.clone();
                let gname = active_name.as_deref().unwrap_or("Game");
                let prof = self
                    .active_profile_id
                    .as_deref()
                    .and_then(|id| self.config.games.iter().find(|g| g.id == id));
                let target = self.effective_desired_cap(prof, snap.on_ac_power);
                if target != self.current_effective_cap_mhz {
                    self.current_effective_cap_mhz = target;
                    self.power.apply_live_cap(target);
                }
                self.active_session = Some(ActiveSessionTracker::start(
                    gname.to_string(),
                    active_exe.clone().unwrap_or_default(),
                    local_hm(),
                    target,
                ));
                self.log(
                    "ok",
                    format!("Active game switched → {gname} (PID {})", active_pid.unwrap_or(0)),
                );
            }

            // Continuously enforce HIGH priority & handle launcher->game PID transitions
            if let Some(pid) = active_pid {
                self.boost_active_game(pid, active_exe.as_deref());
            }

            // Throttle background process sweeps to once every 6s (cuts 200+ OpenProcess/sec by ~83% on 4-core CPUs)
            if self.last_bg_sweep.elapsed().as_secs() >= 6 {
                self.last_bg_sweep = Instant::now();
                if self.config.auto_tame_background {
                    let extra = self.tamer.tame_background_hogs(
                        &self.config.background_hogs,
                        active_pid,
                        active_exe.as_deref(),
                        self.config.eco_qos_background,
                    );
                    if extra > 0 {
                        self.log("info", format!("Tamed {extra} newly opened hog(s) + EcoQoS"));
                    }
                }
                if self.config.spike_guard_enabled {
                    let spikes = self.tamer.spike_guard_sweep(
                        active_pid,
                        active_exe.as_deref(),
                        self.config.spike_guard_cpu_threshold,
                        self.config.eco_qos_background,
                    );
                    if !spikes.is_empty() {
                        self.log(
                            "info",
                            format!("Spike Guard restrained CPU spike: {}", spikes.join(", ")),
                        );
                    }
                }
            }
        }

        // 2. Smart Auto-Cool Step-Down
        if self.gaming_mode_active && self.config.auto_cool_step_down {
            let prof = self
                .active_profile_id
                .as_deref()
                .and_then(|id| self.config.games.iter().find(|g| g.id == id));
            let desired_cap = self.effective_desired_cap(prof, snap.on_ac_power);
            let floor = self.config.step_down_floor_mhz;

            if snap.is_throttling {
                let can_step = self
                    .last_step_down
                    .map(|t| t.elapsed().as_secs() >= 45)
                    .unwrap_or(true);
                if can_step {
                    let base = if self.current_effective_cap_mhz == 0
                        || self.current_effective_cap_mhz >= 6500
                    {
                        self.cpu_scale().presets[3].0.max(3200)
                    } else {
                        self.current_effective_cap_mhz
                    };
                    let next = base.saturating_sub(200).max(floor);
                    if next < self.current_effective_cap_mhz
                        || self.current_effective_cap_mhz == 0
                        || self.current_effective_cap_mhz >= 6500
                    {
                        self.current_effective_cap_mhz = next;
                        self.last_step_down = Some(Instant::now());
                        self.cool_recovery_ticks = 0;
                        if let Some(ref mut sess) = self.active_session {
                            sess.note_step_down();
                        }
                        self.power.apply_live_cap(next);
                        self.log(
                            "warn",
                            format!(
                                "AUTO-COOL: {} → stepped CPU ceiling down to {next} MHz",
                                snap.throttle_reason
                            ),
                        );
                    }
                }
            } else if snap.on_ac_power
                && is_cap_stepped_down(self.current_effective_cap_mhz, desired_cap)
                && (!snap.gpu_temp_available || snap.gpu_temp_c <= 74)
            {
                self.cool_recovery_ticks += 1;
                if self.cool_recovery_ticks >= 30 {
                    self.cool_recovery_ticks = 0;
                    self.current_effective_cap_mhz = desired_cap;
                    self.power.apply_live_cap(desired_cap);
                    self.log(
                        "ok",
                        format!(
                            "Cooled down — restored CPU ceiling to {}",
                            format_mhz(desired_cap)
                        ),
                    );
                }
            }
        }

        // 3. ETW FPS / Latency & ICMP Ping collectors
        // Always keep kernel-PID-filtered ETW active while a game is running (when elevated)
        // so session records capture FPS / 1%L / 0.1%L / PresentMode even if the HUD overlay is hidden.
        let ov_vis = match self.overlay_manual_toggle {
            Some(v) => v,
            None => match self.config.overlay.visibility {
                OverlayVisibility::Off => false,
                OverlayVisibility::AlwaysOn => true,
                OverlayVisibility::GamingOnly => self.gaming_mode_active || game_running,
            },
        };
        let wants_frame_metrics = {
            let m = &self.config.overlay.metrics;
            ov_vis
                && (m.fps
                    || m.fps_1_low
                    || m.fps_0_1_low
                    || m.frametime
                    || m.frametime_graph
                    || m.present_mode
                    || m.render_latency
                    || m.input_latency)
        };
        let needs_etw = game_running || wants_frame_metrics;
        let want_ping = ov_vis && self.config.overlay.metrics.network_ping;
        if needs_etw && !self.monitor.hw.is_elevated && !self.etw_admin_warned {
            self.etw_admin_warned = true;
            self.log(
                "warn",
                "FPS/Frametime/Session ETW telemetry requires Administrator mode",
            );
        }
        let want_etw = needs_etw && self.monitor.hw.is_elevated;
        self.fps_monitor.set_enabled(want_etw, active_pid);
        self.drain_fps_error();
        let fm = self.fps_monitor.sample();
        snap.fps = fm.fps;
        snap.fps_1_low = fm.fps_1_low;
        snap.fps_0_1_low = fm.fps_0_1_low;
        snap.frametime_ms = fm.frametime_ms;
        snap.render_latency_ms = fm.render_latency_ms;
        snap.input_latency_ms = fm.input_latency_ms;
        snap.stutter_count = fm.stutter_count;
        snap.present_mode = fm.present_mode;
        snap.recent_frametimes_ms = fm.recent_frametimes_ms;
        snap.recent_ft_len = fm.recent_ft_len;

        self.ping_monitor.set_enabled(want_ping, &self.config.overlay.ping_host);
        snap.network_ping_ms = if want_ping { self.ping_monitor.current_ms() } else { None };

        // 4. Push sparkline history & record active gaming session telemetry
        if let Some(ref mut sess) = self.active_session {
            sess.record_tick(&snap, self.gaming_mode_active, self.current_effective_cap_mhz);
        }
        self.history.push_back(HistoryPoint {
            cpu_mhz: snap.effective_cpu_mhz,
            gpu_temp: if snap.gpu_temp_available { snap.gpu_temp_c } else { 0 },
        });
        while self.history.len() > 60 {
            self.history.pop_front();
        }

        // 5. Tray state & tooltip
        let gpu_tag = if snap.gpu_temp_available {
            format!(" | {}°C", snap.gpu_temp_c)
        } else if snap.gpu_available {
            format!(" | GPU {}%", snap.gpu_util_pct)
        } else {
            String::new()
        };
        let (visual, tooltip) = if snap.is_throttling {
            (
                TrayVisualState::ThermalGuard,
                format!("FrameGuardia — HOT ({} MHz{gpu_tag})", snap.effective_cpu_mhz),
            )
        } else if self.gaming_mode_active {
            let label = snap
                .active_game
                .as_ref()
                .map(|g| g.name.as_str())
                .unwrap_or("Gaming");
            (
                TrayVisualState::ActiveCool,
                format!("FrameGuardia — {label} ({} MHz{gpu_tag})", snap.effective_cpu_mhz),
            )
        } else {
            (
                TrayVisualState::Standby,
                format!("FrameGuardia — Standby ({} MHz{gpu_tag})", snap.effective_cpu_mhz),
            )
        };

        self.last_snapshot = snap;
        TickOutcome {
            visual,
            tooltip,
            toast,
        }
    }

    pub fn activate_gaming_mode(
        &mut self,
        target_mhz: u32,
        active_pid: Option<u32>,
        active_exe: Option<&str>,
        run_temp_clean: bool,
    ) {
        if self.gaming_mode_active {
            // Still boost game priority if a game just launched while manual mode was already on
            if let Some(pid) = active_pid {
                self.boost_active_game(pid, active_exe);
            }
            return;
        }
        self.gaming_mode_active = true;
        self.current_effective_cap_mhz = target_mhz;

        // 0. Commit Crash-Safe Write-Ahead Session Journal BEFORE altering power plans / caps
        let journal = SessionJournal::capture(
            &self.power,
            self.last_snapshot.active_game.as_ref().map(|g| g.name.clone()),
            self.config.timer_resolution_boost,
        );
        if let Err(err) = journal.commit() {
            self.log("warn", format!("Session journal commit warning: {err}"));
        }

        // 1. Power Plan, Core Unparking & Hybrid P-Core Scheduling
        if self.config.auto_switch_power_plan {
            if let Some(msg) = self
                .power
                .switch_to_gaming(target_mhz, self.config.pcore_scheduling)
            {
                self.log("ok", msg);
            }
        } else if self.config.pcore_scheduling {
            if let Some(cur) = self.power.get_active_scheme() {
                self.power.apply_core_unpark_and_pcore_scheduling(&cur);
                self.log("ok", "Core Engine: unparked cores & prioritized P-cores");
            }
        }

        // 2. Timer Resolution 0.5ms boost
        if self.config.timer_resolution_boost {
            if let Some(msg) = self.power.set_timer_resolution_boost(true) {
                self.log("ok", msg);
            }
        }

        // 3. Game High Priority + Hybrid P-Core Pinning
        if let Some(pid) = active_pid {
            self.boost_active_game(pid, active_exe);
        }

        // 4. Tame Background Hogs + Windows 11 EcoQoS E-Core Steering + Low I/O
        if self.config.auto_tame_background {
            let n = self.tamer.tame_background_hogs(
                &self.config.background_hogs,
                active_pid,
                active_exe,
                self.config.eco_qos_background,
            );
            if n > 0 {
                self.log(
                    "info",
                    format!(
                        "Tamed {n} hog(s) → BelowNormal + Low I/O{}",
                        if self.config.eco_qos_background { " + EcoQoS (E-Cores)" } else { "" }
                    ),
                );
            }
        }

        // 5. Standby RAM purge
        if self.config.auto_purge_standby_ram {
            let (_, msg) = purge_standby_memory(&self.config.background_hogs, active_pid);
            self.log("info", msg);
        }

        // 6. Async Temp & %TEMP% cleanup
        if run_temp_clean && self.config.auto_clean_temp {
            self.spawn_temp_clean_async();
        }
    }

    fn boost_active_game(&mut self, pid: u32, active_exe: Option<&str>) {
        let prof_core_mode = self
            .active_profile_id
            .as_deref()
            .and_then(|id| self.config.games.iter().find(|g| g.id == id))
            .map(|p| p.core_mode)
            .unwrap_or(CoreMode::Auto);
        let pin_preferred = match prof_core_mode {
            CoreMode::Auto => self.config.pcore_pin_game,
            CoreMode::PreferredCores => true,
            CoreMode::AllCores => false,
        };
        match self.booster.boost_game(
            pid,
            self.config.auto_boost_game_priority,
            pin_preferred,
        ) {
            BoostOutcome::Boosted {
                priority_high,
                pcore_pinned,
                used_cpu_sets,
            } => {
                let mut parts = Vec::new();
                if priority_high {
                    parts.push("HIGH Priority".to_string());
                }
                if pcore_pinned {
                    if used_cpu_sets {
                        parts.push(self.booster.steering_label().to_string());
                    } else {
                        parts.push("P-Core Affinity".to_string());
                    }
                }
                self.log("ok", format!("Game PID {pid} boosted → {}", parts.join(" + ")));
            }
            BoostOutcome::ReEnforced => {
                self.log("info", format!("Re-enforced HIGH Priority on game PID {pid}"));
            }
            BoostOutcome::AntiCheatProtected => {
                if self.config.ifeo_high_priority && self.monitor.hw.is_elevated {
                    if let Some(exe) = active_exe {
                        let (ok, _) = set_ifeo_high_priority_for_exes(&[exe.to_string()], true);
                        if ok > 0 {
                            self.log(
                                "ok",
                                format!(
                                    "Anti-cheat protected handle: auto-registered Windows IFEO High Priority for {exe} + engaged EcoQoS & Spike Guard"
                                ),
                            );
                            return;
                        }
                    }
                }
                self.log(
                    "info",
                    "Kernel anti-cheat protects game handle — using EcoQoS & Spike Guard",
                );
            }
            BoostOutcome::Skipped => {}
        }
    }

    pub fn spawn_temp_clean_async(&mut self) {
        let q = Arc::clone(&self.async_logs);
        let _ = std::thread::Builder::new()
            .name("fg-temp-clean".into())
            .spawn(move || {
                let report = clean_temp_directories();
                let summary = report.summary();
                if let Ok(mut guard) = q.lock() {
                    guard.push(("ok".into(), summary));
                }
            });
    }

    pub fn clean_temp_now(&mut self) {
        self.log("info", "Cleaning Windows Temp & %TEMP% folders...");
        self.spawn_temp_clean_async();
    }

    pub fn toggle_ifeo_high_priority(&mut self) {
        let next = !self.config.ifeo_high_priority;
        let all_exes: Vec<String> = self
            .config
            .games
            .iter()
            .filter(|g| g.enabled)
            .flat_map(|g| g.executables.iter().cloned())
            .collect();
        let (cnt, _) = set_ifeo_high_priority_for_exes(&all_exes, next);
        if cnt > 0 || !next {
            self.config.ifeo_high_priority = next;
            let _ = self.config.save();
            self.log(
                "ok",
                if next {
                    format!("IFEO High-Priority registered for {cnt} game executables (takes effect on next launch)")
                } else {
                    format!("IFEO High-Priority removed from {cnt} game executables")
                },
            );
        } else {
            self.log("warn", "Run FrameGuardia as Administrator to configure IFEO High-Priority");
        }
    }

    pub fn deactivate_gaming_mode(&mut self) {
        if !self.gaming_mode_active {
            return;
        }
        self.gaming_mode_active = false;
        self.booster.restore();
        if let Some(msg) = self.power.set_timer_resolution_boost(false) {
            self.log("info", msg);
        }
        if let Some(msg) = self.power.restore_previous() {
            self.log("info", msg);
        }
        SessionJournal::clear();
        let n = self.tamer.restore_all();
        if n > 0 {
            self.log("info", format!("Restored priority, I/O & EcoQoS of {n} background process(es)"));
        }
        if self.config.auto_purge_standby_ram {
            let (_, msg) = purge_standby_memory(&self.config.background_hogs, None);
            self.log("info", format!("Post-session cleanup: {msg}"));
        }
    }

    pub fn toggle_manual_gaming_mode(&mut self) -> Option<ToastPayload> {
        if self.gaming_mode_active {
            self.manual_override = false;
            self.log("info", "Gaming Mode manually disabled — optimizations off until next game launch (session recording continues)");
            self.deactivate_gaming_mode();
            None
        } else {
            self.manual_override = true;
            self.log("info", "Gaming Mode manually enabled");
            let target = self.effective_desired_cap(None, self.last_snapshot.on_ac_power);
            let pid = self.last_snapshot.active_game.as_ref().map(|g| g.pid);
            let exe = self.last_snapshot.active_game.as_ref().map(|g| g.exe.clone());
            self.activate_gaming_mode(target, pid, exe.as_deref(), true);
            if self.config.show_optimization_toast {
                Some(ToastPayload {
                    title: "Gaming Mode Activated".into(),
                    subtitle: format!(
                        "Cap {} · Cores Unparked · {} Hogs Tamed",
                        format_mhz(target),
                        self.tamer.tamed_count()
                    ),
                    accent_emerald: true,
                })
            } else {
                None
            }
        }
    }

    pub fn set_target_mhz(&mut self, mhz: u32) {
        self.config.target_cpu_mhz = mhz;
        self.current_effective_cap_mhz = mhz;
        let _ = self.config.save();
        if self.power.apply_live_cap(mhz) {
            self.log(
                "ok",
                format!("Global CPU thermal ceiling set → {}", format_mhz(mhz)),
            );
        }
    }

    pub fn purge_ram_now(&mut self) {
        let active_pid = self.last_snapshot.active_game.as_ref().map(|g| g.pid);
        let (_, msg) = purge_standby_memory(&self.config.background_hogs, active_pid);
        self.log("ok", msg);
    }

    pub fn set_autostart_enabled(&mut self, enabled: bool) {
        let (ok, msg) = set_autostart(enabled);
        if ok {
            self.autostart_enabled = enabled;
        }
        self.log(if ok { "ok" } else { "warn" }, msg);
    }

    pub fn list_running_processes(&self) -> Vec<RunningAppInfo> {
        list_pickable_processes()
    }

    pub fn add_game(&mut self, name: String, exe: String, target_cpu_mhz: Option<u32>) {
        let clean_exe = exe.trim().to_string();
        let clean_name = if name.trim().is_empty() {
            clean_exe.trim_end_matches(".exe").to_string()
        } else {
            name.trim().to_string()
        };
        if !clean_exe.is_empty() {
            let id = format!(
                "custom-{}",
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map(|d| d.as_millis())
                    .unwrap_or(0)
            );
            self.config.games.insert(
                0,
                GameProfile {
                    id,
                    name: clean_name.clone(),
                    executables: vec![clean_exe.clone()],
                    target_cpu_mhz,
                    gpu_hot_threshold_c: None,
                    core_mode: CoreMode::Auto,
                    archetype: GameArchetype::Auto,
                    enabled: true,
                    builtin: false,
                },
            );
            let _ = self.config.save();
            if self.config.ifeo_high_priority {
                let _ = set_ifeo_high_priority_for_exes(&[clean_exe.clone()], true);
            }
            self.log("ok", format!("Added game profile: {clean_name} ({clean_exe})"));
        }
    }

    pub fn toggle_game_enabled(&mut self, id: &str) {
        if let Some(g) = self.config.games.iter_mut().find(|g| g.id == id) {
            g.enabled = !g.enabled;
            let msg = format!(
                "{}: {}",
                g.name,
                if g.enabled { "enabled" } else { "disabled" }
            );
            let _ = self.config.save();
            self.log("info", msg);
        }
    }

    pub fn cycle_game_cap(&mut self, id: &str) {
        let scale = self.cpu_scale();
        let caps: [Option<u32>; 6] = [
            None,
            Some(scale.presets[0].0),
            Some(scale.presets[1].0),
            Some(scale.presets[2].0),
            Some(scale.presets[3].0),
            Some(0),
        ];
        if let Some(g) = self.config.games.iter_mut().find(|g| g.id == id) {
            let idx = caps.iter().position(|&c| c == g.target_cpu_mhz).unwrap_or(0);
            g.target_cpu_mhz = caps[(idx + 1) % caps.len()];
            let cap_str = g
                .target_cpu_mhz
                .map(format_mhz)
                .unwrap_or_else(|| "Global".into());
            let msg = format!("{} CPU cap → {cap_str}", g.name);
            let _ = self.config.save();
            self.log("info", msg);
        }
    }

    pub fn delete_game(&mut self, id: &str) {
        if let Some(pos) = self.config.games.iter().position(|g| g.id == id) {
            let removed = self.config.games.remove(pos);
            let _ = self.config.save();
            self.log("info", format!("Removed profile: {}", removed.name));
        }
    }

    pub fn add_background_hog(&mut self, exe: String) {
        let clean = exe.trim().to_string();
        if !clean.is_empty()
            && !self
                .config
                .background_hogs
                .iter()
                .any(|h| h.eq_ignore_ascii_case(&clean))
        {
            self.config.background_hogs.push(clean.clone());
            let _ = self.config.save();
            self.log("info", format!("Added background hog: {clean}"));
        }
    }

    pub fn remove_background_hog(&mut self, exe: &str) {
        self.config
            .background_hogs
            .retain(|h| !h.eq_ignore_ascii_case(exe));
        let _ = self.config.save();
        self.log("info", format!("Removed background hog: {exe}"));
    }

    pub fn save_config(&mut self) {
        let _ = self.config.save();
    }

    pub fn update_overlay<F: FnOnce(&mut OverlayConfig)>(&mut self, f: F) {
        f(&mut self.config.overlay);
        self.overlay_manual_toggle = None;
        let _ = self.config.save();
        self.sync_overlay_collectors();
    }

    pub fn update_crosshair<F: FnOnce(&mut CrosshairConfig)>(&mut self, f: F) {
        f(&mut self.config.crosshair);
        self.crosshair_manual_toggle = None;
        let _ = self.config.save();
    }

    pub fn cycle_game_core_mode(&mut self, id: &str) {
        if let Some(g) = self.config.games.iter_mut().find(|g| g.id == id) {
            g.core_mode = g.core_mode.next();
            let msg = format!("{} CPU Core Mode → {}", g.name, g.core_mode.label());
            let _ = self.config.save();
            self.log("info", msg);
        }
    }

    pub fn cycle_game_archetype(&mut self, id: &str) {
        if let Some(g) = self.config.games.iter_mut().find(|g| g.id == id) {
            g.archetype = g.archetype.next();
            let hint = match g.archetype {
                GameArchetype::CpuBound => "CPU-Bound (Uncapped turbo)",
                GameArchetype::GpuBound => "GPU-Bound (Global thermal cap)",
                GameArchetype::Auto => "Auto",
            };
            let msg = format!("{} Archetype → {hint}", g.name);
            let _ = self.config.save();
            self.log("info", msg);
        }
    }

    pub fn shutdown_cleanly(&mut self) {
        self.finalize_active_session();
        self.fps_monitor.stop();
        self.ping_monitor.stop();
        self.booster.restore();
        if self.gaming_mode_active {
            self.deactivate_gaming_mode();
        } else {
            let _ = self.power.set_timer_resolution_boost(false);
            SessionJournal::clear();
        }
        self.log("info", "FrameGuardia shut down cleanly");
    }
}

/// Returns `true` when `current` is stricter (lower MHz) than `desired`,
/// properly treating `0` and `>= 6500` as Uncapped (infinite ceiling).
pub fn is_cap_stepped_down(current: u32, desired: u32) -> bool {
    let cur_uncapped = current == 0 || current >= 6500;
    let des_uncapped = desired == 0 || desired >= 6500;
    if cur_uncapped {
        return false;
    }
    if des_uncapped {
        return true;
    }
    current < desired
}

pub fn format_mhz(mhz: u32) -> String {
    if mhz == 0 || mhz >= 6500 {
        "Uncapped".to_string()
    } else {
        format!("{mhz} MHz")
    }
}

pub fn local_hms() -> String {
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
        year: 0, month: 0, dow: 0, day: 0, hour: 0, minute: 0, second: 0, ms: 0,
    };
    unsafe {
        GetLocalTime(&mut st);
    }
    format!("{:02}:{:02}:{:02}", st.hour, st.minute, st.second)
}

pub fn local_hm() -> String {
    let hms = local_hms();
    hms[..5].to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cap_stepped_down_handles_uncapped_desired() {
        // Uncapped desired (0): any numeric cap was stepped down and must recover
        assert!(is_cap_stepped_down(3000, 0));
        assert!(is_cap_stepped_down(2600, 0));
        assert!(!is_cap_stepped_down(0, 0));
        assert!(!is_cap_stepped_down(6500, 0));

        // Numeric desired (3400): only lower numeric caps are stepped down
        assert!(is_cap_stepped_down(3200, 3400));
        assert!(!is_cap_stepped_down(3400, 3400));
        assert!(!is_cap_stepped_down(3600, 3400));
        assert!(!is_cap_stepped_down(0, 3400));
    }
}
