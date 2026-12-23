use crate::config::AppConfig;
use crate::fps::{PresentMode, SPARKLINE_LEN};
use crate::system::{
    enumerate_processes, get_ac_battery_status, get_process_path, get_process_ram_mb, get_ram_gb,
    is_library_game_path,
};
use libloading::{Library, Symbol};
use serde::Serialize;
use std::collections::HashMap;
use std::ffi::{c_char, c_void, CStr};
use std::sync::OnceLock;
use std::time::Instant;
use windows_sys::Win32::Foundation::{CloseHandle, FILETIME};
use windows_sys::Win32::System::Registry::{
    RegCloseKey, RegOpenKeyExW, RegQueryValueExW, HKEY, HKEY_LOCAL_MACHINE, KEY_READ,
};
use windows_sys::Win32::System::Threading::{
    GetProcessTimes, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{GetForegroundWindow, GetWindowThreadProcessId};

#[derive(Debug, Clone, Serialize)]
pub struct HardwareInfo {
    pub cpu_name: String,
    pub cpu_cores: usize,
    pub cpu_base_mhz: u32,
    pub gpu_name: String,
    pub gpu_backend: String,
    pub gpu_vram_mb: u32,
    pub total_ram_gb: f64,
    pub is_elevated: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct ActiveGameInfo {
    pub id: String,
    pub name: String,
    pub exe: String,
    pub pid: u32,
    pub cpu_pct: f64,
    pub ram_mb: f64,
    pub session_secs: u64,
    pub auto_discovered: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum BottleneckState {
    #[default]
    Unknown,
    Balanced,
    CpuBound,
    GpuBound,
    ThermalBound,
}

impl BottleneckState {
    pub fn short_label(self) -> &'static str {
        match self {
            Self::CpuBound => "CPU-BND",
            Self::GpuBound => "GPU-BND",
            Self::ThermalBound => "THERM",
            Self::Balanced => "BAL",
            Self::Unknown => "--",
        }
    }

    pub fn badge_label(self) -> &'static str {
        match self {
            Self::CpuBound => "CPU-BOUND",
            Self::GpuBound => "GPU-BOUND",
            Self::ThermalBound => "THERMAL-BOUND",
            Self::Balanced => "BALANCED",
            Self::Unknown => "STANDBY",
        }
    }

    pub fn coach_hint(self, pm: PresentMode) -> &'static str {
        if pm == PresentMode::Copy {
            return "PresentMode=COPY — switch to Borderless/Fullscreen Flip for lower latency";
        }
        match self {
            Self::ThermalBound => "Thermal limit — lower CPU ceiling or cap in-game FPS to cool chassis",
            Self::GpuBound => "GPU maxed — lower graphics or tighten CPU ceiling for cooler temps",
            Self::CpuBound => "CPU-limited — set game to Uncapped (CPU-Bound) & close background hogs",
            Self::Balanced => "Balanced frame pacing — CPU & GPU headroom look healthy",
            Self::Unknown => "Launch any game for live CPU / GPU / Thermal bottleneck coaching",
        }
    }
}

pub fn classify_bottleneck(
    game_active: bool,
    is_throttling: bool,
    gpu_available: bool,
    gpu_temp_available: bool,
    gpu_temp_c: u32,
    gpu_hot_limit: u32,
    gpu_util_pct: u32,
    total_cpu_pct: f64,
    game_cpu_pct: f64,
) -> BottleneckState {
    if !game_active {
        return BottleneckState::Unknown;
    }
    if is_throttling || (gpu_temp_available && gpu_temp_c >= gpu_hot_limit) {
        return BottleneckState::ThermalBound;
    }
    if gpu_available && gpu_util_pct >= 94 {
        return BottleneckState::GpuBound;
    }
    if gpu_available
        && (5..=82).contains(&gpu_util_pct)
        && (total_cpu_pct >= 55.0 || game_cpu_pct >= 25.0)
    {
        return BottleneckState::CpuBound;
    }
    BottleneckState::Balanced
}

#[derive(Debug, Clone, Serialize)]
pub struct TelemetrySnapshot {
    pub timestamp_ms: u64,
    pub total_cpu_pct: f64,
    pub effective_cpu_mhz: u32,
    pub active_power_plan: String,
    pub active_cap_mhz: u32,
    pub gpu_available: bool,
    pub gpu_temp_available: bool,
    pub gpu_temp_c: u32,
    pub gpu_util_pct: u32,
    pub gpu_clock_mhz: u32,
    pub gpu_power_w: f64,
    pub gpu_vram_used_mb: u32,
    pub free_ram_gb: f64,
    pub total_ram_gb: f64,
    pub active_game: Option<ActiveGameInfo>,
    pub is_throttling: bool,
    pub throttle_reason: String,
    pub bottleneck: BottleneckState,
    pub on_ac_power: bool,
    pub battery_pct: Option<u8>,
    pub fps: Option<f32>,
    pub fps_1_low: Option<f32>,
    pub fps_0_1_low: Option<f32>,
    pub frametime_ms: Option<f32>,
    pub render_latency_ms: Option<f32>,
    pub input_latency_ms: Option<f32>,
    pub stutter_count: u32,
    pub present_mode: PresentMode,
    #[serde(skip)]
    pub recent_frametimes_ms: [f32; SPARKLINE_LEN],
    #[serde(skip)]
    pub recent_ft_len: u8,
    pub network_ping_ms: Option<u32>,
}

// --- PDH Dynamic Bindings ---
type PdhHandle = *mut c_void;
const PDH_FMT_DOUBLE: u32 = 0x00000200;

#[repr(C)]
union PdhCounterValueUnion {
    long_val: i32,
    double_val: f64,
    large_val: i64,
}

#[repr(C)]
struct PdhFmtCounterValue {
    c_status: u32,
    value: PdhCounterValueUnion,
}

type FnPdhOpenQueryW = unsafe extern "system" fn(*const u16, usize, *mut PdhHandle) -> i32;
type FnPdhAddEnglishCounterW =
    unsafe extern "system" fn(PdhHandle, *const u16, usize, *mut PdhHandle) -> i32;
type FnPdhCollectQueryData = unsafe extern "system" fn(PdhHandle) -> i32;
type FnPdhGetFormattedCounterValue =
    unsafe extern "system" fn(PdhHandle, u32, *mut u32, *mut PdhFmtCounterValue) -> i32;
type FnPdhCloseQuery = unsafe extern "system" fn(PdhHandle) -> i32;

// --- NVML Dynamic Bindings ---
#[repr(C)]
struct NvmlUtilization {
    gpu: u32,
    memory: u32,
}

#[repr(C)]
struct NvmlMemory {
    total: u64,
    free: u64,
    used: u64,
}

type FnNvmlInit = unsafe extern "C" fn() -> i32;
type FnNvmlShutdown = unsafe extern "C" fn() -> i32;
type FnNvmlGetHandle = unsafe extern "C" fn(u32, *mut *mut c_void) -> i32;
type FnNvmlGetName = unsafe extern "C" fn(*mut c_void, *mut c_char, u32) -> i32;
type FnNvmlGetTemp = unsafe extern "C" fn(*mut c_void, u32, *mut u32) -> i32;
type FnNvmlGetUtil = unsafe extern "C" fn(*mut c_void, *mut NvmlUtilization) -> i32;
type FnNvmlGetClock = unsafe extern "C" fn(*mut c_void, u32, *mut u32) -> i32;
type FnNvmlGetPower = unsafe extern "C" fn(*mut c_void, *mut u32) -> i32;
type FnNvmlGetMem = unsafe extern "C" fn(*mut c_void, *mut NvmlMemory) -> i32;

struct NvmlState {
    _lib: Library,
    device: *mut c_void,
    shutdown: FnNvmlShutdown,
    get_temp: Option<FnNvmlGetTemp>,
    get_util: Option<FnNvmlGetUtil>,
    get_clock: Option<FnNvmlGetClock>,
    get_power: Option<FnNvmlGetPower>,
    get_mem: Option<FnNvmlGetMem>,
    gpu_name: String,
    vram_total_mb: u32,
}

// --- AMD ADL2 User-Mode Dynamic Bindings (Zero Kernel Drivers) ---
const ADL_MAX_PATH: usize = 256;
const ADL_PMLOG_MAX_SENSORS: usize = 256;
const ADL_PMLOG_CLK_GFXCLK: usize = 1;
const ADL_PMLOG_TEMPERATURE_EDGE: usize = 8;
const ADL_PMLOG_INFO_ACTIVITY_GFX: usize = 19;
const ADL_PMLOG_ASIC_POWER: usize = 25;
const ADL_PMLOG_BOARD_POWER: usize = 35;

#[repr(C)]
struct AdlAdapterInfo {
    i_size: i32,
    i_adapter_index: i32,
    str_udid: [u8; ADL_MAX_PATH],
    i_bus_number: i32,
    i_device_number: i32,
    i_function_number: i32,
    i_vendor_id: i32,
    str_adapter_name: [u8; ADL_MAX_PATH],
    str_display_name: [u8; ADL_MAX_PATH],
    i_present: i32,
    i_exist: i32,
    str_driver_path: [u8; ADL_MAX_PATH],
    str_driver_path_ext: [u8; ADL_MAX_PATH],
    str_pnp_string: [u8; ADL_MAX_PATH],
    i_os_display_index: i32,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct AdlSingleSensorData {
    supported: i32,
    value: i32,
}

#[repr(C)]
struct AdlPmLogDataOutput {
    size: i32,
    sensors: [AdlSingleSensorData; ADL_PMLOG_MAX_SENSORS],
}

#[repr(C)]
struct AdlOdnPerformanceStatus {
    i_core_clock: i32,
    i_memory_clock: i32,
    i_dcef_clock: i32,
    i_gfx_clock: i32,
    i_uvd_clock: i32,
    i_vce_clock: i32,
    i_gpu_activity_percent: i32,
    i_current_core_perf_level: i32,
    i_current_mem_perf_level: i32,
    i_current_dcef_perf_level: i32,
    i_current_gfx_perf_level: i32,
    i_uvd_perf_level: i32,
    i_vce_perf_level: i32,
    i_current_bus_speed: i32,
    i_current_bus_lanes: i32,
    i_max_bus_lanes: i32,
    i_vddc: i32,
    i_vddci: i32,
}

type AdlMainMallocCallback = unsafe extern "C" fn(i32) -> *mut c_void;
type FnAdl2MainCreate =
    unsafe extern "C" fn(AdlMainMallocCallback, i32, *mut *mut c_void) -> i32;
type FnAdl2MainDestroy = unsafe extern "C" fn(*mut c_void) -> i32;
type FnAdl2AdapterCount = unsafe extern "C" fn(*mut c_void, *mut i32) -> i32;
type FnAdl2AdapterInfoGet = unsafe extern "C" fn(*mut c_void, *mut AdlAdapterInfo, i32) -> i32;
type FnAdl2PmLogGet = unsafe extern "C" fn(*mut c_void, i32, *mut AdlPmLogDataOutput) -> i32;
type FnAdl2OdnTempGet = unsafe extern "C" fn(*mut c_void, i32, i32, *mut i32) -> i32;
type FnAdl2OdnPerfGet = unsafe extern "C" fn(*mut c_void, i32, *mut AdlOdnPerformanceStatus) -> i32;

struct AmdAdlState {
    _lib: Library,
    ctx: *mut c_void,
    adapter_index: i32,
    destroy: FnAdl2MainDestroy,
    pmlog_get: Option<FnAdl2PmLogGet>,
    odn_temp_get: Option<FnAdl2OdnTempGet>,
    odn_perf_get: Option<FnAdl2OdnPerfGet>,
    gpu_name: String,
    vram_total_mb: u32,
    wddm_aux: Option<WddmGpuState>,
}

// --- Official Windows WDDM D3DKMT + DXGI + PDH Universal GPU Backend ---
// Works on Intel Arc / Iris Xe / Core Ultra, AMD Radeon, NVIDIA, and handheld APUs with zero drivers.
const KMTQAITYPE_ADAPTERPERFDATA: u32 = 62;
const DXGI_ADAPTER_FLAG_SOFTWARE: u32 = 2;

#[repr(C)]
struct DxgiAdapterDesc1 {
    description: [u16; 128],
    vendor_id: u32,
    device_id: u32,
    sub_sys_id: u32,
    revision: u32,
    dedicated_video_memory: usize,
    dedicated_system_memory: usize,
    shared_system_memory: usize,
    adapter_luid_low: u32,
    adapter_luid_high: i32,
    flags: u32,
}

#[repr(C)]
struct D3dkmtOpenAdapterFromLuid {
    adapter_luid_low: u32,
    adapter_luid_high: i32,
    h_adapter: u32,
}

#[repr(C)]
struct D3dkmtCloseAdapter {
    h_adapter: u32,
}

#[repr(C)]
struct D3dkmtQueryAdapterInfo {
    h_adapter: u32,
    query_type: u32,
    private_driver_data: *mut c_void,
    private_driver_data_size: u32,
}

#[repr(C)]
struct D3dkmtAdapterPerfData {
    physical_adapter_index: u32,
    memory_frequency: u64,
    max_memory_frequency: u64,
    max_memory_frequency_oc: u64,
    memory_bandwidth: u64,
    pcie_bandwidth: u64,
    fan_rpm: u32,
    power: u32,
    temperature: u32, // deci-Celsius (e.g. 645 = 64.5°C)
    power_state_override: u8,
}

type FnD3dkmtOpenAdapterFromLuid =
    unsafe extern "system" fn(*mut D3dkmtOpenAdapterFromLuid) -> i32;
type FnD3dkmtQueryAdapterInfo = unsafe extern "system" fn(*const D3dkmtQueryAdapterInfo) -> i32;
type FnD3dkmtCloseAdapter = unsafe extern "system" fn(*const D3dkmtCloseAdapter) -> i32;
type FnPdhGetFormattedCounterArrayW =
    unsafe extern "system" fn(PdhHandle, u32, *mut u32, *mut u32, *mut c_void) -> i32;

#[repr(C)]
struct PdhFmtCounterValueItemW {
    sz_name: *mut u16,
    fmt_value: PdhFmtCounterValue,
}

struct WddmGpuState {
    _gdi32: Option<Library>,
    h_adapter: u32,
    query_adapter_info: Option<FnD3dkmtQueryAdapterInfo>,
    close_adapter: Option<FnD3dkmtCloseAdapter>,
    _pdh_lib: Option<Library>,
    pdh_query: PdhHandle,
    pdh_gpu_util: PdhHandle,
    pdh_gpu_vram: PdhHandle,
    pdh_collect: Option<FnPdhCollectQueryData>,
    pdh_get_array: Option<FnPdhGetFormattedCounterArrayW>,
    pdh_close: Option<FnPdhCloseQuery>,
    luid_token: String,
    gpu_name: String,
    vendor_id: u32,
    vram_total_mb: u32,
}

#[derive(Default, Clone, Copy)]
struct GpuSample {
    available: bool,
    temp_available: bool,
    temp_c: u32,
    util_pct: u32,
    clock_mhz: u32,
    power_w: f64,
    vram_used_mb: u32,
}

enum GpuBackend {
    Nvml(NvmlState),
    AmdAdl(AmdAdlState),
    Wddm(WddmGpuState),
    None,
}

struct PdhState {
    _lib: Library,
    query: PdhHandle,
    cpu_util: PdhHandle,
    cpu_perf: PdhHandle,
    collect: FnPdhCollectQueryData,
    get_val: FnPdhGetFormattedCounterValue,
    close: FnPdhCloseQuery,
}

// Opaque Win32 PDH, NVML, ADL2 & D3DKMT handles are only ever accessed under Mutex serialization.
unsafe impl Send for PdhState {}
unsafe impl Send for NvmlState {}
unsafe impl Send for AmdAdlState {}
unsafe impl Send for WddmGpuState {}
unsafe impl Send for GpuBackend {}

struct CachedPid {
    exe: String,
    path: String,
    is_lib_game: bool,
    seen_gen: u64,
}

pub struct TelemetryMonitor {
    pub hw: HardwareInfo,
    pdh: Option<PdhState>,
    gpu: GpuBackend,
    last_game_pid: Option<u32>,
    last_game_cpu_100ns: u64,
    last_game_sample: Instant,
    game_session_start: Option<Instant>,
    consecutive_throttle_ticks: u32,
    pending_bottleneck: BottleneckState,
    pending_bottleneck_ticks: u8,
    confirmed_bottleneck: BottleneckState,
    logical_cpus: f64,
    pid_cache: HashMap<u32, CachedPid>,
    scan_gen: u64,
    last_proc_scan: Instant,
    cached_game: Option<(ActiveGameInfo, Option<String>)>,
}

impl TelemetryMonitor {
    pub fn new() -> Self {
        let (cpu_name, cpu_base_mhz) = read_cpu_registry_info();
        let cpu_cores = std::thread::available_parallelism()
            .map(|n| n.get())
            .unwrap_or(8);
        let (_, total_ram_gb) = get_ram_gb();
        let gpu = init_best_gpu_backend();
        let pdh = init_pdh();

        let (gpu_name, gpu_backend, gpu_vram_mb) = gpu.identity();

        let hw = HardwareInfo {
            cpu_name,
            cpu_cores,
            cpu_base_mhz,
            gpu_name,
            gpu_backend,
            gpu_vram_mb,
            total_ram_gb,
            is_elevated: crate::system::is_elevated(),
        };

        Self {
            hw,
            pdh,
            gpu,
            last_game_pid: None,
            last_game_cpu_100ns: 0,
            last_game_sample: Instant::now(),
            game_session_start: None,
            consecutive_throttle_ticks: 0,
            pending_bottleneck: BottleneckState::Unknown,
            pending_bottleneck_ticks: 0,
            confirmed_bottleneck: BottleneckState::Unknown,
            logical_cpus: cpu_cores.max(1) as f64,
            pid_cache: HashMap::with_capacity(256),
            scan_gen: 0,
            last_proc_scan: Instant::now() - std::time::Duration::from_secs(10),
            cached_game: None,
        }
    }

    pub fn sample(
        &mut self,
        cfg: &AppConfig,
        active_plan_name: String,
        active_cap_mhz: u32,
    ) -> (TelemetrySnapshot, Option<String>) {
        // 1. CPU Load & Effective Clock via PDH
        let mut total_cpu_pct = 0.0f64;
        let mut eff_mhz = self.hw.cpu_base_mhz;
        if let Some(pdh) = &self.pdh {
            unsafe {
                if (pdh.collect)(pdh.query) == 0 {
                    if let Some(u) = pdh_read_double(pdh.get_val, pdh.cpu_util) {
                        total_cpu_pct = u.clamp(0.0, 100.0);
                    }
                    if let Some(p) = pdh_read_double(pdh.get_val, pdh.cpu_perf) {
                        eff_mhz = ((self.hw.cpu_base_mhz as f64) * (p / 100.0)).round() as u32;
                    }
                }
            }
        }

        // 2. Active Game Detection (throttled to at most once every 1.9s even if overlay ticks at 1s)
        let mut matched_profile_id: Option<String> = None;
        let active_game = if self.last_proc_scan.elapsed().as_millis() >= 1850 {
            self.last_proc_scan = Instant::now();
            let g = self.detect_active_game(cfg, &mut matched_profile_id);
            self.cached_game = g.clone().map(|info| (info, matched_profile_id.clone()));
            g
        } else if let Some((ref info, ref prof_id)) = self.cached_game {
            matched_profile_id = prof_id.clone();
            Some(info.clone())
        } else {
            None
        };

        // 3. Universal GPU Telemetry (NVML -> AMD ADL2 -> Windows WDDM D3DKMT + PDH)
        let g = self.gpu.sample();
        let gpu_available = g.available;
        let gpu_temp_available = g.temp_available;
        let gpu_temp_c = g.temp_c;
        let gpu_util_pct = g.util_pct;
        let gpu_clock_mhz = g.clock_mhz;
        let gpu_power_w = g.power_w;
        let gpu_vram_used_mb = g.vram_used_mb;

        let (free_ram_gb, total_ram_gb) = get_ram_gb();

        // 4. Thermal Throttle Detection
        let matched_prof = matched_profile_id
            .as_deref()
            .and_then(|id| cfg.games.iter().find(|g| g.id == id));
        let gpu_hot_limit = cfg.effective_gpu_hot_c(matched_prof);

        let game_active = active_game.is_some();
        let game_cpu = active_game.as_ref().map(|g| g.cpu_pct).unwrap_or(0.0);
        let cpu_low_clock = game_active
            && game_cpu >= 18.0
            && eff_mhz > 400
            && eff_mhz < cfg.cpu_throttle_mhz_threshold;
        let gpu_hot = gpu_temp_available && gpu_temp_c >= gpu_hot_limit;

        if cpu_low_clock || gpu_hot {
            self.consecutive_throttle_ticks = self.consecutive_throttle_ticks.saturating_add(1);
        } else {
            self.consecutive_throttle_ticks = self.consecutive_throttle_ticks.saturating_sub(1);
        }

        let is_throttling = self.consecutive_throttle_ticks >= 4;
        let throttle_reason = if is_throttling {
            if cpu_low_clock && gpu_hot {
                format!("CPU clock dropped ({eff_mhz} MHz) & GPU hot ({gpu_temp_c}°C)")
            } else if cpu_low_clock {
                format!("CPU thermal/power throttling ({eff_mhz} MHz under load)")
            } else {
                format!("High chassis/GPU heat ({gpu_temp_c}°C)")
            }
        } else {
            String::new()
        };

        let raw_bnd = classify_bottleneck(
            game_active,
            is_throttling,
            gpu_available,
            gpu_temp_available,
            gpu_temp_c,
            gpu_hot_limit,
            gpu_util_pct,
            total_cpu_pct,
            game_cpu,
        );
        if !game_active {
            self.pending_bottleneck = BottleneckState::Unknown;
            self.pending_bottleneck_ticks = 0;
            self.confirmed_bottleneck = BottleneckState::Unknown;
        } else if raw_bnd == self.confirmed_bottleneck {
            self.pending_bottleneck = raw_bnd;
            self.pending_bottleneck_ticks = 0;
        } else if raw_bnd == self.pending_bottleneck {
            self.pending_bottleneck_ticks = self.pending_bottleneck_ticks.saturating_add(1);
            if self.pending_bottleneck_ticks >= 3 || self.confirmed_bottleneck == BottleneckState::Unknown {
                self.confirmed_bottleneck = raw_bnd;
                self.pending_bottleneck_ticks = 0;
            }
        } else {
            self.pending_bottleneck = raw_bnd;
            self.pending_bottleneck_ticks = 1;
        }
        let (on_ac_power, battery_pct) = get_ac_battery_status();

        let now_ms = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_millis() as u64)
            .unwrap_or(0);

        (
            TelemetrySnapshot {
                timestamp_ms: now_ms,
                total_cpu_pct,
                effective_cpu_mhz: eff_mhz,
                active_power_plan: active_plan_name,
                active_cap_mhz,
                gpu_available,
                gpu_temp_available,
                gpu_temp_c,
                gpu_util_pct,
                gpu_clock_mhz,
                gpu_power_w,
                gpu_vram_used_mb,
                free_ram_gb,
                total_ram_gb,
                active_game,
                is_throttling,
                throttle_reason,
                bottleneck: self.confirmed_bottleneck,
                on_ac_power,
                battery_pct,
                fps: None,
                fps_1_low: None,
                fps_0_1_low: None,
                frametime_ms: None,
                render_latency_ms: None,
                input_latency_ms: None,
                stutter_count: 0,
                present_mode: PresentMode::Unknown,
                recent_frametimes_ms: [0.0; SPARKLINE_LEN],
                recent_ft_len: 0,
                network_ping_ms: None,
            },
            matched_profile_id,
        )
    }

    fn detect_active_game(
        &mut self,
        cfg: &AppConfig,
        matched_profile_id: &mut Option<String>,
    ) -> Option<ActiveGameInfo> {
        let procs = enumerate_processes(false);

        // Pass 1: Match against configured game profiles (zero OpenProcess calls for single match).
        // If multiple processes match (e.g. wildcard matching both stub & renderer), prefer the
        // foreground window PID or the highest-RAM process so ETW tracks the real renderer.
        let mut found: Option<(u32, String, String, String, bool)> = None;
        let mut pass1_matches: Vec<(u32, &crate::config::GameProfile, &str)> = Vec::new();
        for p in &procs {
            if let Some(prof) = cfg.match_profile(&p.exe) {
                pass1_matches.push((p.pid, prof, p.exe.as_str()));
            }
        }
        if pass1_matches.len() == 1 {
            let (pid, prof, exe) = pass1_matches[0];
            *matched_profile_id = Some(prof.id.clone());
            found = Some((pid, prof.id.clone(), prof.name.clone(), exe.to_string(), false));
        } else if pass1_matches.len() > 1 {
            let fg_pid = unsafe {
                let hwnd = GetForegroundWindow();
                let mut pid = 0u32;
                if !hwnd.is_null() {
                    GetWindowThreadProcessId(hwnd, &mut pid);
                }
                pid
            };
            let best = pass1_matches
                .iter()
                .find(|(pid, _, _)| *pid == fg_pid)
                .copied()
                .unwrap_or_else(|| {
                    pass1_matches
                        .iter()
                        .copied()
                        .max_by(|a, b| {
                            get_process_ram_mb(a.0)
                                .partial_cmp(&get_process_ram_mb(b.0))
                                .unwrap_or(std::cmp::Ordering::Equal)
                        })
                        .unwrap_or(pass1_matches[0])
                });
            let (pid, prof, exe) = best;
            *matched_profile_id = Some(prof.id.clone());
            found = Some((pid, prof.id.clone(), prof.name.clone(), exe.to_string(), false));
        }

        // Pass 2: Universal library auto-detect with PID cache (only queries brand-new PIDs)
        if found.is_none() && cfg.auto_detect_library_games {
            self.scan_gen = self.scan_gen.wrapping_add(1);
            let cur_gen = self.scan_gen;
            let mut best_ram = 250.0f64;

            for p in &procs {
                if p.pid <= 4 {
                    continue;
                }
                let entry = self.pid_cache.entry(p.pid).or_insert_with(|| {
                    let path = get_process_path(p.pid).unwrap_or_default();
                    let is_lib = is_library_game_path(&p.exe, &path);
                    CachedPid {
                        exe: p.exe.clone(),
                        path,
                        is_lib_game: is_lib,
                        seen_gen: cur_gen,
                    }
                });
                if !entry.exe.eq_ignore_ascii_case(&p.exe) {
                    let path = get_process_path(p.pid).unwrap_or_default();
                    entry.is_lib_game = is_library_game_path(&p.exe, &path);
                    entry.exe = p.exe.clone();
                    entry.path = path;
                }
                entry.seen_gen = cur_gen;

                if entry.is_lib_game {
                    let ram = get_process_ram_mb(p.pid);
                    if ram > best_ram {
                        best_ram = ram;
                        let pretty = derive_game_name(&p.exe, &entry.path);
                        let id = format!("auto:{}", p.exe.to_ascii_lowercase());
                        found = Some((p.pid, id, pretty, p.exe.clone(), true));
                    }
                }
            }

            // Prune exited PIDs every 8 scans to keep HashMap compact without per-tick churn
            if cur_gen.is_multiple_of(8) {
                self.pid_cache.retain(|_, v| v.seen_gen == cur_gen);
            }
        }

        let Some((pid, id, name, exe, auto_discovered)) = found else {
            self.last_game_pid = None;
            self.game_session_start = None;
            return None;
        };

        let ram_mb = get_process_ram_mb(pid);
        let now = Instant::now();
        let cpu_100ns = read_process_cpu_100ns(pid).unwrap_or(0);
        let mut cpu_pct = 0.0f64;

        if self.last_game_pid != Some(pid) {
            self.last_game_pid = Some(pid);
            self.last_game_cpu_100ns = cpu_100ns;
            self.last_game_sample = now;
            self.game_session_start = Some(now);
        } else {
            let dt_secs = now.duration_since(self.last_game_sample).as_secs_f64();
            if dt_secs > 0.2 && cpu_100ns >= self.last_game_cpu_100ns {
                let d_cpu_secs = (cpu_100ns - self.last_game_cpu_100ns) as f64 / 10_000_000.0;
                cpu_pct = (100.0 * d_cpu_secs / (dt_secs * self.logical_cpus)).clamp(0.0, 100.0);
                self.last_game_cpu_100ns = cpu_100ns;
                self.last_game_sample = now;
            }
        }

        let session_secs = self
            .game_session_start
            .map(|s| now.duration_since(s).as_secs())
            .unwrap_or(0);

        Some(ActiveGameInfo {
            id,
            name,
            exe,
            pid,
            cpu_pct,
            ram_mb,
            session_secs,
            auto_discovered,
        })
    }
}

impl Drop for TelemetryMonitor {
    fn drop(&mut self) {
        if let Some(pdh) = self.pdh.take() {
            unsafe { (pdh.close)(pdh.query); }
        }
        self.gpu.shutdown();
    }
}

fn derive_game_name(exe: &str, full_path: &str) -> String {
    let lower = full_path.to_ascii_lowercase();
    for marker in ["\\steamapps\\common\\", "\\epic games\\", "\\riot games\\", "\\xboxgames\\", "\\gog games\\"] {
        if let Some(idx) = lower.find(marker) {
            let after = &full_path[idx + marker.len()..];
            if let Some(folder) = after.split('\\').next() {
                if !folder.is_empty() {
                    return folder.to_string();
                }
            }
        }
    }
    exe.strip_suffix(".exe")
        .or_else(|| exe.strip_suffix(".EXE"))
        .unwrap_or(exe)
        .to_string()
}

fn read_process_cpu_100ns(pid: u32) -> Option<u64> {
    unsafe {
        let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if h.is_null() {
            return None;
        }
        let mut creation: FILETIME = std::mem::zeroed();
        let mut exit: FILETIME = std::mem::zeroed();
        let mut kernel: FILETIME = std::mem::zeroed();
        let mut user: FILETIME = std::mem::zeroed();
        let ok = GetProcessTimes(h, &mut creation, &mut exit, &mut kernel, &mut user);
        CloseHandle(h);
        if ok != 0 {
            let k = ((kernel.dwHighDateTime as u64) << 32) | (kernel.dwLowDateTime as u64);
            let u = ((user.dwHighDateTime as u64) << 32) | (user.dwLowDateTime as u64);
            Some(k + u)
        } else {
            None
        }
    }
}

fn read_cpu_registry_info() -> (String, u32) {
    let mut name = "Unknown CPU".to_string();
    let mut mhz = 2800u32;
    unsafe {
        let subkey: Vec<u16> = "HARDWARE\\DESCRIPTION\\System\\CentralProcessor\\0\0"
            .encode_utf16()
            .collect();
        let mut hkey: HKEY = std::ptr::null_mut();
        if RegOpenKeyExW(HKEY_LOCAL_MACHINE, subkey.as_ptr(), 0, KEY_READ, &mut hkey) == 0 {
            let val_name: Vec<u16> = "ProcessorNameString\0".encode_utf16().collect();
            let mut buf = [0u16; 256];
            let mut len = (buf.len() * 2) as u32;
            if RegQueryValueExW(
                hkey,
                val_name.as_ptr(),
                std::ptr::null(),
                std::ptr::null_mut(),
                buf.as_mut_ptr() as *mut u8,
                &mut len,
            ) == 0
            {
                let count = (len as usize / 2).min(buf.len());
                let s = String::from_utf16_lossy(&buf[..count]);
                name = s.trim_matches('\0').trim().to_string();
            }

            let mhz_key: Vec<u16> = "~MHz\0".encode_utf16().collect();
            let mut mhz_val = 0u32;
            let mut mhz_len = 4u32;
            if RegQueryValueExW(
                hkey,
                mhz_key.as_ptr(),
                std::ptr::null(),
                std::ptr::null_mut(),
                &mut mhz_val as *mut u32 as *mut u8,
                &mut mhz_len,
            ) == 0
                && mhz_val > 500
            {
                mhz = mhz_val;
            }
            RegCloseKey(hkey);
        }
    }
    (name, mhz)
}

fn init_pdh() -> Option<PdhState> {
    unsafe {
        let lib = Library::new("pdh.dll").ok()?;
        let open: Symbol<FnPdhOpenQueryW> = lib.get(b"PdhOpenQueryW\0").ok()?;
        let add: Symbol<FnPdhAddEnglishCounterW> = lib.get(b"PdhAddEnglishCounterW\0").ok()?;
        let collect: Symbol<FnPdhCollectQueryData> = lib.get(b"PdhCollectQueryData\0").ok()?;
        let get_val: Symbol<FnPdhGetFormattedCounterValue> =
            lib.get(b"PdhGetFormattedCounterValue\0").ok()?;
        let close: Symbol<FnPdhCloseQuery> = lib.get(b"PdhCloseQuery\0").ok()?;

        let mut query: PdhHandle = std::ptr::null_mut();
        if open(std::ptr::null(), 0, &mut query) != 0 {
            return None;
        }

        let util_path: Vec<u16> = "\\Processor Information(_Total)\\% Processor Utility\0"
            .encode_utf16()
            .collect();
        let perf_path: Vec<u16> = "\\Processor Information(_Total)\\% Processor Performance\0"
            .encode_utf16()
            .collect();

        let mut cpu_util: PdhHandle = std::ptr::null_mut();
        let mut cpu_perf: PdhHandle = std::ptr::null_mut();
        let _ = add(query, util_path.as_ptr(), 0, &mut cpu_util);
        let _ = add(query, perf_path.as_ptr(), 0, &mut cpu_perf);
        let _ = collect(query);

        let collect_fn = *collect;
        let get_val_fn = *get_val;
        let close_fn = *close;

        Some(PdhState {
            _lib: lib,
            query,
            cpu_util,
            cpu_perf,
            collect: collect_fn,
            get_val: get_val_fn,
            close: close_fn,
        })
    }
}

unsafe fn pdh_read_double(get_val: FnPdhGetFormattedCounterValue, counter: PdhHandle) -> Option<f64> {
    if counter.is_null() {
        return None;
    }
    let mut val = PdhFmtCounterValue {
        c_status: 0,
        value: PdhCounterValueUnion { double_val: 0.0 },
    };
    if unsafe { get_val(counter, PDH_FMT_DOUBLE, std::ptr::null_mut(), &mut val) } == 0
        && val.c_status == 0
    {
        return Some(unsafe { val.value.double_val });
    }
    None
}

fn init_nvml() -> Option<NvmlState> {
    unsafe {
        let lib = Library::new("nvml.dll").ok()?;
        let init: Symbol<FnNvmlInit> = lib.get(b"nvmlInit_v2\0").ok()?;
        let shutdown: Symbol<FnNvmlShutdown> = lib.get(b"nvmlShutdown\0").ok()?;
        let get_handle: Symbol<FnNvmlGetHandle> = lib.get(b"nvmlDeviceGetHandleByIndex_v2\0").ok()?;

        if init() != 0 {
            return None;
        }
        let mut device: *mut c_void = std::ptr::null_mut();
        if get_handle(0, &mut device) != 0 || device.is_null() {
            shutdown();
            return None;
        }

        let mut gpu_name = "NVIDIA GPU".to_string();
        if let Ok(get_name) = lib.get::<FnNvmlGetName>(b"nvmlDeviceGetName\0") {
            let mut buf = [0i8; 96];
            if get_name(device, buf.as_mut_ptr(), buf.len() as u32) == 0 {
                if let Ok(s) = CStr::from_ptr(buf.as_ptr()).to_str() {
                    gpu_name = s.to_string();
                }
            }
        }

        let get_temp = lib.get::<FnNvmlGetTemp>(b"nvmlDeviceGetTemperature\0").ok().map(|f| *f);
        let get_util = lib.get::<FnNvmlGetUtil>(b"nvmlDeviceGetUtilizationRates\0").ok().map(|f| *f);
        let get_clock = lib.get::<FnNvmlGetClock>(b"nvmlDeviceGetClockInfo\0").ok().map(|f| *f);
        let get_power = lib.get::<FnNvmlGetPower>(b"nvmlDeviceGetPowerUsage\0").ok().map(|f| *f);
        let get_mem = lib.get::<FnNvmlGetMem>(b"nvmlDeviceGetMemoryInfo\0").ok().map(|f| *f);
        let shutdown_fn = *shutdown;

        let mut vram_total_mb = 0u32;
        if let Some(f) = get_mem {
            let mut m = NvmlMemory { total: 0, free: 0, used: 0 };
            if f(device, &mut m) == 0 {
                vram_total_mb = (m.total / (1024 * 1024)) as u32;
            }
        }

        Some(NvmlState {
            _lib: lib,
            device,
            shutdown: shutdown_fn,
            get_temp,
            get_util,
            get_clock,
            get_power,
            get_mem,
            gpu_name,
            vram_total_mb,
        })
    }
}

// ============================================================================
// Universal Multi-Vendor GPU Backend (NVML -> AMD ADL2 -> Windows WDDM/DXGI)
// ============================================================================

impl GpuBackend {
    fn identity(&self) -> (String, String, u32) {
        match self {
            GpuBackend::Nvml(n) => (n.gpu_name.clone(), "NVML".into(), n.vram_total_mb),
            GpuBackend::AmdAdl(a) => (a.gpu_name.clone(), "AMD ADL2".into(), a.vram_total_mb),
            GpuBackend::Wddm(w) => {
                let tag = match w.vendor_id {
                    0x8086 => "Intel WDDM/DXGI",
                    0x1002 => "AMD WDDM/DXGI",
                    0x10DE => "NVIDIA WDDM/DXGI",
                    _ => "WDDM/DXGI",
                };
                (w.gpu_name.clone(), tag.into(), w.vram_total_mb)
            }
            GpuBackend::None => ("No Hardware GPU Detected".into(), "None".into(), 0),
        }
    }

    fn sample(&mut self) -> GpuSample {
        match self {
            GpuBackend::Nvml(n) => sample_nvml(n),
            GpuBackend::AmdAdl(a) => sample_amd_adl(a),
            GpuBackend::Wddm(w) => sample_wddm(w),
            GpuBackend::None => GpuSample::default(),
        }
    }

    fn shutdown(&mut self) {
        match std::mem::replace(self, GpuBackend::None) {
            GpuBackend::Nvml(n) => unsafe {
                let _ = (n.shutdown)();
            },
            GpuBackend::AmdAdl(mut a) => {
                if let Some(mut w) = a.wddm_aux.take() {
                    w.shutdown();
                }
                unsafe {
                    let _ = (a.destroy)(a.ctx);
                }
            }
            GpuBackend::Wddm(mut w) => w.shutdown(),
            GpuBackend::None => {}
        }
    }
}

fn init_best_gpu_backend() -> GpuBackend {
    if let Some(n) = init_nvml() {
        return GpuBackend::Nvml(n);
    }
    if let Some(a) = init_amd_adl() {
        return GpuBackend::AmdAdl(a);
    }
    if let Some(w) = init_wddm_gpu(None) {
        return GpuBackend::Wddm(w);
    }
    GpuBackend::None
}

fn sample_nvml(n: &NvmlState) -> GpuSample {
    let mut s = GpuSample {
        available: true,
        ..GpuSample::default()
    };
    unsafe {
        if let Some(f) = n.get_temp {
            let mut t = 0u32;
            if f(n.device, 0, &mut t) == 0 && (1..=135).contains(&t) {
                s.temp_c = t;
                s.temp_available = true;
            }
        }
        if let Some(f) = n.get_util {
            let mut u = NvmlUtilization { gpu: 0, memory: 0 };
            if f(n.device, &mut u) == 0 {
                s.util_pct = u.gpu.min(100);
            }
        }
        if let Some(f) = n.get_clock {
            let mut c = 0u32;
            if f(n.device, 0, &mut c) == 0 {
                s.clock_mhz = c;
            }
        }
        if let Some(f) = n.get_power {
            let mut pw = 0u32;
            if f(n.device, &mut pw) == 0 {
                s.power_w = pw as f64 / 1000.0;
            }
        }
        if let Some(f) = n.get_mem {
            let mut m = NvmlMemory {
                total: 0,
                free: 0,
                used: 0,
            };
            if f(n.device, &mut m) == 0 {
                s.vram_used_mb = (m.used / (1024 * 1024)) as u32;
            }
        }
    }
    s
}

// --- AMD ADL2 Backend ---

unsafe extern "C" fn adl_malloc_cb(size: i32) -> *mut c_void {
    if size <= 0 {
        return std::ptr::null_mut();
    }
    type FnGetProcessHeap = unsafe extern "system" fn() -> *mut c_void;
    type FnHeapAlloc = unsafe extern "system" fn(*mut c_void, u32, usize) -> *mut c_void;
    struct CachedHeap {
        _lib: Library,
        get_heap: FnGetProcessHeap,
        heap_alloc: FnHeapAlloc,
    }
    unsafe impl Send for CachedHeap {}
    unsafe impl Sync for CachedHeap {}
    static HEAP_CELL: OnceLock<Option<CachedHeap>> = OnceLock::new();

    if let Some(h) = HEAP_CELL.get_or_init(|| unsafe {
        let lib = Library::new("kernel32.dll").ok()?;
        let get_heap = *lib.get::<FnGetProcessHeap>(b"GetProcessHeap\0").ok()?;
        let heap_alloc = *lib.get::<FnHeapAlloc>(b"HeapAlloc\0").ok()?;
        Some(CachedHeap {
            _lib: lib,
            get_heap,
            heap_alloc,
        })
    }) {
        let heap = unsafe { (h.get_heap)() };
        if !heap.is_null() {
            // HEAP_ZERO_MEMORY = 0x00000008
            return unsafe { (h.heap_alloc)(heap, 0x0000_0008, size as usize) };
        }
    }
    std::ptr::null_mut()
}

fn init_amd_adl() -> Option<AmdAdlState> {
    unsafe {
        let lib = Library::new("atiadlxx.dll")
            .or_else(|_| Library::new("atiadlxy.dll"))
            .ok()?;
        let create: Symbol<FnAdl2MainCreate> = lib.get(b"ADL2_Main_Control_Create\0").ok()?;
        let destroy: Symbol<FnAdl2MainDestroy> = lib.get(b"ADL2_Main_Control_Destroy\0").ok()?;
        let count_fn: Symbol<FnAdl2AdapterCount> =
            lib.get(b"ADL2_Adapter_NumberOfAdapters_Get\0").ok()?;
        let info_fn: Symbol<FnAdl2AdapterInfoGet> =
            lib.get(b"ADL2_Adapter_AdapterInfo_Get\0").ok()?;

        let mut ctx: *mut c_void = std::ptr::null_mut();
        if create(adl_malloc_cb, 1, &mut ctx) != 0 || ctx.is_null() {
            return None;
        }

        let mut num_adapters = 0i32;
        if count_fn(ctx, &mut num_adapters) != 0 || num_adapters <= 0 || num_adapters > 64 {
            destroy(ctx);
            return None;
        }

        let mut infos: Vec<AdlAdapterInfo> = (0..num_adapters as usize)
            .map(|_| std::mem::zeroed())
            .collect();
        let buf_bytes = (infos.len() * std::mem::size_of::<AdlAdapterInfo>()) as i32;
        if info_fn(ctx, infos.as_mut_ptr(), buf_bytes) != 0 {
            destroy(ctx);
            return None;
        }

        // Pick first active AMD adapter (VendorID 0x1002 = 4098)
        let chosen = infos
            .iter()
            .find(|a| a.i_vendor_id == 0x1002 && (a.i_present != 0 || a.i_exist != 0))
            .or_else(|| infos.iter().find(|a| a.i_vendor_id == 0x1002))?;

        let adapter_index = chosen.i_adapter_index;
        let name_end = chosen
            .str_adapter_name
            .iter()
            .position(|&b| b == 0)
            .unwrap_or(chosen.str_adapter_name.len());
        let mut gpu_name = String::from_utf8_lossy(&chosen.str_adapter_name[..name_end])
            .trim()
            .to_string();
        if gpu_name.is_empty() {
            gpu_name = "AMD Radeon GPU".into();
        }

        let pmlog_get = lib
            .get::<FnAdl2PmLogGet>(b"ADL2_New_QueryPMLogData_Get\0")
            .ok()
            .map(|f| *f);
        let odn_temp_get = lib
            .get::<FnAdl2OdnTempGet>(b"ADL2_OverdriveN_Temperature_Get\0")
            .ok()
            .map(|f| *f);
        let odn_perf_get = lib
            .get::<FnAdl2OdnPerfGet>(b"ADL2_OverdriveN_PerformanceStatus_Get\0")
            .ok()
            .map(|f| *f);

        if pmlog_get.is_none() && odn_temp_get.is_none() && odn_perf_get.is_none() {
            destroy(ctx);
            return None;
        }

        let wddm_aux = init_wddm_gpu(Some(0x1002));
        let vram_total_mb = wddm_aux.as_ref().map(|w| w.vram_total_mb).unwrap_or(0);
        let destroy_fn = *destroy;

        Some(AmdAdlState {
            _lib: lib,
            ctx,
            adapter_index,
            destroy: destroy_fn,
            pmlog_get,
            odn_temp_get,
            odn_perf_get,
            gpu_name,
            vram_total_mb,
            wddm_aux,
        })
    }
}

fn sample_amd_adl(a: &mut AmdAdlState) -> GpuSample {
    let mut s = GpuSample {
        available: true,
        ..GpuSample::default()
    };

    // 1. Try Overdrive8 / RDNA PMLog sensors
    if let Some(pmlog_fn) = a.pmlog_get {
        unsafe {
            let mut out: AdlPmLogDataOutput = std::mem::zeroed();
            out.size = std::mem::size_of::<AdlPmLogDataOutput>() as i32;
            if pmlog_fn(a.ctx, a.adapter_index, &mut out) == 0 {
                let edge = out.sensors[ADL_PMLOG_TEMPERATURE_EDGE];
                if edge.supported != 0 && (1..=135).contains(&edge.value) {
                    s.temp_c = edge.value as u32;
                    s.temp_available = true;
                }
                let gfx_clk = out.sensors[ADL_PMLOG_CLK_GFXCLK];
                if gfx_clk.supported != 0 && gfx_clk.value > 0 {
                    s.clock_mhz = gfx_clk.value as u32;
                }
                let act = out.sensors[ADL_PMLOG_INFO_ACTIVITY_GFX];
                if act.supported != 0 && (0..=100).contains(&act.value) {
                    s.util_pct = act.value as u32;
                }
                let board_p = out.sensors[ADL_PMLOG_BOARD_POWER];
                let asic_p = out.sensors[ADL_PMLOG_ASIC_POWER];
                if board_p.supported != 0 && (0..=900).contains(&board_p.value) {
                    s.power_w = board_p.value as f64;
                } else if asic_p.supported != 0 && (0..=900).contains(&asic_p.value) {
                    s.power_w = asic_p.value as f64;
                }
            }
        }
    }

    // 2. Fallback to OverdriveN (Polaris / Vega / older Radeon)
    if !s.temp_available {
        if let Some(temp_fn) = a.odn_temp_get {
            unsafe {
                let mut mc = 0i32;
                // Sensor type 1 = Edge temperature (millidegrees Celsius)
                if temp_fn(a.ctx, a.adapter_index, 1, &mut mc) == 0 && (1000..=135_000).contains(&mc)
                {
                    s.temp_c = (mc / 1000) as u32;
                    s.temp_available = true;
                }
            }
        }
    }
    if s.util_pct == 0 && s.clock_mhz == 0 {
        if let Some(perf_fn) = a.odn_perf_get {
            unsafe {
                let mut perf: AdlOdnPerformanceStatus = std::mem::zeroed();
                if perf_fn(a.ctx, a.adapter_index, &mut perf) == 0 {
                    if perf.i_core_clock > 0 {
                        // ADL OverdriveN reports clocks in 10 kHz units (e.g. 180000 = 1800 MHz)
                        s.clock_mhz = if perf.i_core_clock > 10_000 {
                            (perf.i_core_clock / 100) as u32
                        } else {
                            perf.i_core_clock as u32
                        };
                    }
                    if (0..=100).contains(&perf.i_gpu_activity_percent) {
                        s.util_pct = perf.i_gpu_activity_percent as u32;
                    }
                }
            }
        }
    }

    // 3. Supplement VRAM used & fallback temp/util from Windows WDDM/PDH
    if let Some(w) = a.wddm_aux.as_mut() {
        let ws = sample_wddm(w);
        if s.vram_used_mb == 0 {
            s.vram_used_mb = ws.vram_used_mb;
        }
        if !s.temp_available && ws.temp_available {
            s.temp_c = ws.temp_c;
            s.temp_available = true;
        }
        if s.util_pct == 0 {
            s.util_pct = ws.util_pct;
        }
    }
    s
}

// --- Official Windows WDDM D3DKMT + DXGI + PDH Universal GPU Backend ---

struct DxgiAdapterSummary {
    name: String,
    vendor_id: u32,
    luid_low: u32,
    luid_high: i32,
    vram_total_mb: u32,
}

fn enumerate_primary_dxgi_adapter(prefer_vendor: Option<u32>) -> Option<DxgiAdapterSummary> {
    #[repr(C)]
    struct Guid {
        d1: u32,
        d2: u16,
        d3: u16,
        d4: [u8; 8],
    }
    // IID_IDXGIFactory1 = {770aae78-f26f-4dba-a829-253c83d1b387}
    const IID_DXGI_FACTORY1: Guid = Guid {
        d1: 0x770aae78,
        d2: 0xf26f,
        d3: 0x4dba,
        d4: [0xa8, 0x29, 0x25, 0x3c, 0x83, 0xd1, 0xb3, 0x87],
    };

    type FnCreateDxgiFactory1 = unsafe extern "system" fn(*const Guid, *mut *mut c_void) -> i32;
    type FnComRelease = unsafe extern "system" fn(*mut c_void) -> u32;
    type FnEnumAdapters1 = unsafe extern "system" fn(*mut c_void, u32, *mut *mut c_void) -> i32;
    type FnGetDesc1 = unsafe extern "system" fn(*mut c_void, *mut DxgiAdapterDesc1) -> i32;

    unsafe {
        let lib = Library::new("dxgi.dll").ok()?;
        let create: Symbol<FnCreateDxgiFactory1> = lib.get(b"CreateDXGIFactory1\0").ok()?;
        let mut factory: *mut c_void = std::ptr::null_mut();
        if create(&IID_DXGI_FACTORY1, &mut factory) < 0 || factory.is_null() {
            return None;
        }

        let factory_vtbl = *(factory as *const *const *const c_void);
        let release_factory: FnComRelease = std::mem::transmute(*factory_vtbl.add(2));
        let enum_adapters1: FnEnumAdapters1 = std::mem::transmute(*factory_vtbl.add(12));

        let mut best: Option<DxgiAdapterSummary> = None;
        for idx in 0..16u32 {
            let mut adapter: *mut c_void = std::ptr::null_mut();
            if enum_adapters1(factory, idx, &mut adapter) < 0 || adapter.is_null() {
                break;
            }
            let adp_vtbl = *(adapter as *const *const *const c_void);
            let release_adp: FnComRelease = std::mem::transmute(*adp_vtbl.add(2));
            let get_desc1: FnGetDesc1 = std::mem::transmute(*adp_vtbl.add(10));

            let mut desc: DxgiAdapterDesc1 = std::mem::zeroed();
            if get_desc1(adapter, &mut desc) >= 0 && (desc.flags & DXGI_ADAPTER_FLAG_SOFTWARE) == 0
            {
                let end = desc
                    .description
                    .iter()
                    .position(|&c| c == 0)
                    .unwrap_or(desc.description.len());
                let name = String::from_utf16_lossy(&desc.description[..end])
                    .trim()
                    .to_string();
                let vram_mb = (desc.dedicated_video_memory / (1024 * 1024)) as u32;
                let cand = DxgiAdapterSummary {
                    name: if name.is_empty() {
                        "Hardware GPU".into()
                    } else {
                        name
                    },
                    vendor_id: desc.vendor_id,
                    luid_low: desc.adapter_luid_low,
                    luid_high: desc.adapter_luid_high,
                    vram_total_mb: vram_mb,
                };
                let replace = match (&best, prefer_vendor) {
                    (None, _) => true,
                    (Some(cur), Some(pref)) => {
                        let cur_match = cur.vendor_id == pref;
                        let cand_match = cand.vendor_id == pref;
                        (cand_match && !cur_match)
                            || (cand_match == cur_match && cand.vram_total_mb > cur.vram_total_mb)
                    }
                    (Some(cur), None) => cand.vram_total_mb > cur.vram_total_mb,
                };
                if replace {
                    best = Some(cand);
                }
            }
            release_adp(adapter);
        }

        release_factory(factory);
        best
    }
}

fn init_wddm_gpu(prefer_vendor: Option<u32>) -> Option<WddmGpuState> {
    let adp = enumerate_primary_dxgi_adapter(prefer_vendor)?;
    let luid_token = format!("luid_0x{:08x}_0x{:08x}", adp.luid_high as u32, adp.luid_low);

    // 1. Open D3DKMT adapter handle from LUID (official Windows WDDM 2.4+ user-mode API)
    let mut h_adapter = 0u32;
    let mut query_adapter_info: Option<FnD3dkmtQueryAdapterInfo> = None;
    let mut close_adapter: Option<FnD3dkmtCloseAdapter> = None;
    let gdi32 = unsafe { Library::new("gdi32.dll").ok() };
    if let Some(ref gdi) = gdi32 {
        unsafe {
            if let (Ok(open_fn), Ok(query_fn), Ok(close_fn)) = (
                gdi.get::<FnD3dkmtOpenAdapterFromLuid>(b"D3DKMTOpenAdapterFromLuid\0"),
                gdi.get::<FnD3dkmtQueryAdapterInfo>(b"D3DKMTQueryAdapterInfo\0"),
                gdi.get::<FnD3dkmtCloseAdapter>(b"D3DKMTCloseAdapter\0"),
            ) {
                let mut open_args = D3dkmtOpenAdapterFromLuid {
                    adapter_luid_low: adp.luid_low,
                    adapter_luid_high: adp.luid_high,
                    h_adapter: 0,
                };
                if open_fn(&mut open_args) == 0 && open_args.h_adapter != 0 {
                    h_adapter = open_args.h_adapter;
                    query_adapter_info = Some(*query_fn);
                    close_adapter = Some(*close_fn);
                }
            }
        }
    }

    // 2. Open Windows PDH GPU Engine & Adapter Memory counters (works across Intel/AMD/NVIDIA)
    let mut pdh_query: PdhHandle = std::ptr::null_mut();
    let mut pdh_gpu_util: PdhHandle = std::ptr::null_mut();
    let mut pdh_gpu_vram: PdhHandle = std::ptr::null_mut();
    let mut pdh_collect: Option<FnPdhCollectQueryData> = None;
    let mut pdh_get_array: Option<FnPdhGetFormattedCounterArrayW> = None;
    let mut pdh_close: Option<FnPdhCloseQuery> = None;
    let pdh_lib = unsafe { Library::new("pdh.dll").ok() };
    if let Some(ref lib) = pdh_lib {
        unsafe {
            if let (Ok(open), Ok(add), Ok(collect), Ok(get_arr), Ok(close)) = (
                lib.get::<FnPdhOpenQueryW>(b"PdhOpenQueryW\0"),
                lib.get::<FnPdhAddEnglishCounterW>(b"PdhAddEnglishCounterW\0"),
                lib.get::<FnPdhCollectQueryData>(b"PdhCollectQueryData\0"),
                lib.get::<FnPdhGetFormattedCounterArrayW>(b"PdhGetFormattedCounterArrayW\0"),
                lib.get::<FnPdhCloseQuery>(b"PdhCloseQuery\0"),
            ) {
                if open(std::ptr::null(), 0, &mut pdh_query) == 0 && !pdh_query.is_null() {
                    let util_path: Vec<u16> = "\\GPU Engine(*engtype_3D)\\Utilization Percentage\0"
                        .encode_utf16()
                        .collect();
                    let vram_path: Vec<u16> = "\\GPU Adapter Memory(*)\\Dedicated Usage\0"
                        .encode_utf16()
                        .collect();
                    let _ = add(pdh_query, util_path.as_ptr(), 0, &mut pdh_gpu_util);
                    let _ = add(pdh_query, vram_path.as_ptr(), 0, &mut pdh_gpu_vram);
                    let _ = collect(pdh_query);
                    pdh_collect = Some(*collect);
                    pdh_get_array = Some(*get_arr);
                    pdh_close = Some(*close);
                }
            }
        }
    }

    Some(WddmGpuState {
        _gdi32: gdi32,
        h_adapter,
        query_adapter_info,
        close_adapter,
        _pdh_lib: pdh_lib,
        pdh_query,
        pdh_gpu_util,
        pdh_gpu_vram,
        pdh_collect,
        pdh_get_array,
        pdh_close,
        luid_token,
        gpu_name: adp.name,
        vendor_id: adp.vendor_id,
        vram_total_mb: adp.vram_total_mb,
    })
}

impl WddmGpuState {
    fn shutdown(&mut self) {
        if self.h_adapter != 0 {
            if let Some(close_fn) = self.close_adapter {
                let arg = D3dkmtCloseAdapter {
                    h_adapter: self.h_adapter,
                };
                unsafe {
                    let _ = close_fn(&arg);
                }
            }
            self.h_adapter = 0;
        }
        if !self.pdh_query.is_null() {
            if let Some(close_fn) = self.pdh_close {
                unsafe {
                    let _ = close_fn(self.pdh_query);
                }
            }
            self.pdh_query = std::ptr::null_mut();
        }
    }
}

fn sample_wddm(w: &mut WddmGpuState) -> GpuSample {
    let mut s = GpuSample {
        available: true,
        ..GpuSample::default()
    };

    // 1. Query D3DKMT_ADAPTER_PERFDATA (WDDM 2.4+ temperature in deci-Celsius & memory clock)
    if w.h_adapter != 0 {
        if let Some(query_fn) = w.query_adapter_info {
            unsafe {
                let mut perf: D3dkmtAdapterPerfData = std::mem::zeroed();
                let req = D3dkmtQueryAdapterInfo {
                    h_adapter: w.h_adapter,
                    query_type: KMTQAITYPE_ADAPTERPERFDATA,
                    private_driver_data: &mut perf as *mut D3dkmtAdapterPerfData as *mut c_void,
                    private_driver_data_size: std::mem::size_of::<D3dkmtAdapterPerfData>() as u32,
                };
                if query_fn(&req) == 0 {
                    // Temperature is reported in deci-Celsius (e.g., 645 -> 64°C)
                    if (10..=1350).contains(&perf.temperature) {
                        s.temp_c = perf.temperature / 10;
                        s.temp_available = true;
                    }
                    if perf.memory_frequency >= 100_000_000 {
                        s.clock_mhz = (perf.memory_frequency / 1_000_000) as u32;
                    }
                }
            }
        }
    }

    // 2. Query Windows PDH GPU 3D Utilization % & Dedicated VRAM Usage filtered by LUID
    if !w.pdh_query.is_null() {
        if let (Some(collect), Some(get_arr)) = (w.pdh_collect, w.pdh_get_array) {
            unsafe {
                if collect(w.pdh_query) == 0 {
                    if let Some(util_sum) =
                        pdh_sum_matching_array(get_arr, w.pdh_gpu_util, &w.luid_token)
                    {
                        s.util_pct = util_sum.round().clamp(0.0, 100.0) as u32;
                    }
                    if let Some(vram_bytes) =
                        pdh_sum_matching_array(get_arr, w.pdh_gpu_vram, &w.luid_token)
                    {
                        s.vram_used_mb = (vram_bytes / (1024.0 * 1024.0)).max(0.0) as u32;
                    }
                }
            }
        }
    }

    s
}

unsafe fn pdh_sum_matching_array(
    get_arr: FnPdhGetFormattedCounterArrayW,
    counter: PdhHandle,
    luid_token_lower: &str,
) -> Option<f64> {
    if counter.is_null() {
        return None;
    }
    const PDH_MORE_DATA: i32 = 0x8000_07D2u32 as i32;
    let mut buf_size = 0u32;
    let mut item_count = 0u32;
    let st = unsafe { get_arr(counter, PDH_FMT_DOUBLE, &mut buf_size, &mut item_count, std::ptr::null_mut()) };
    if st != PDH_MORE_DATA || buf_size == 0 || buf_size > 2 * 1024 * 1024 {
        return None;
    }
    let mut buf = vec![0u8; buf_size as usize];
    let st2 = unsafe {
        get_arr(
            counter,
            PDH_FMT_DOUBLE,
            &mut buf_size,
            &mut item_count,
            buf.as_mut_ptr() as *mut c_void,
        )
    };
    if st2 != 0 || item_count == 0 {
        return None;
    }

    let items = buf.as_ptr() as *const PdhFmtCounterValueItemW;
    let mut matched_sum = 0.0f64;
    let mut matched_any = false;
    let mut fallback_sum = 0.0f64;

    for i in 0..item_count as usize {
        let it = unsafe { &*items.add(i) };
        if it.fmt_value.c_status != 0 {
            continue;
        }
        let val = unsafe { it.fmt_value.value.double_val };
        if !val.is_finite() || val < 0.0 {
            continue;
        }
        fallback_sum += val;
        if !it.sz_name.is_null() {
            let mut len = 0usize;
            while len < 512 && unsafe { *it.sz_name.add(len) } != 0 {
                len += 1;
            }
            let slice = unsafe { std::slice::from_raw_parts(it.sz_name, len) };
            let name_lower = String::from_utf16_lossy(slice).to_ascii_lowercase();
            if name_lower.contains(luid_token_lower) {
                matched_sum += val;
                matched_any = true;
            }
        }
    }

    if matched_any {
        Some(matched_sum)
    } else {
        Some(fallback_sum)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bottleneck_classifier_identifies_cpu_gpu_thermal_and_balanced() {
        assert_eq!(
            classify_bottleneck(true, true, true, true, 85, 83, 70, 60.0, 30.0),
            BottleneckState::ThermalBound
        );
        assert_eq!(
            classify_bottleneck(true, false, true, true, 72, 83, 98, 45.0, 20.0),
            BottleneckState::GpuBound
        );
        assert_eq!(
            classify_bottleneck(true, false, true, true, 68, 83, 55, 78.0, 42.0),
            BottleneckState::CpuBound
        );
        assert_eq!(
            classify_bottleneck(true, false, true, true, 65, 83, 88, 50.0, 25.0),
            BottleneckState::Balanced
        );
    }

    #[test]
    fn dxgi_and_wddm_gpu_backend_probes_cleanly() {
        let mut backend = init_best_gpu_backend();
        let (name, kind, _vram) = backend.identity();
        assert!(!name.is_empty(), "GPU name should not be empty");
        assert!(!kind.is_empty(), "GPU backend label should not be empty");
        let _sample = backend.sample();
        backend.shutdown();
    }

    #[test]
    fn wddm_fallback_enumerates_adapter_without_crashing() {
        if let Some(mut w) = init_wddm_gpu(None) {
            assert!(!w.gpu_name.is_empty());
            let sample = sample_wddm(&mut w);
            assert!(sample.available);
            w.shutdown();
        }
    }
}
