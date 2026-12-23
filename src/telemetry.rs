use crate::config::AppConfig;
use crate::system::{
    enumerate_processes, get_process_path, get_process_ram_mb, get_ram_gb, is_library_game_path,
};
use libloading::{Library, Symbol};
use serde::Serialize;
use std::collections::HashMap;
use std::ffi::{c_char, c_void, CStr};
use std::time::Instant;
use windows_sys::Win32::Foundation::{CloseHandle, FILETIME};
use windows_sys::Win32::System::Registry::{
    RegCloseKey, RegOpenKeyExW, RegQueryValueExW, HKEY, HKEY_LOCAL_MACHINE, KEY_READ,
};
use windows_sys::Win32::System::Threading::{
    GetProcessTimes, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION,
};

#[derive(Debug, Clone, Serialize)]
pub struct HardwareInfo {
    pub cpu_name: String,
    pub cpu_cores: usize,
    pub cpu_base_mhz: u32,
    pub gpu_name: String,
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

#[derive(Debug, Clone, Serialize)]
pub struct TelemetrySnapshot {
    pub timestamp_ms: u64,
    pub total_cpu_pct: f64,
    pub effective_cpu_mhz: u32,
    pub active_power_plan: String,
    pub active_cap_mhz: u32,
    pub gpu_available: bool,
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
    pub fps: Option<f32>,
    pub fps_1_low: Option<f32>,
    pub frametime_ms: Option<f32>,
    pub render_latency_ms: Option<f32>,
    pub input_latency_ms: Option<f32>,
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

struct PdhState {
    _lib: Library,
    query: PdhHandle,
    cpu_util: PdhHandle,
    cpu_perf: PdhHandle,
    collect: FnPdhCollectQueryData,
    get_val: FnPdhGetFormattedCounterValue,
    close: FnPdhCloseQuery,
}

// Opaque Win32 PDH & NVML handles are only ever accessed under Mutex serialization.
unsafe impl Send for PdhState {}
unsafe impl Send for NvmlState {}

struct CachedPid {
    exe: String,
    path: String,
    is_lib_game: bool,
    seen_gen: u64,
}

pub struct TelemetryMonitor {
    pub hw: HardwareInfo,
    pdh: Option<PdhState>,
    nvml: Option<NvmlState>,
    last_game_pid: Option<u32>,
    last_game_cpu_100ns: u64,
    last_game_sample: Instant,
    game_session_start: Option<Instant>,
    consecutive_throttle_ticks: u32,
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
        let nvml = init_nvml();
        let pdh = init_pdh();

        let (gpu_name, gpu_vram_mb) = match &nvml {
            Some(n) => (n.gpu_name.clone(), n.vram_total_mb),
            None => ("Integrated / Non-NVIDIA GPU".into(), 0),
        };

        let hw = HardwareInfo {
            cpu_name,
            cpu_cores,
            cpu_base_mhz,
            gpu_name,
            gpu_vram_mb,
            total_ram_gb,
            is_elevated: crate::system::is_elevated(),
        };

        Self {
            hw,
            pdh,
            nvml,
            last_game_pid: None,
            last_game_cpu_100ns: 0,
            last_game_sample: Instant::now(),
            game_session_start: None,
            consecutive_throttle_ticks: 0,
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

        // 3. GPU Telemetry via NVML
        let mut gpu_available = false;
        let mut gpu_temp_c = 0u32;
        let mut gpu_util_pct = 0u32;
        let mut gpu_clock_mhz = 0u32;
        let mut gpu_power_w = 0.0f64;
        let mut gpu_vram_used_mb = 0u32;

        if let Some(n) = &self.nvml {
            gpu_available = true;
            unsafe {
                if let Some(f) = n.get_temp {
                    let mut t = 0u32;
                    if f(n.device, 0, &mut t) == 0 {
                        gpu_temp_c = t;
                    }
                }
                if let Some(f) = n.get_util {
                    let mut u = NvmlUtilization { gpu: 0, memory: 0 };
                    if f(n.device, &mut u) == 0 {
                        gpu_util_pct = u.gpu;
                    }
                }
                if let Some(f) = n.get_clock {
                    let mut c = 0u32;
                    if f(n.device, 0, &mut c) == 0 {
                        gpu_clock_mhz = c;
                    }
                }
                if let Some(f) = n.get_power {
                    let mut pw = 0u32;
                    if f(n.device, &mut pw) == 0 {
                        gpu_power_w = pw as f64 / 1000.0;
                    }
                }
                if let Some(f) = n.get_mem {
                    let mut m = NvmlMemory { total: 0, free: 0, used: 0 };
                    if f(n.device, &mut m) == 0 {
                        gpu_vram_used_mb = (m.used / (1024 * 1024)) as u32;
                    }
                }
            }
        }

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
        let gpu_hot = gpu_available && gpu_temp_c >= gpu_hot_limit;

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
                fps: None,
                fps_1_low: None,
                frametime_ms: None,
                render_latency_ms: None,
                input_latency_ms: None,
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

        // Pass 1: Match against configured game profiles (zero OpenProcess calls)
        let mut found: Option<(u32, String, String, String, bool)> = None;
        for p in &procs {
            if let Some(prof) = cfg.match_profile(&p.exe) {
                *matched_profile_id = Some(prof.id.clone());
                found = Some((p.pid, prof.id.clone(), prof.name.clone(), p.exe.clone(), false));
                break;
            }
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
            if cur_gen % 8 == 0 {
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
        if let Some(n) = self.nvml.take() {
            unsafe { (n.shutdown)(); }
        }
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
