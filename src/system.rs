use libloading::Library;
use serde::Serialize;
use std::collections::{HashMap, HashSet};
use std::ffi::c_void;
use std::fs;
use std::os::windows::fs::MetadataExt;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant, SystemTime};
use windows_sys::Win32::Foundation::{
    CloseHandle, GetLastError, FILETIME, HANDLE, INVALID_HANDLE_VALUE, LUID, MAX_PATH,
};
use windows_sys::Win32::Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT;
use windows_sys::Win32::Security::{
    AdjustTokenPrivileges, GetTokenInformation, LookupPrivilegeValueW, TokenElevation,
    LUID_AND_ATTRIBUTES, SE_PRIVILEGE_ENABLED, TOKEN_ADJUST_PRIVILEGES, TOKEN_ELEVATION,
    TOKEN_PRIVILEGES, TOKEN_QUERY,
};
use windows_sys::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W, TH32CS_SNAPPROCESS,
};
use windows_sys::Win32::System::ProcessStatus::{
    EmptyWorkingSet, GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS,
};
use windows_sys::Win32::System::Registry::{
    RegCloseKey, RegCreateKeyExW, RegDeleteValueW, RegOpenKeyExW, RegSetValueExW, HKEY,
    HKEY_LOCAL_MACHINE, KEY_SET_VALUE, REG_DWORD, REG_OPTION_NON_VOLATILE,
};
use windows_sys::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
use windows_sys::Win32::System::Threading::{
    GetCurrentProcess, GetPriorityClass, GetProcessAffinityMask, GetProcessTimes, OpenProcess,
    OpenProcessToken, QueryFullProcessImageNameW, SetPriorityClass, SetProcessAffinityMask,
    SetProcessInformation, SetProcessWorkingSetSize, ABOVE_NORMAL_PRIORITY_CLASS,
    BELOW_NORMAL_PRIORITY_CLASS, CREATE_NO_WINDOW, HIGH_PRIORITY_CLASS, NORMAL_PRIORITY_CLASS,
    PROCESS_POWER_THROTTLING_CURRENT_VERSION, PROCESS_POWER_THROTTLING_EXECUTION_SPEED,
    PROCESS_POWER_THROTTLING_STATE, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SET_INFORMATION,
    PROCESS_SET_QUOTA, ProcessPowerThrottling,
};

/// Absolute never-touch anti-cheat & OS-critical processes
const PROTECTED_EXES: &[&str] = &[
    "system",
    "idle",
    "dwm.exe",
    "csrss.exe",
    "lsass.exe",
    "audiodg.exe",
    "vgc.exe",
    "vgtray.exe",
    "riotclientservices.exe",
    "riotclientux.exe",
    "riotclientuxrender.exe",
    "easyanticheat.exe",
    "easyanticheat_eos.exe",
    "beservice.exe",
    "bedaisy.exe",
    "faceitclient.exe",
    "openwincache-svc.exe",
    "nvdisplay.container.exe",
    "frameguard.exe",
];

/// Non-game helper executables inside game/launcher folders to ignore for auto-detect
const LAUNCHER_HELPER_EXES: &[&str] = &[
    "steam.exe",
    "steamwebhelper.exe",
    "steamservice.exe",
    "epicgameslauncher.exe",
    "epicwebhelper.exe",
    "eosoverlayrenderer-win64-shipping.exe",
    "riotclientservices.exe",
    "riotclientux.exe",
    "riotclientuxrender.exe",
    "riotclientcrashhandler.exe",
    "vgc.exe",
    "vgtray.exe",
    "crashpad_handler.exe",
    "unrealcefsubprocess.exe",
    "cefsharp.browsersubprocess.exe",
    "fivem.exe",
    "fivem_chromebrowser.exe",
    "fivem_rosservice.exe",
    "fivem_roslauncher.exe",
    "fivem_steamchild.exe",
    "launcher.exe",
    "updater.exe",
    "uninstall.exe",
    "unins000.exe",
    "redist.exe",
    "vcredist_x64.exe",
    "dxsetup.exe",
];

/// Folders that strongly indicate a real installed game executable
const GAME_LIBRARY_MARKERS: &[&str] = &[
    "\\steamapps\\common\\",
    "\\epic games\\",
    "\\riot games\\",
    "\\xboxgames\\",
    "\\gog games\\",
    "\\ubisoft\\ubisoft game launcher\\games\\",
    "\\ea games\\",
    "\\origin games\\",
    "\\battle.net\\",
];

#[derive(Debug, Clone, Serialize)]
pub struct RunningAppInfo {
    pub pid: u32,
    pub exe: String,
    pub path: String,
    pub ram_mb: f64,
    pub is_library_game: bool,
}

#[derive(Debug, Clone)]
pub struct ProcessSnapshotEntry {
    pub pid: u32,
    pub exe: String,
    pub path: String,
}

struct RestrainedProc {
    orig_priority: u32,
    eco_qos_applied: bool,
    io_lowered: bool,
    probalance_only: bool,
}

pub struct ProcessTamer {
    restrained: HashMap<u32, RestrainedProc>,
    prev_cpu_100ns: HashMap<u32, (u64, Instant)>,
    logical_cpus: f64,
}

impl ProcessTamer {
    pub fn new() -> Self {
        let cores = std::thread::available_parallelism()
            .map(|n| n.get())
            .unwrap_or(8) as f64;
        Self {
            restrained: HashMap::new(),
            prev_cpu_100ns: HashMap::new(),
            logical_cpus: cores.max(1.0),
        }
    }

    pub fn tamed_count(&self) -> usize {
        self.restrained.len()
    }

    pub fn tame_background_hogs(
        &mut self,
        hog_list: &[String],
        active_game_pid: Option<u32>,
        active_game_exe: Option<&str>,
        apply_eco_qos: bool,
    ) -> usize {
        let hogs: HashSet<String> = hog_list.iter().map(|s| s.to_ascii_lowercase()).collect();
        let protected: HashSet<&str> = PROTECTED_EXES.iter().copied().collect();
        let active_exe_lower = active_game_exe.map(|s| s.to_ascii_lowercase());

        let mut newly_tamed = 0usize;
        for proc in enumerate_processes(false) {
            if Some(proc.pid) == active_game_pid || proc.pid <= 4 {
                continue;
            }
            let lower = proc.exe.to_ascii_lowercase();
            if protected.contains(lower.as_str()) {
                continue;
            }
            if active_exe_lower.as_deref() == Some(lower.as_str()) {
                continue;
            }
            if !hogs.contains(&lower) || self.restrained.contains_key(&proc.pid) {
                continue;
            }

            if self.restrain_pid(proc.pid, apply_eco_qos, false) {
                newly_tamed += 1;
            }
        }
        newly_tamed
    }

    /// Process Lasso-style Dynamic ProBalance: detects ANY non-protected background process
    /// spiking CPU >= `threshold_pct` during gameplay and restrains it with BelowNormal + EcoQoS + Low I/O.
    pub fn probalance_sweep(
        &mut self,
        active_game_pid: Option<u32>,
        active_game_exe: Option<&str>,
        threshold_pct: u32,
        apply_eco_qos: bool,
    ) -> Vec<String> {
        let protected: HashSet<&str> = PROTECTED_EXES.iter().copied().collect();
        let active_exe_lower = active_game_exe.map(|s| s.to_ascii_lowercase());
        let my_pid = std::process::id();
        let now = Instant::now();
        let thresh = (threshold_pct.clamp(3, 50)) as f64;
        let mut newly_restrained_names = Vec::new();
        let mut seen_pids = HashSet::with_capacity(192);

        for proc in enumerate_processes(false) {
            let pid = proc.pid;
            if pid <= 4 || pid == my_pid || Some(pid) == active_game_pid {
                continue;
            }
            seen_pids.insert(pid);
            let lower = proc.exe.to_ascii_lowercase();
            if protected.contains(lower.as_str()) || active_exe_lower.as_deref() == Some(lower.as_str()) {
                continue;
            }
            let Some(cur_cpu) = read_pid_cpu_100ns(pid) else {
                continue;
            };
            if let Some(&(prev_cpu, prev_t)) = self.prev_cpu_100ns.get(&pid) {
                let dt = now.duration_since(prev_t).as_secs_f64();
                if dt >= 0.8 && cur_cpu >= prev_cpu {
                    let d_secs = (cur_cpu - prev_cpu) as f64 / 10_000_000.0;
                    let pct = (100.0 * d_secs / (dt * self.logical_cpus)).clamp(0.0, 100.0);
                    if pct >= thresh && !self.restrained.contains_key(&pid) {
                        if self.restrain_pid(pid, apply_eco_qos, true) {
                            newly_restrained_names.push(format!("{} ({:.0}%)", proc.exe, pct));
                        }
                    } else if pct < (thresh * 0.35) {
                        // Release ProBalance-only process once spike subsides
                        if self.restrained.get(&pid).map(|r| r.probalance_only).unwrap_or(false) {
                            if let Some(info) = self.restrained.remove(&pid) {
                                restore_pid_state(pid, &info);
                            }
                        }
                    }
                }
            }
            self.prev_cpu_100ns.insert(pid, (cur_cpu, now));
        }

        // Prune exited PIDs
        self.prev_cpu_100ns.retain(|pid, _| seen_pids.contains(pid));
        self.restrained.retain(|pid, _| seen_pids.contains(pid));
        newly_restrained_names
    }

    fn restrain_pid(&mut self, pid: u32, apply_eco_qos: bool, probalance_only: bool) -> bool {
        unsafe {
            let h = OpenProcess(
                PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_SET_INFORMATION,
                0,
                pid,
            );
            if h.is_null() {
                return false;
            }
            let orig = GetPriorityClass(h);
            let mut changed = false;
            if orig == NORMAL_PRIORITY_CLASS || orig == ABOVE_NORMAL_PRIORITY_CLASS {
                if SetPriorityClass(h, BELOW_NORMAL_PRIORITY_CLASS) != 0 {
                    changed = true;
                }
            }
            let eco_ok = if apply_eco_qos {
                set_process_eco_qos(h, true)
            } else {
                false
            };
            let io_ok = set_process_io_priority(h, 1); // IoPriorityLow = 1
            CloseHandle(h);

            if changed || eco_ok || io_ok {
                self.restrained.insert(
                    pid,
                    RestrainedProc {
                        orig_priority: if orig != 0 { orig } else { NORMAL_PRIORITY_CLASS },
                        eco_qos_applied: eco_ok,
                        io_lowered: io_ok,
                        probalance_only,
                    },
                );
                true
            } else {
                false
            }
        }
    }

    pub fn restore_all(&mut self) -> usize {
        self.prev_cpu_100ns.clear();
        let mut restored = 0usize;
        for (pid, info) in self.restrained.drain() {
            if restore_pid_state(pid, &info) {
                restored += 1;
            }
        }
        restored
    }
}

fn restore_pid_state(pid: u32, info: &RestrainedProc) -> bool {
    unsafe {
        let h = OpenProcess(PROCESS_SET_INFORMATION, 0, pid);
        if h.is_null() {
            return false;
        }
        let ok = SetPriorityClass(h, info.orig_priority) != 0;
        if info.eco_qos_applied {
            let _ = set_process_eco_qos(h, false);
        }
        if info.io_lowered {
            let _ = set_process_io_priority(h, 2); // IoPriorityNormal = 2
        }
        CloseHandle(h);
        ok
    }
}

/// CoreDirector-style Windows 11 EcoQoS (Efficiency Mode) — tells Windows Thread Director
/// to steer background processes onto E-cores and throttle background CPU power.
fn set_process_eco_qos(handle: HANDLE, enable: bool) -> bool {
    let state = PROCESS_POWER_THROTTLING_STATE {
        Version: PROCESS_POWER_THROTTLING_CURRENT_VERSION,
        ControlMask: PROCESS_POWER_THROTTLING_EXECUTION_SPEED,
        StateMask: if enable {
            PROCESS_POWER_THROTTLING_EXECUTION_SPEED
        } else {
            0
        },
    };
    unsafe {
        SetProcessInformation(
            handle,
            ProcessPowerThrottling,
            &state as *const _ as *const c_void,
            std::mem::size_of::<PROCESS_POWER_THROTTLING_STATE>() as u32,
        ) != 0
    }
}

/// Process Lasso-style I/O Priority control (1 = Low, 2 = Normal) via ntdll!NtSetInformationProcess.
fn set_process_io_priority(handle: HANDLE, prio: u32) -> bool {
    const PROCESS_IO_PRIORITY: i32 = 33;
    type FnNtSetInformationProcess =
        unsafe extern "system" fn(HANDLE, i32, *const c_void, u32) -> i32;
    unsafe {
        if let Ok(nt) = Library::new("ntdll.dll") {
            if let Ok(f) = nt.get::<FnNtSetInformationProcess>(b"NtSetInformationProcess\0") {
                return f(
                    handle,
                    PROCESS_IO_PRIORITY,
                    &prio as *const u32 as *const c_void,
                    std::mem::size_of::<u32>() as u32,
                ) == 0;
            }
        }
    }
    false
}

fn read_pid_cpu_100ns(pid: u32) -> Option<u64> {
    unsafe {
        let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if h.is_null() {
            return None;
        }
        let mut c: FILETIME = std::mem::zeroed();
        let mut e: FILETIME = std::mem::zeroed();
        let mut k: FILETIME = std::mem::zeroed();
        let mut u: FILETIME = std::mem::zeroed();
        let ok = GetProcessTimes(h, &mut c, &mut e, &mut k, &mut u);
        CloseHandle(h);
        if ok != 0 {
            let kt = ((k.dwHighDateTime as u64) << 32) | (k.dwLowDateTime as u64);
            let ut = ((u.dwHighDateTime as u64) << 32) | (u.dwLowDateTime as u64);
            Some(kt + ut)
        } else {
            None
        }
    }
}

/// Active game priority & P-Core affinity booster (Process Lasso + CoreDirector).
/// Automatically enforces HIGH_PRIORITY_CLASS against game self-demotion and handles anti-cheat cleanly.
pub struct GameBooster {
    boosted_pid: Option<u32>,
    protected_pid: Option<u32>,
    orig_priority: Option<u32>,
    orig_affinity: Option<usize>,
    pcore_mask: Option<usize>,
}

#[derive(Debug, Clone)]
pub enum BoostOutcome {
    Boosted { priority_high: bool, pcore_pinned: bool },
    ReEnforced,
    AntiCheatProtected,
    Skipped,
}

impl GameBooster {
    pub fn new() -> Self {
        Self {
            boosted_pid: None,
            protected_pid: None,
            orig_priority: None,
            orig_affinity: None,
            pcore_mask: detect_pcore_affinity_mask(),
        }
    }

    pub fn is_hybrid_cpu(&self) -> bool {
        self.pcore_mask.is_some()
    }

    /// Boosts a newly detected game PID, or continuously enforces HIGH priority (Process Lasso style)
    /// if the game engine resets its own priority back to Normal while running.
    pub fn boost_game(&mut self, pid: u32, high_priority: bool, pin_pcores: bool) -> BoostOutcome {
        if !high_priority && !pin_pcores {
            return BoostOutcome::Skipped;
        }
        // Never spam OpenProcess on a kernel anti-cheat protected PID we already probed
        if self.protected_pid == Some(pid) {
            return BoostOutcome::Skipped;
        }

        // Already boosted this PID: silently re-enforce HIGH priority if game self-demoted
        if self.boosted_pid == Some(pid) {
            if high_priority {
                unsafe {
                    let h = OpenProcess(
                        PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_SET_INFORMATION,
                        0,
                        pid,
                    );
                    if !h.is_null() {
                        let cur = GetPriorityClass(h);
                        let reapplied = cur != 0
                            && cur != HIGH_PRIORITY_CLASS
                            && SetPriorityClass(h, HIGH_PRIORITY_CLASS) != 0;
                        CloseHandle(h);
                        if reapplied {
                            return BoostOutcome::ReEnforced;
                        }
                    }
                }
            }
            return BoostOutcome::Skipped;
        }

        self.restore();

        unsafe {
            let h = OpenProcess(
                PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_SET_INFORMATION,
                0,
                pid,
            );
            if h.is_null() {
                self.protected_pid = Some(pid);
                return BoostOutcome::AntiCheatProtected;
            }

            let mut prio_ok = false;
            if high_priority {
                let orig = GetPriorityClass(h);
                if orig != 0 && orig != HIGH_PRIORITY_CLASS {
                    if SetPriorityClass(h, HIGH_PRIORITY_CLASS) != 0 {
                        self.orig_priority = Some(orig);
                        prio_ok = true;
                    }
                } else if orig == HIGH_PRIORITY_CLASS {
                    prio_ok = true;
                }
            }

            let mut pin_ok = false;
            if pin_pcores {
                if let Some(pmask) = self.pcore_mask {
                    let mut proc_mask: usize = 0;
                    let mut sys_mask: usize = 0;
                    if GetProcessAffinityMask(h, &mut proc_mask, &mut sys_mask) != 0 {
                        let target = pmask & sys_mask;
                        if target != 0 && target != proc_mask {
                            if SetProcessAffinityMask(h, target) != 0 {
                                self.orig_affinity = Some(proc_mask);
                                pin_ok = true;
                            }
                        }
                    }
                }
            }

            CloseHandle(h);
            if prio_ok || pin_ok {
                self.boosted_pid = Some(pid);
                self.protected_pid = None;
                BoostOutcome::Boosted {
                    priority_high: prio_ok,
                    pcore_pinned: pin_ok,
                }
            } else {
                self.protected_pid = Some(pid);
                BoostOutcome::AntiCheatProtected
            }
        }
    }

    pub fn restore(&mut self) {
        self.protected_pid = None;
        let Some(pid) = self.boosted_pid.take() else {
            return;
        };
        let orig_p = self.orig_priority.take();
        let orig_a = self.orig_affinity.take();
        unsafe {
            let h = OpenProcess(PROCESS_SET_INFORMATION, 0, pid);
            if !h.is_null() {
                if let Some(p) = orig_p {
                    let _ = SetPriorityClass(h, p);
                }
                if let Some(a) = orig_a {
                    let _ = SetProcessAffinityMask(h, a);
                }
                CloseHandle(h);
            }
        }
    }
}

/// Detects Intel/AMD hybrid P-Core affinity bitmask via `GetSystemCpuSetInformation`.
/// Returns `Some(mask)` ONLY on heterogeneous CPUs that have multiple EfficiencyClass tiers.
fn detect_pcore_affinity_mask() -> Option<usize> {
    #[repr(C)]
    struct CpuSetInfo {
        size: u32,
        info_type: u32,
        id: u32,
        group: u16,
        logical_processor_index: u8,
        core_index: u8,
        last_level_cache_index: u8,
        numa_node_index: u8,
        efficiency_class: u8,
        flags: u8,
        reserved: u32,
        allocation_tag: u64,
    }
    type FnGetSysCpuSetInfo =
        unsafe extern "system" fn(*mut c_void, u32, *mut u32, HANDLE, u32) -> i32;

    unsafe {
        let k32 = Library::new("kernel32.dll").ok()?;
        let f = k32.get::<FnGetSysCpuSetInfo>(b"GetSystemCpuSetInformation\0").ok()?;
        let mut needed = 0u32;
        let _ = f(std::ptr::null_mut(), 0, &mut needed, std::ptr::null_mut(), 0);
        if needed == 0 || needed > 65536 {
            return None;
        }
        let mut buf = vec![0u8; needed as usize];
        if f(
            buf.as_mut_ptr() as *mut c_void,
            needed,
            &mut needed,
            std::ptr::null_mut(),
            0,
        ) == 0
        {
            return None;
        }

        let mut max_eff = 0u8;
        let mut min_eff = u8::MAX;
        let mut entries: Vec<(u8, u8)> = Vec::new();
        let mut off = 0usize;
        while off + std::mem::size_of::<CpuSetInfo>() <= needed as usize {
            let item = &*(buf.as_ptr().add(off) as *const CpuSetInfo);
            if item.size == 0 {
                break;
            }
            if item.info_type == 0 && item.group == 0 && (item.logical_processor_index as usize) < usize::BITS as usize {
                max_eff = max_eff.max(item.efficiency_class);
                min_eff = min_eff.min(item.efficiency_class);
                entries.push((item.logical_processor_index, item.efficiency_class));
            }
            off += item.size as usize;
        }
        if max_eff > min_eff {
            let mut mask = 0usize;
            for (lp, eff) in entries {
                if eff == max_eff {
                    mask |= 1usize << (lp as usize);
                }
            }
            if mask != 0 {
                return Some(mask);
            }
        }
    }
    None
}

/// Official Windows IFEO High-Priority registry profile (Process Lasso method for anti-cheat protected exes).
/// Writes or removes `HKLM\...\Image File Execution Options\<exe>\PerfOptions\CpuPriorityClass = 3`.
pub fn set_ifeo_high_priority_for_exes(exes: &[String], enable: bool) -> (usize, usize) {
    if !is_elevated() {
        return (0, 0);
    }
    let mut ok_cnt = 0usize;
    let mut skip_cnt = 0usize;
    for exe in exes {
        if exe.contains('*') || !exe.to_ascii_lowercase().ends_with(".exe") {
            skip_cnt += 1;
            continue;
        }
        let subkey = format!(
            "SOFTWARE\\Microsoft\\Windows NT\\CurrentVersion\\Image File Execution Options\\{exe}\\PerfOptions\0"
        );
        let sub_w: Vec<u16> = subkey.encode_utf16().collect();
        let val_w: Vec<u16> = "CpuPriorityClass\0".encode_utf16().collect();
        unsafe {
            let mut hkey: HKEY = std::ptr::null_mut();
            if enable {
                let mut disp = 0u32;
                if RegCreateKeyExW(
                    HKEY_LOCAL_MACHINE,
                    sub_w.as_ptr(),
                    0,
                    std::ptr::null(),
                    REG_OPTION_NON_VOLATILE,
                    KEY_SET_VALUE,
                    std::ptr::null(),
                    &mut hkey,
                    &mut disp,
                ) == 0
                {
                    let high_prio: u32 = 3; // High priority
                    if RegSetValueExW(
                        hkey,
                        val_w.as_ptr(),
                        0,
                        REG_DWORD,
                        &high_prio as *const u32 as *const u8,
                        4,
                    ) == 0
                    {
                        ok_cnt += 1;
                    }
                    RegCloseKey(hkey);
                }
            } else if RegOpenKeyExW(HKEY_LOCAL_MACHINE, sub_w.as_ptr(), 0, KEY_SET_VALUE, &mut hkey) == 0 {
                let _ = RegDeleteValueW(hkey, val_w.as_ptr());
                RegCloseKey(hkey);
                ok_cnt += 1;
            }
        }
    }
    (ok_cnt, skip_cnt)
}

pub fn enumerate_processes(resolve_paths: bool) -> Vec<ProcessSnapshotEntry> {
    let mut out = Vec::with_capacity(256);
    unsafe {
        let snap = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
        if snap == INVALID_HANDLE_VALUE || snap.is_null() {
            return out;
        }
        let mut entry: PROCESSENTRY32W = std::mem::zeroed();
        entry.dwSize = std::mem::size_of::<PROCESSENTRY32W>() as u32;

        if Process32FirstW(snap, &mut entry) != 0 {
            loop {
                let len = entry
                    .szExeFile
                    .iter()
                    .position(|&c| c == 0)
                    .unwrap_or(entry.szExeFile.len());
                let exe = String::from_utf16_lossy(&entry.szExeFile[..len]);
                let path = if resolve_paths && entry.th32ProcessID > 4 {
                    get_process_path(entry.th32ProcessID).unwrap_or_default()
                } else {
                    String::new()
                };
                out.push(ProcessSnapshotEntry {
                    pid: entry.th32ProcessID,
                    exe,
                    path,
                });
                if Process32NextW(snap, &mut entry) == 0 {
                    break;
                }
            }
        }
        CloseHandle(snap);
    }
    out
}

pub fn get_process_path(pid: u32) -> Option<String> {
    unsafe {
        let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if h.is_null() {
            return None;
        }
        let mut buf = [0u16; MAX_PATH as usize * 2];
        let mut len = buf.len() as u32;
        let ok = QueryFullProcessImageNameW(h, 0, buf.as_mut_ptr(), &mut len);
        CloseHandle(h);
        if ok != 0 && len > 0 {
            Some(String::from_utf16_lossy(&buf[..len as usize]))
        } else {
            None
        }
    }
}

pub fn get_process_ram_mb(pid: u32) -> f64 {
    unsafe {
        let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if h.is_null() {
            return 0.0;
        }
        let mut pmc: PROCESS_MEMORY_COUNTERS = std::mem::zeroed();
        pmc.cb = std::mem::size_of::<PROCESS_MEMORY_COUNTERS>() as u32;
        let ok = GetProcessMemoryInfo(h, &mut pmc, pmc.cb);
        CloseHandle(h);
        if ok != 0 {
            pmc.WorkingSetSize as f64 / (1024.0 * 1024.0)
        } else {
            0.0
        }
    }
}

pub fn is_library_game_path(exe: &str, full_path: &str) -> bool {
    if full_path.is_empty() {
        return false;
    }
    let exe_l = exe.to_ascii_lowercase();
    if PROTECTED_EXES.contains(&exe_l.as_str()) || LAUNCHER_HELPER_EXES.contains(&exe_l.as_str()) {
        return false;
    }
    if exe_l.contains("crash") || exe_l.contains("setup") || exe_l.contains("unins") || exe_l.contains("helper") {
        return false;
    }
    let path_l = full_path.to_ascii_lowercase();
    GAME_LIBRARY_MARKERS.iter().any(|m| path_l.contains(m))
}

/// Returns clean deduplicated list of user-facing running processes for the "Add Game" picker.
pub fn list_pickable_processes() -> Vec<RunningAppInfo> {
    let mut by_exe: HashMap<String, RunningAppInfo> = HashMap::new();
    let protected: HashSet<&str> = PROTECTED_EXES.iter().copied().collect();

    for p in enumerate_processes(true) {
        if p.pid <= 4 || p.path.is_empty() {
            continue;
        }
        let path_l = p.path.to_ascii_lowercase();
        let exe_l = p.exe.to_ascii_lowercase();
        if path_l.starts_with("c:\\windows\\") || protected.contains(exe_l.as_str()) {
            continue;
        }
        let ram_mb = get_process_ram_mb(p.pid);
        if ram_mb < 18.0 {
            continue;
        }
        let is_lib = is_library_game_path(&p.exe, &p.path);
        by_exe
            .entry(exe_l)
            .and_modify(|existing| {
                if ram_mb > existing.ram_mb {
                    existing.ram_mb = ram_mb;
                    existing.pid = p.pid;
                }
            })
            .or_insert(RunningAppInfo {
                pid: p.pid,
                exe: p.exe,
                path: p.path,
                ram_mb,
                is_library_game: is_lib,
            });
    }

    let mut list: Vec<RunningAppInfo> = by_exe.into_values().collect();
    list.sort_by(|a, b| {
        b.is_library_game
            .cmp(&a.is_library_game)
            .then_with(|| b.ram_mb.partial_cmp(&a.ram_mb).unwrap_or(std::cmp::Ordering::Equal))
    });
    list
}

pub fn is_elevated() -> bool {
    unsafe {
        let mut token: HANDLE = std::ptr::null_mut();
        if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) == 0 {
            return false;
        }
        let mut elev = TOKEN_ELEVATION { TokenIsElevated: 0 };
        let mut ret_len = 0u32;
        let ok = GetTokenInformation(
            token,
            TokenElevation,
            &mut elev as *mut _ as *mut c_void,
            std::mem::size_of::<TOKEN_ELEVATION>() as u32,
            &mut ret_len,
        );
        CloseHandle(token);
        ok != 0 && elev.TokenIsElevated != 0
    }
}

pub fn get_ram_gb() -> (f64, f64) {
    unsafe {
        let mut st: MEMORYSTATUSEX = std::mem::zeroed();
        st.dwLength = std::mem::size_of::<MEMORYSTATUSEX>() as u32;
        if GlobalMemoryStatusEx(&mut st) != 0 {
            return (
                st.ullAvailPhys as f64 / 1073741824.0,
                st.ullTotalPhys as f64 / 1073741824.0,
            );
        }
    }
    (0.0, 16.0)
}

fn enable_privilege(name: &str) -> bool {
    unsafe {
        let mut token: HANDLE = std::ptr::null_mut();
        if OpenProcessToken(GetCurrentProcess(), TOKEN_ADJUST_PRIVILEGES | TOKEN_QUERY, &mut token) == 0 {
            return false;
        }
        let wide: Vec<u16> = name.encode_utf16().chain(std::iter::once(0)).collect();
        let mut luid = LUID { LowPart: 0, HighPart: 0 };
        let ok_lookup = LookupPrivilegeValueW(std::ptr::null(), wide.as_ptr(), &mut luid);
        if ok_lookup == 0 {
            CloseHandle(token);
            return false;
        }
        let tp = TOKEN_PRIVILEGES {
            PrivilegeCount: 1,
            Privileges: [LUID_AND_ATTRIBUTES {
                Luid: luid,
                Attributes: SE_PRIVILEGE_ENABLED,
            }],
        };
        let ok_adj = AdjustTokenPrivileges(token, 0, &tp, 0, std::ptr::null_mut(), std::ptr::null_mut());
        let err = GetLastError();
        CloseHandle(token);
        ok_adj != 0 && err == 0
    }
}

/// Safely purges Windows Standby Memory List (when elevated) and trims ONLY background hog working sets.
/// Never touches any game or anti-cheat process.
pub fn purge_standby_memory(hog_list: &[String], active_game_pid: Option<u32>) -> (bool, String) {
    let (before_gb, _) = get_ram_gb();
    let mut standby_purged = false;

    if is_elevated() && enable_privilege("SeProfileSingleProcessPrivilege") {
        unsafe {
            if let Ok(ntdll) = Library::new("ntdll.dll") {
                type FnNtSetSysInfo = unsafe extern "system" fn(i32, *mut c_void, u32) -> i32;
                if let Ok(f) = ntdll.get::<FnNtSetSysInfo>(b"NtSetSystemInformation\0") {
                    const SYSTEM_MEMORY_LIST_INFORMATION: i32 = 80;
                    let mut cmd: i32 = 4; // MemoryPurgeStandbyList
                    if f(
                        SYSTEM_MEMORY_LIST_INFORMATION,
                        &mut cmd as *mut _ as *mut c_void,
                        std::mem::size_of::<i32>() as u32,
                    ) == 0
                    {
                        standby_purged = true;
                    }
                }
            }
        }
    }

    let hogs: HashSet<String> = hog_list.iter().map(|s| s.to_ascii_lowercase()).collect();
    let protected: HashSet<&str> = PROTECTED_EXES.iter().copied().collect();
    let mut trimmed = 0usize;

    for p in enumerate_processes(false) {
        if Some(p.pid) == active_game_pid {
            continue;
        }
        let lower = p.exe.to_ascii_lowercase();
        if protected.contains(lower.as_str()) || !hogs.contains(&lower) {
            continue;
        }
        unsafe {
            let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_SET_QUOTA, 0, p.pid);
            if !h.is_null() {
                if EmptyWorkingSet(h) != 0 {
                    trimmed += 1;
                }
                CloseHandle(h);
            }
        }
    }

    let (after_gb, _) = get_ram_gb();
    let delta_mb = ((after_gb - before_gb) * 1024.0).max(0.0);
    if standby_purged {
        (
            true,
            format!("Standby RAM purged (+{delta_mb:.0} MB free, trimmed {trimmed} bg apps)"),
        )
    } else {
        (
            trimmed > 0,
            format!("Trimmed {trimmed} bg apps (+{delta_mb:.0} MB; run as Admin to also purge Standby RAM)"),
        )
    }
}

const TASK_NAME: &str = "FrameGuard_AutoStart";

pub fn is_autostart_enabled() -> bool {
    Command::new("schtasks")
        .args(["/Query", "/TN", TASK_NAME])
        .creation_flags(CREATE_NO_WINDOW)
        .output()
        .map(|o| o.status.success())
        .unwrap_or(false)
}

pub fn set_autostart(enable: bool) -> (bool, String) {
    let exe = match std::env::current_exe() {
        Ok(p) => p.to_string_lossy().to_string(),
        Err(e) => return (false, e.to_string()),
    };
    let args: Vec<String> = if enable {
        vec![
            "/Create".into(),
            "/TN".into(),
            TASK_NAME.into(),
            "/TR".into(),
            format!("\"{exe}\" --minimized"),
            "/SC".into(),
            "ONLOGON".into(),
            "/RL".into(),
            "HIGHEST".into(),
            "/F".into(),
        ]
    } else {
        vec!["/Delete".into(), "/TN".into(), TASK_NAME.into(), "/F".into()]
    };

    match Command::new("schtasks")
        .args(&args)
        .creation_flags(CREATE_NO_WINDOW)
        .output()
    {
        Ok(o) if o.status.success() => (
            true,
            if enable {
                "Auto-start with Windows enabled (Tray, Admin, zero UAC)".into()
            } else {
                "Auto-start with Windows disabled".into()
            },
        ),
        Ok(o) => {
            let err = String::from_utf8_lossy(&o.stderr).trim().to_string();
            (false, if err.is_empty() { "Run as Administrator once to enable Auto-Start".into() } else { err })
        }
        Err(e) => (false, e.to_string()),
    }
}

#[derive(Debug, Clone, Default)]
pub struct TempCleanReport {
    pub files_deleted: usize,
    pub dirs_deleted: usize,
    pub bytes_freed: u64,
    pub skipped: usize,
}

impl TempCleanReport {
    pub fn summary(&self) -> String {
        let mb = self.bytes_freed as f64 / (1024.0 * 1024.0);
        if self.files_deleted == 0 && self.dirs_deleted == 0 {
            format!("Temp clean: already clean ({} in-use skipped)", self.skipped)
        } else {
            format!(
                "Temp clean: removed {} files ({:.1} MB freed, {} skipped)",
                self.files_deleted, mb, self.skipped
            )
        }
    }
}

/// Safely cleans both user `%TEMP%` and system `C:\Windows\Temp`.
/// Never follows symlinks/junctions, skips locked files and files modified in the last 15s.
pub fn clean_temp_directories() -> TempCleanReport {
    let mut report = TempCleanReport::default();
    let mut targets: Vec<PathBuf> = Vec::with_capacity(2);
    let mut seen: HashSet<String> = HashSet::new();

    let user_temp = std::env::temp_dir();
    let user_key = user_temp.to_string_lossy().to_ascii_lowercase();
    if seen.insert(user_key) {
        targets.push(user_temp);
    }

    let sys_root = std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".to_string());
    let sys_temp = PathBuf::from(sys_root).join("Temp");
    let sys_key = sys_temp.to_string_lossy().to_ascii_lowercase();
    if seen.insert(sys_key) {
        targets.push(sys_temp);
    }

    let cutoff = SystemTime::now()
        .checked_sub(Duration::from_secs(15))
        .unwrap_or(SystemTime::UNIX_EPOCH);

    for root in targets {
        if root.is_dir() {
            clean_dir_contents(&root, cutoff, 0, &mut report);
        }
    }
    report
}

fn clean_dir_contents(dir: &Path, cutoff: SystemTime, depth: u8, report: &mut TempCleanReport) {
    if depth > 12 {
        return;
    }
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let Ok(meta) = fs::symlink_metadata(&path) else {
            report.skipped += 1;
            continue;
        };

        // Never follow symlinks or NTFS junctions/reparse points
        let is_reparse = (meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT) != 0;
        if meta.file_type().is_symlink() || is_reparse {
            report.skipped += 1;
            continue;
        }

        if meta.is_dir() {
            clean_dir_contents(&path, cutoff, depth + 1, report);
            if fs::remove_dir(&path).is_ok() {
                report.dirs_deleted += 1;
            }
        } else {
            // Skip files modified in the last 15 seconds (e.g. launching game unpack)
            if let Ok(mtime) = meta.modified() {
                if mtime > cutoff {
                    report.skipped += 1;
                    continue;
                }
            }
            let size = meta.len();
            if fs::remove_file(&path).is_ok() {
                report.files_deleted += 1;
                report.bytes_freed = report.bytes_freed.saturating_add(size);
            } else {
                report.skipped += 1;
            }
        }
    }
}

/// Gently trims unused pages from our own process working set (e.g., when hiding to tray).
pub fn trim_current_working_set() {
    unsafe {
        let cur = GetCurrentProcess();
        let _ = SetProcessWorkingSetSize(cur, usize::MAX, usize::MAX);
        let _ = EmptyWorkingSet(cur);
    }
}
