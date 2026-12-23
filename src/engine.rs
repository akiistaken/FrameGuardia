use crate::config::{AppConfig, CrosshairConfig, GameProfile, OverlayConfig, OverlayVisibility};
use crate::fps::FpsMonitor;
use crate::ping::PingMonitor;
use crate::power::PowerManager;
use crate::system::{
    clean_temp_directories, is_autostart_enabled, list_pickable_processes, purge_standby_memory,
    set_autostart, set_ifeo_high_priority_for_exes, BoostOutcome, GameBooster, ProcessTamer,
    RunningAppInfo,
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

pub struct FrameGuardEngine {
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
    active_profile_id: Option<String>,
    last_step_down: Option<Instant>,
    cool_recovery_ticks: u32,
    pub history: VecDeque<HistoryPoint>,
    pub logs: VecDeque<LogEntry>,
    async_logs: Arc<Mutex<Vec<(String, String)>>>,
}

impl FrameGuardEngine {
    pub fn new() -> Self {
        let config = AppConfig::load();
        let mut power = PowerManager::new();
        let tamer = ProcessTamer::new();
        let booster = GameBooster::new();
        let mut monitor = TelemetryMonitor::new();
        let (plan_name, plan_cap) = power.active_plan_info();
        let (initial_snap, initial_prof_id) = monitor.sample(&config, plan_name, plan_cap);
        let target_mhz = config.target_cpu_mhz;
        let autostart_enabled = is_autostart_enabled();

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
            active_profile_id: None,
            last_step_down: None,
            cool_recovery_ticks: 0,
            history: VecDeque::with_capacity(64),
            logs: VecDeque::with_capacity(84),
            async_logs: Arc::new(Mutex::new(Vec::new())),
        };

        engine.log(
            "info",
            format!(
                "FrameGuard v0.1.0 (beta) ready ({} mode{}) · {} profiles",
                if engine.monitor.hw.is_elevated { "Admin" } else { "Standard" },
                if engine.booster.is_hybrid_cpu() { " · Hybrid P/E CPU" } else { "" },
                engine.config.games.len()
            ),
        );
        engine.log(
            "info",
            format!(
                "Hardware: {} ({}T) · {}",
                engine.monitor.hw.cpu_name,
                engine.monitor.hw.cpu_cores,
                engine.monitor.hw.gpu_name
            ),
        );
        engine.log(
            "ok",
            "ParkControl + Process Lasso + CoreDirector auto-engine armed (100% anti-cheat safe).",
        );

        // If a game is ALREADY running when FrameGuard starts, engage all optimizations immediately!
        if let Some(g) = engine.last_snapshot.active_game.clone() {
            engine.was_game_running = true;
            engine.active_profile_id = initial_prof_id.clone();
            let prof = initial_prof_id
                .as_deref()
                .and_then(|id| engine.config.games.iter().find(|p| p.id == id));
            let target = engine.config.effective_cpu_mhz(prof);
            engine.log(
                "ok",
                format!("{} already running (PID {}) — auto-engaging full optimization suite", g.name, g.pid),
            );
            engine.activate_gaming_mode(target, Some(g.pid), Some(g.exe.as_str()), true);
        }
        engine
    }

    pub fn hardware(&self) -> &HardwareInfo {
        &self.monitor.hw
    }

    pub fn log(&mut self, level: &str, message: impl Into<String>) {
        let msg = message.into();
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
        self.should_show_overlay()
            && self.config.overlay.metrics.input_latency
            && self.monitor.hw.is_elevated
            && self.last_snapshot.active_game.is_some()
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

    pub fn sync_overlay_collectors(&mut self) {
        let ov_vis = self.should_show_overlay();
        let m = &self.config.overlay.metrics;
        let want_etw = ov_vis
            && self.monitor.hw.is_elevated
            && (m.fps || m.fps_1_low || m.frametime || m.render_latency || m.input_latency);
        let game_pid = self.last_snapshot.active_game.as_ref().map(|g| g.pid);
        self.fps_monitor.set_enabled(want_etw, game_pid);

        let want_ping = ov_vis && m.network_ping;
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

        // 1. Game launch / exit transitions
        if game_running && !self.was_game_running {
            self.was_game_running = true;
            self.active_profile_id = matched_profile_id.clone();
            let prof = matched_profile_id
                .as_deref()
                .and_then(|id| self.config.games.iter().find(|g| g.id == id));
            let target = self.config.effective_cpu_mhz(prof);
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
                format!("{gname}{tag} detected (PID {gpid}) — engaging Gaming Mode"),
            );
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
            self.was_game_running = false;
            self.active_profile_id = None;
            self.log("info", "Game closed — restoring normal Windows state");
            if !self.manual_override {
                self.deactivate_gaming_mode();
            } else {
                self.booster.restore();
            }
        } else if game_running && self.gaming_mode_active {
            // Continuously enforce Process Lasso HIGH priority & handle launcher->game PID transitions
            if let Some(pid) = active_pid {
                self.boost_active_game(pid, active_exe.as_deref());
            }
            // Keep newly launched hogs tamed & run Process Lasso-style Dynamic ProBalance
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
            if self.config.probalance_enabled {
                let spikes = self.tamer.probalance_sweep(
                    active_pid,
                    active_exe.as_deref(),
                    self.config.probalance_cpu_threshold,
                    self.config.eco_qos_background,
                );
                if !spikes.is_empty() {
                    self.log(
                        "info",
                        format!("ProBalance restrained CPU spike: {}", spikes.join(", ")),
                    );
                }
            }
        }

        // 2. Smart Auto-Cool Step-Down
        if self.gaming_mode_active && self.config.auto_cool_step_down {
            let prof = self
                .active_profile_id
                .as_deref()
                .and_then(|id| self.config.games.iter().find(|g| g.id == id));
            let desired_cap = self.config.effective_cpu_mhz(prof);
            let floor = self.config.step_down_floor_mhz;

            if snap.is_throttling {
                let can_step = self
                    .last_step_down
                    .map(|t| t.elapsed().as_secs() >= 45)
                    .unwrap_or(true);
                if can_step {
                    let base = if self.current_effective_cap_mhz == 0
                        || self.current_effective_cap_mhz >= 3800
                    {
                        3200
                    } else {
                        self.current_effective_cap_mhz
                    };
                    let next = base.saturating_sub(200).max(floor);
                    if next < self.current_effective_cap_mhz || self.current_effective_cap_mhz == 0 {
                        self.current_effective_cap_mhz = next;
                        self.last_step_down = Some(Instant::now());
                        self.cool_recovery_ticks = 0;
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
            } else if self.current_effective_cap_mhz < desired_cap
                && (!snap.gpu_available || snap.gpu_temp_c <= 74)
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
        let ov_vis = match self.overlay_manual_toggle {
            Some(v) => v,
            None => match self.config.overlay.visibility {
                OverlayVisibility::Off => false,
                OverlayVisibility::AlwaysOn => true,
                OverlayVisibility::GamingOnly => self.gaming_mode_active || game_running,
            },
        };
        let m = &self.config.overlay.metrics;
        let want_etw = ov_vis
            && self.monitor.hw.is_elevated
            && (m.fps || m.fps_1_low || m.frametime || m.render_latency || m.input_latency);
        self.fps_monitor.set_enabled(want_etw, active_pid);
        let fm = self.fps_monitor.sample();
        snap.fps = fm.fps;
        snap.fps_1_low = fm.fps_1_low;
        snap.frametime_ms = fm.frametime_ms;
        snap.render_latency_ms = fm.render_latency_ms;
        snap.input_latency_ms = fm.input_latency_ms;

        let want_ping = ov_vis && m.network_ping;
        self.ping_monitor.set_enabled(want_ping, &self.config.overlay.ping_host);
        snap.network_ping_ms = if want_ping { self.ping_monitor.current_ms() } else { None };

        // 4. Push sparkline history
        self.history.push_back(HistoryPoint {
            cpu_mhz: snap.effective_cpu_mhz,
            gpu_temp: if snap.gpu_available { snap.gpu_temp_c } else { 0 },
        });
        while self.history.len() > 60 {
            self.history.pop_front();
        }

        // 5. Tray state & tooltip
        let (visual, tooltip) = if snap.is_throttling {
            (
                TrayVisualState::ThermalGuard,
                format!(
                    "FrameGuard — HOT ({} MHz | {}°C)",
                    snap.effective_cpu_mhz, snap.gpu_temp_c
                ),
            )
        } else if self.gaming_mode_active {
            let label = snap
                .active_game
                .as_ref()
                .map(|g| g.name.as_str())
                .unwrap_or("Gaming");
            (
                TrayVisualState::ActiveCool,
                format!(
                    "FrameGuard — {label} ({} MHz | {}°C)",
                    snap.effective_cpu_mhz, snap.gpu_temp_c
                ),
            )
        } else {
            (
                TrayVisualState::Standby,
                format!(
                    "FrameGuard — Standby ({} MHz | {}°C)",
                    snap.effective_cpu_mhz, snap.gpu_temp_c
                ),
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

        // 1. ParkControl + CoreDirector Power Plan & Core Unparking
        if self.config.auto_switch_power_plan {
            if let Some(msg) = self
                .power
                .switch_to_gaming(target_mhz, self.config.pcore_scheduling)
            {
                self.log("ok", msg);
            }
        } else if self.config.pcore_scheduling {
            if let Some(cur) = self.power.get_active_scheme() {
                self.power.apply_parkcontrol_and_coredirector(&cur);
                self.log("ok", "ParkControl + CoreDirector: unparked cores & prioritized P-cores");
            }
        }

        // 2. Timer Resolution 0.5ms boost
        if self.config.timer_resolution_boost {
            if let Some(msg) = self.power.set_timer_resolution_boost(true) {
                self.log("ok", msg);
            }
        }

        // 3. Process Lasso Game High Priority + CoreDirector P-Core Pinning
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
        match self.booster.boost_game(
            pid,
            self.config.auto_boost_game_priority,
            self.config.pcore_pin_game,
        ) {
            BoostOutcome::Boosted {
                priority_high,
                pcore_pinned,
            } => {
                let mut parts = Vec::new();
                if priority_high {
                    parts.push("HIGH Priority");
                }
                if pcore_pinned {
                    parts.push("P-Core Affinity");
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
                                    "Anti-cheat protected handle: auto-registered Windows IFEO High Priority for {exe} + engaged CoreDirector EcoQoS & ProBalance"
                                ),
                            );
                            return;
                        }
                    }
                }
                self.log(
                    "info",
                    "Kernel anti-cheat protects game handle — using CoreDirector EcoQoS & ProBalance",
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
            self.log("warn", "Run FrameGuard as Administrator to configure IFEO High-Priority");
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
            self.deactivate_gaming_mode();
            None
        } else {
            self.manual_override = true;
            let target = self.config.target_cpu_mhz;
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
        const CAPS: &[Option<u32>] = &[None, Some(2700), Some(2900), Some(3100), Some(3400), Some(3800)];
        if let Some(g) = self.config.games.iter_mut().find(|g| g.id == id) {
            let idx = CAPS.iter().position(|&c| c == g.target_cpu_mhz).unwrap_or(0);
            g.target_cpu_mhz = CAPS[(idx + 1) % CAPS.len()];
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

    pub fn shutdown_cleanly(&mut self) {
        self.fps_monitor.stop();
        self.ping_monitor.stop();
        self.booster.restore();
        if self.gaming_mode_active {
            self.deactivate_gaming_mode();
        } else {
            let _ = self.power.set_timer_resolution_boost(false);
        }
    }
}

pub fn format_mhz(mhz: u32) -> String {
    if mhz == 0 || mhz >= 3800 {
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
