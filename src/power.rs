use libloading::{Library, Symbol};
use std::ffi::c_void;
use std::os::windows::process::CommandExt;
use std::process::Command;
use windows_sys::core::GUID;
use windows_sys::Win32::Foundation::LocalFree;
use windows_sys::Win32::System::Threading::{
    GetCurrentProcess, ProcessPowerThrottling, SetProcessInformation, CREATE_NO_WINDOW,
    PROCESS_POWER_THROTTLING_CURRENT_VERSION, PROCESS_POWER_THROTTLING_STATE,
};

/// Standard Windows Balanced power scheme GUID (fallback if previous plan was lost across reboot).
const SCHEME_BALANCED: GUID = GUID {
    data1: 0x381b4222,
    data2: 0xf694,
    data3: 0x41f0,
    data4: [0x96, 0x85, 0xff, 0x5b, 0xb2, 0x60, 0xdf, 0x2e],
};

/// Windows 11 22H2+ ProcessPowerThrottling flag controlling whether a minimized/background
/// process's timer resolution requests are ignored by the OS scheduler.
const PROCESS_POWER_THROTTLING_IGNORE_TIMER_RESOLUTION: u32 = 0x4;

const SUB_PROCESSOR: GUID = GUID {
    data1: 0x54533251,
    data2: 0x82be,
    data3: 0x4824,
    data4: [0x96, 0xc1, 0x47, 0xb6, 0x0b, 0x74, 0x0d, 0x00],
};

const SETTING_MAX_FREQ: GUID = GUID {
    data1: 0x75b0ae3f,
    data2: 0xbce0,
    data3: 0x45a7,
    data4: [0x8c, 0x89, 0xc9, 0x61, 0x1c, 0x25, 0xe1, 0x00],
};

// Windows Processor Power & Hybrid Core Scheduling GUIDs
const SETTING_CPMINCORES: GUID = GUID {
    data1: 0x0cc5b647,
    data2: 0xc1df,
    data3: 0x4637,
    data4: [0x89, 0x1a, 0xde, 0xc3, 0x5c, 0x31, 0x85, 0x83],
};
const SETTING_CPMINCORES1: GUID = GUID {
    data1: 0x0cc5b647,
    data2: 0xc1df,
    data3: 0x4637,
    data4: [0x89, 0x1a, 0xde, 0xc3, 0x5c, 0x31, 0x85, 0x84],
};
const SETTING_CPMAXCORES: GUID = GUID {
    data1: 0xea062031,
    data2: 0x0e34,
    data3: 0x4ff1,
    data4: [0x9b, 0x6d, 0xeb, 0x10, 0x59, 0x33, 0x40, 0x28],
};
const SETTING_HETEROPOLICY: GUID = GUID {
    data1: 0x7f2f5cfa,
    data2: 0xf10c,
    data3: 0x4823,
    data4: [0xb5, 0xe1, 0xe9, 0x3a, 0xe8, 0x5f, 0x46, 0xb5],
};
const SETTING_SCHEDPOLICY: GUID = GUID {
    data1: 0x93b8b6dc,
    data2: 0x0698,
    data3: 0x4d1c,
    data4: [0x9e, 0xe4, 0x06, 0x44, 0xe9, 0x00, 0xc8, 0x5d],
};
const SETTING_SHORTVSLONG: GUID = GUID {
    data1: 0xbae08b81,
    data2: 0x2d5e,
    data3: 0x4688,
    data4: [0xad, 0x6a, 0x13, 0x24, 0x33, 0x56, 0x65, 0x44],
};
const SETTING_PERFEPP: GUID = GUID {
    data1: 0x36687f9e,
    data2: 0xe3a5,
    data3: 0x4dbf,
    data4: [0xb1, 0xdc, 0x15, 0xeb, 0x38, 0x1c, 0x68, 0x63],
};
const SETTING_PROCTHROTTLEMIN: GUID = GUID {
    data1: 0x893dee8e,
    data2: 0x2bef,
    data3: 0x41e0,
    data4: [0x89, 0xc6, 0xb5, 0x5d, 0x09, 0x29, 0x96, 0x4c],
};
const SETTING_PERFBOOSTMODE: GUID = GUID {
    data1: 0xbe337238,
    data2: 0x0d82,
    data3: 0x4146,
    data4: [0xa9, 0x60, 0x4f, 0x37, 0x49, 0xd4, 0x70, 0xc7],
};

type FnPowerGetActiveScheme = unsafe extern "system" fn(*mut c_void, *mut *mut GUID) -> u32;
type FnPowerSetActiveScheme = unsafe extern "system" fn(*mut c_void, *const GUID) -> u32;
type FnPowerReadACValueIndex =
    unsafe extern "system" fn(*mut c_void, *const GUID, *const GUID, *const GUID, *mut u32) -> u32;
type FnPowerWriteACValueIndex =
    unsafe extern "system" fn(*mut c_void, *const GUID, *const GUID, *const GUID, u32) -> u32;
type FnPowerWriteDCValueIndex =
    unsafe extern "system" fn(*mut c_void, *const GUID, *const GUID, *const GUID, u32) -> u32;
type FnPowerReadFriendlyName =
    unsafe extern "system" fn(*mut c_void, *const GUID, *const GUID, *const GUID, *mut u8, *mut u32) -> u32;
type FnNtSetTimerResolution = unsafe extern "system" fn(u32, u8, *mut u32) -> i32;

pub struct PowerManager {
    _lib: Option<Library>,
    _ntdll: Option<Library>,
    get_active: Option<FnPowerGetActiveScheme>,
    set_active: Option<FnPowerSetActiveScheme>,
    read_ac: Option<FnPowerReadACValueIndex>,
    write_ac: Option<FnPowerWriteACValueIndex>,
    write_dc: Option<FnPowerWriteDCValueIndex>,
    read_name: Option<FnPowerReadFriendlyName>,
    nt_set_timer_res: Option<FnNtSetTimerResolution>,
    timer_boosted: bool,
    pub gaming_plan_guid: Option<GUID>,
    pub gaming_plan_name: String,
    previous_plan_guid: Option<GUID>,
    cached_plan_guid: Option<GUID>,
    cached_plan_name: String,
}

impl PowerManager {
    pub fn new() -> Self {
        let mut mgr = Self {
            _lib: None,
            _ntdll: None,
            get_active: None,
            set_active: None,
            read_ac: None,
            write_ac: None,
            write_dc: None,
            read_name: None,
            nt_set_timer_res: None,
            timer_boosted: false,
            gaming_plan_guid: None,
            gaming_plan_name: String::new(),
            previous_plan_guid: None,
            cached_plan_guid: None,
            cached_plan_name: String::new(),
        };

        unsafe {
            if let Ok(lib) = Library::new("powrprof.dll") {
                let g: Option<Symbol<FnPowerGetActiveScheme>> = lib.get(b"PowerGetActiveScheme\0").ok();
                let s: Option<Symbol<FnPowerSetActiveScheme>> = lib.get(b"PowerSetActiveScheme\0").ok();
                let r: Option<Symbol<FnPowerReadACValueIndex>> = lib.get(b"PowerReadACValueIndex\0").ok();
                let w: Option<Symbol<FnPowerWriteACValueIndex>> = lib.get(b"PowerWriteACValueIndex\0").ok();
                let wd: Option<Symbol<FnPowerWriteDCValueIndex>> = lib.get(b"PowerWriteDCValueIndex\0").ok();
                let n: Option<Symbol<FnPowerReadFriendlyName>> = lib.get(b"PowerReadFriendlyName\0").ok();
                mgr.get_active = g.map(|f| *f);
                mgr.set_active = s.map(|f| *f);
                mgr.read_ac = r.map(|f| *f);
                mgr.write_ac = w.map(|f| *f);
                mgr.write_dc = wd.map(|f| *f);
                mgr.read_name = n.map(|f| *f);
                mgr._lib = Some(lib);
            }
            if let Ok(nt) = Library::new("ntdll.dll") {
                let t: Option<Symbol<FnNtSetTimerResolution>> = nt.get(b"NtSetTimerResolution\0").ok();
                mgr.nt_set_timer_res = t.map(|f| *f);
                mgr._ntdll = Some(nt);
            }
        }

        mgr.ensure_gaming_plan();
        mgr
    }

    /// OS-level hybrid processor, sustained turbo & core-unparking tuning:
    /// Unparks all P/E cores (AC & DC), sets Aggressive turbo + EPP=0 + Min State 100% on AC
    /// so CPU clocks hold steady up to the user's thermal MHz ceiling without mid-frame dipping,
    /// and directs foreground/short threads to Performant cores.
    pub fn apply_core_unpark_and_pcore_scheduling(&self, guid: &GUID) {
        let settings: [(&GUID, u32, u32); 9] = [
            // (setting, ac_val, dc_val)
            (&SETTING_CPMINCORES, 100, 100),     // Unpark 100% P-cores
            (&SETTING_CPMINCORES1, 100, 100),    // Unpark 100% E-cores
            (&SETTING_CPMAXCORES, 100, 100),     // Allow all cores
            (&SETTING_HETEROPOLICY, 4, 4),       // Prefer performant processors
            (&SETTING_SCHEDPOLICY, 2, 2),        // Performant cores for foreground/gaming threads
            (&SETTING_SHORTVSLONG, 2, 2),        // Performant cores for short burst threads
            (&SETTING_PERFEPP, 0, 20),           // EPP 0 on AC (max responsiveness), 20 on battery
            (&SETTING_PROCTHROTTLEMIN, 100, 5),  // Hold full clock on AC during play (no P-state dip)
            (&SETTING_PERFBOOSTMODE, 2, 4),      // Aggressive boost on AC (capped cleanly by PROCFREQMAX)
        ];
        unsafe {
            for (setting, ac_val, dc_val) in settings {
                if let Some(f) = self.write_ac {
                    let _ = f(std::ptr::null_mut(), guid, &SUB_PROCESSOR, setting, ac_val);
                }
                if let Some(f) = self.write_dc {
                    let _ = f(std::ptr::null_mut(), guid, &SUB_PROCESSOR, setting, dc_val);
                }
            }
        }
    }

    /// Boosts Windows system timer resolution to 0.5ms (5000 x 100ns) during gameplay,
    /// reducing frame-pacing jitter and input/sleep latency. Cleanly restored on exit.
    /// Explicitly disables Win11 IGNORE_TIMER_RESOLUTION throttling so tray-minimized
    /// FrameGuardia keeps its 0.5ms timer boost active while you play.
    pub fn set_timer_resolution_boost(&mut self, enable: bool) -> Option<String> {
        let f = self.nt_set_timer_res?;
        if enable && !self.timer_boosted {
            configure_win11_timer_throttling(false);
            let mut cur = 0u32;
            let status = unsafe { f(5000, 1, &mut cur) };
            if status == 0 {
                self.timer_boosted = true;
                return Some(format!(
                    "Timer resolution boosted → {:.2} ms",
                    cur as f64 / 10_000.0
                ));
            }
        } else if !enable && self.timer_boosted {
            let mut cur = 0u32;
            unsafe {
                let _ = f(5000, 0, &mut cur);
            }
            self.timer_boosted = false;
            return Some("Timer resolution restored to Windows default".into());
        }
        None
    }

    /// Finds an existing "FrameGuardia Cool & Steady" plan, or creates one.
    pub fn ensure_gaming_plan(&mut self) {
        if let Some((guid, name)) = find_plan_matching(&["FrameGuardia Cool & Steady"]) {
            self.gaming_plan_guid = Some(guid);
            self.gaming_plan_name = name;
            return;
        }

        // Duplicate currently active scheme and tune it for steady thermal gaming
        if let Some(active) = self.get_active_scheme() {
            let active_str = guid_to_string(&active);
            if let Ok(out) = Command::new("powercfg")
                .args(["/duplicatescheme", &active_str])
                .creation_flags(CREATE_NO_WINDOW)
                .output()
            {
                let stdout = String::from_utf8_lossy(&out.stdout);
                if let Some(new_guid_str) = extract_guid(&stdout) {
                    if let Some(new_guid) = parse_guid(&new_guid_str) {
                        let _ = Command::new("powercfg")
                            .args([
                                "/changename",
                                &new_guid_str,
                                "FrameGuardia Cool & Steady",
                                "Unparked cores, active cooling, and tunable MHz ceiling for multi-match gaming",
                            ])
                            .creation_flags(CREATE_NO_WINDOW)
                            .output();

                        let tweaks: &[(&str, &str, &str)] = &[
                            ("SUB_PROCESSOR", "0cc5b647-c1df-4637-891a-dec35c318583", "100"), // Unpark min cores
                            ("SUB_PROCESSOR", "ea062031-0e34-4ff1-9b6d-eb1059334028", "100"), // Unpark max cores
                            ("SUB_PROCESSOR", "893dee8e-2bef-41e0-89c6-b55d0929964c", "5"),   // Min state 5%
                            ("SUB_PROCESSOR", "bc5038f7-23e0-4960-96da-33abaf5935ec", "100"), // Max state 100%
                            ("SUB_PROCESSOR", "75b0ae3f-bce0-45a7-8c89-c9611c25e100", "3100"),// 3100 MHz cap
                            ("SUB_PROCESSOR", "be337238-0d82-4146-a960-4f3749d470c7", "4"),   // Efficient Aggressive
                            ("SUB_PROCESSOR", "36687f9e-e3a5-4dbf-b1dc-15eb381c6863", "15"),  // EPP 15
                            ("SUB_PROCESSOR", "94d3a615-a899-4ac5-ae2b-e4d8f634367f", "1"),   // Active cooling
                            ("SUB_PCIEXPRESS", "EE12F906-D277-404B-B6DA-E5FA1A576DF5", "0"),  // PCIe PM Off
                        ];
                        for (sub, set, val) in tweaks {
                            let _ = Command::new("powercfg")
                                .args(["/setacvalueindex", &new_guid_str, sub, set, val])
                                .creation_flags(CREATE_NO_WINDOW)
                                .output();
                            let _ = Command::new("powercfg")
                                .args(["/setdcvalueindex", &new_guid_str, sub, set, val])
                                .creation_flags(CREATE_NO_WINDOW)
                                .output();
                        }

                        self.gaming_plan_guid = Some(new_guid);
                        self.gaming_plan_name = "FrameGuardia Cool & Steady".into();
                    }
                }
            }
        }
    }

    pub fn get_active_scheme(&self) -> Option<GUID> {
        let f = self.get_active?;
        unsafe {
            let mut ptr: *mut GUID = std::ptr::null_mut();
            if f(std::ptr::null_mut(), &mut ptr) == 0 && !ptr.is_null() {
                let g = *ptr;
                LocalFree(ptr as *mut c_void);
                return Some(g);
            }
        }
        None
    }

    pub fn set_active_scheme(&self, guid: &GUID) -> bool {
        let Some(f) = self.set_active else { return false };
        unsafe { f(std::ptr::null_mut(), guid) == 0 }
    }

    pub fn read_max_cpu_mhz(&self, guid: &GUID) -> u32 {
        let Some(f) = self.read_ac else { return 0 };
        unsafe {
            let mut val: u32 = 0;
            if f(std::ptr::null_mut(), guid, &SUB_PROCESSOR, &SETTING_MAX_FREQ, &mut val) == 0 {
                return val;
            }
        }
        0
    }

    pub fn write_max_cpu_mhz(&self, guid: &GUID, mhz: u32) -> bool {
        let Some(f_ac) = self.write_ac else { return false };
        // 0 = Windows "No limit / Uncapped"
        let val = if mhz == 0 || mhz >= 6500 {
            0
        } else {
            mhz.clamp(1600, 6400)
        };
        unsafe {
            if f_ac(std::ptr::null_mut(), guid, &SUB_PROCESSOR, &SETTING_MAX_FREQ, val) != 0 {
                return false;
            }
            if let Some(f_dc) = self.write_dc {
                let _ = f_dc(std::ptr::null_mut(), guid, &SUB_PROCESSOR, &SETTING_MAX_FREQ, val);
            }
        }
        // Re-apply active scheme so frequency cap takes effect immediately
        if let Some(active) = self.get_active_scheme() {
            if guids_equal(&active, guid) {
                self.set_active_scheme(guid);
            }
        }
        true
    }

    pub fn switch_to_gaming(&mut self, target_mhz: u32, pcore_scheduling: bool) -> Option<String> {
        let gaming = self.gaming_plan_guid?;
        if let Some(cur) = self.get_active_scheme() {
            if !guids_equal(&cur, &gaming) {
                self.previous_plan_guid = Some(cur);
            }
        }
        if pcore_scheduling {
            self.apply_core_unpark_and_pcore_scheduling(&gaming);
        }
        self.write_max_cpu_mhz(&gaming, target_mhz);
        if self.set_active_scheme(&gaming) {
            let cap = if target_mhz == 0 || target_mhz >= 6500 {
                "Uncapped".to_string()
            } else {
                format!("{target_mhz} MHz")
            };
            return Some(format!(
                "Power plan → {} (CPU ceiling: {}, cores unparked)",
                self.gaming_plan_name, cap
            ));
        }
        None
    }

    pub fn read_friendly_name(&self, guid: &GUID) -> Option<String> {
        let f = self.read_name?;
        unsafe {
            let mut size: u32 = 0;
            if f(
                std::ptr::null_mut(),
                guid,
                std::ptr::null(),
                std::ptr::null(),
                std::ptr::null_mut(),
                &mut size,
            ) != 0
                || size == 0
                || size > 4096
            {
                return None;
            }
            let mut buf = vec![0u8; size as usize];
            if f(
                std::ptr::null_mut(),
                guid,
                std::ptr::null(),
                std::ptr::null(),
                buf.as_mut_ptr(),
                &mut size,
            ) == 0
            {
                let u16_len = (size as usize) / 2;
                let mut wide = Vec::with_capacity(u16_len);
                for chunk in buf[..u16_len * 2].chunks_exact(2) {
                    let v = u16::from_le_bytes([chunk[0], chunk[1]]);
                    if v == 0 {
                        break;
                    }
                    wide.push(v);
                }
                let s = String::from_utf16_lossy(&wide).trim().to_string();
                if !s.is_empty() {
                    return Some(s);
                }
            }
        }
        None
    }

    pub fn restore_previous(&mut self) -> Option<String> {
        let target = match self.previous_plan_guid.take() {
            Some(prev) => prev,
            None => {
                // Fallback: if Windows booted directly into the FrameGuardia gaming plan,
                // restore the standard Windows Balanced scheme instead of staying stuck.
                let active = self.get_active_scheme()?;
                let gaming = self.gaming_plan_guid?;
                if !guids_equal(&active, &gaming) {
                    return None;
                }
                SCHEME_BALANCED
            }
        };
        if self.set_active_scheme(&target) {
            let name = self
                .read_friendly_name(&target)
                .unwrap_or_else(|| guid_to_string(&target));
            self.cached_plan_guid = Some(target);
            self.cached_plan_name = name.clone();
            return Some(format!("Power plan restored → {name}"));
        }
        None
    }

    pub fn gaming_plan_guid_str(&self) -> Option<String> {
        self.gaming_plan_guid.as_ref().map(guid_to_string)
    }

    /// Returns the previously saved non-gaming plan GUID string, or the currently active plan
    /// GUID string if it is not FrameGuardia's gaming plan (used by the crash-safe session journal).
    pub fn previous_or_active_non_gaming_plan_guid_str(&self) -> Option<String> {
        if let Some(prev) = self.previous_plan_guid {
            return Some(guid_to_string(&prev));
        }
        let cur = self.get_active_scheme()?;
        if self
            .gaming_plan_guid
            .map(|g| guids_equal(&g, &cur))
            .unwrap_or(false)
        {
            return None;
        }
        Some(guid_to_string(&cur))
    }

    pub fn restore_scheme_by_str(&mut self, guid_str: &str) -> Option<String> {
        let target = parse_guid(guid_str)?;
        if self.set_active_scheme(&target) {
            let name = self
                .read_friendly_name(&target)
                .unwrap_or_else(|| guid_to_string(&target));
            self.cached_plan_guid = Some(target);
            self.cached_plan_name = name.clone();
            self.previous_plan_guid = None;
            return Some(format!("Power plan → {name}"));
        }
        None
    }

    pub fn write_max_cpu_mhz_by_str(&self, guid_str: &str, mhz: u32) -> bool {
        let Some(g) = parse_guid(guid_str) else {
            return false;
        };
        self.write_max_cpu_mhz(&g, mhz)
    }

    pub fn apply_live_cap(&self, mhz: u32) -> bool {
        if let Some(g) = self.gaming_plan_guid {
            return self.write_max_cpu_mhz(&g, mhz);
        }
        if let Some(cur) = self.get_active_scheme() {
            return self.write_max_cpu_mhz(&cur, mhz);
        }
        false
    }

    pub fn active_plan_info(&mut self) -> (String, u32) {
        if let Some(cur) = self.get_active_scheme() {
            let cap = self.read_max_cpu_mhz(&cur);
            if self.gaming_plan_guid.map(|g| guids_equal(&g, &cur)).unwrap_or(false) {
                return (self.gaming_plan_name.clone(), cap);
            }
            if self.cached_plan_guid.map(|g| guids_equal(&g, &cur)).unwrap_or(false)
                && !self.cached_plan_name.is_empty()
            {
                return (self.cached_plan_name.clone(), cap);
            }
            let name = self
                .read_friendly_name(&cur)
                .unwrap_or_else(|| "Windows Plan".into());
            self.cached_plan_guid = Some(cur);
            self.cached_plan_name = name.clone();
            return (name, cap);
        }
        ("Unknown".into(), 0)
    }
}

fn guids_equal(a: &GUID, b: &GUID) -> bool {
    a.data1 == b.data1 && a.data2 == b.data2 && a.data3 == b.data3 && a.data4 == b.data4
}

fn guid_to_string(g: &GUID) -> String {
    format!(
        "{:08x}-{:04x}-{:04x}-{:02x}{:02x}-{:02x}{:02x}{:02x}{:02x}{:02x}{:02x}",
        g.data1,
        g.data2,
        g.data3,
        g.data4[0],
        g.data4[1],
        g.data4[2],
        g.data4[3],
        g.data4[4],
        g.data4[5],
        g.data4[6],
        g.data4[7],
    )
}

fn parse_guid(s: &str) -> Option<GUID> {
    let hex: String = s.chars().filter(|c| c.is_ascii_hexdigit()).collect();
    if hex.len() != 32 {
        return None;
    }
    let d1 = u32::from_str_radix(&hex[0..8], 16).ok()?;
    let d2 = u16::from_str_radix(&hex[8..12], 16).ok()?;
    let d3 = u16::from_str_radix(&hex[12..16], 16).ok()?;
    let mut d4 = [0u8; 8];
    for i in 0..8 {
        d4[i] = u8::from_str_radix(&hex[16 + i * 2..18 + i * 2], 16).ok()?;
    }
    Some(GUID {
        data1: d1,
        data2: d2,
        data3: d3,
        data4: d4,
    })
}

fn extract_guid(text: &str) -> Option<String> {
    for tok in text.split_whitespace() {
        let trimmed = tok.trim_matches(|c: char| !c.is_ascii_hexdigit() && c != '-');
        if trimmed.len() == 36
            && trimmed.as_bytes()[8] == b'-'
            && trimmed.as_bytes()[13] == b'-'
            && trimmed.as_bytes()[18] == b'-'
            && trimmed.as_bytes()[23] == b'-'
        {
            return Some(trimmed.to_string());
        }
    }
    None
}

fn find_plan_matching(names: &[&str]) -> Option<(GUID, String)> {
    let out = Command::new("powercfg")
        .arg("/list")
        .creation_flags(CREATE_NO_WINDOW)
        .output()
        .ok()?;
    let text = String::from_utf8_lossy(&out.stdout);
    for wanted in names {
        for line in text.lines() {
            if line.to_ascii_lowercase().contains(&wanted.to_ascii_lowercase()) {
                if let Some(gs) = extract_guid(line) {
                    if let Some(guid) = parse_guid(&gs) {
                        let friendly = line
                            .find('(')
                            .and_then(|o| line.rfind(')').map(|c| line[o + 1..c].trim().to_string()))
                            .unwrap_or_else(|| (*wanted).to_string());
                        return Some((guid, friendly));
                    }
                }
            }
        }
    }
    None
}

/// On Windows 11 22H2+, explicitly clears `PROCESS_POWER_THROTTLING_IGNORE_TIMER_RESOLUTION`
/// on the current process so FrameGuardia's 0.5ms timer resolution boost remains honored even
/// when minimized to the system tray.
fn configure_win11_timer_throttling(ignore_timer: bool) -> bool {
    let state = PROCESS_POWER_THROTTLING_STATE {
        Version: PROCESS_POWER_THROTTLING_CURRENT_VERSION,
        ControlMask: PROCESS_POWER_THROTTLING_IGNORE_TIMER_RESOLUTION,
        StateMask: if ignore_timer {
            PROCESS_POWER_THROTTLING_IGNORE_TIMER_RESOLUTION
        } else {
            0
        },
    };
    unsafe {
        SetProcessInformation(
            GetCurrentProcess(),
            ProcessPowerThrottling,
            &state as *const _ as *const c_void,
            std::mem::size_of::<PROCESS_POWER_THROTTLING_STATE>() as u32,
        ) != 0
    }
}

#[derive(Debug, Clone, Copy)]
pub struct CpuCeilingScale {
    pub min_mhz: u32,
    pub max_slider_mhz: u32,
    pub presets: [(u32, &'static str); 5],
}

/// Computes CPU-aware thermal ceiling presets and slider range from the CPU's base clock
/// so both mobile laptops (2.4–3.4 GHz) and high-clock desktops (3.6–5.4 GHz) get sensible tiers.
pub fn cpu_ceiling_scale(cpu_base_mhz: u32) -> CpuCeilingScale {
    if cpu_base_mhz <= 3000 {
        CpuCeilingScale {
            min_mhz: 2400,
            max_slider_mhz: 3800,
            presets: [
                (2700, "Ultra-Cool"),
                (2900, "Cool"),
                (3100, "Balanced ★"),
                (3400, "Turbo"),
                (0, "Uncapped"),
            ],
        }
    } else if cpu_base_mhz <= 3800 {
        CpuCeilingScale {
            min_mhz: 2600,
            max_slider_mhz: 4600,
            presets: [
                (3000, "Ultra-Cool"),
                (3400, "Cool"),
                (3800, "Balanced ★"),
                (4200, "Turbo"),
                (0, "Uncapped"),
            ],
        }
    } else {
        CpuCeilingScale {
            min_mhz: 3000,
            max_slider_mhz: 5400,
            presets: [
                (3600, "Ultra-Cool"),
                (4000, "Cool"),
                (4400, "Balanced ★"),
                (4800, "Turbo"),
                (0, "Uncapped"),
            ],
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cpu_ceiling_scale_adapts_to_laptop_and_desktop() {
        let laptop = cpu_ceiling_scale(2500);
        assert_eq!(laptop.presets[0].0, 2700);
        assert_eq!(laptop.presets[4].0, 0);

        let mid = cpu_ceiling_scale(3600);
        assert_eq!(mid.presets[2].0, 3800);
        assert_eq!(mid.max_slider_mhz, 4600);

        let desktop = cpu_ceiling_scale(4500);
        assert_eq!(desktop.presets[3].0, 4800);
        assert_eq!(desktop.max_slider_mhz, 5400);
    }

    #[test]
    fn win11_timer_throttling_and_boost_roundtrip() {
        assert!(configure_win11_timer_throttling(false));
        let mut pm = PowerManager::new();
        let on_msg = pm.set_timer_resolution_boost(true);
        assert!(on_msg.is_some(), "expected 0.5ms timer resolution boost to succeed");
        let off_msg = pm.set_timer_resolution_boost(false);
        assert!(off_msg.is_some(), "expected timer resolution restore to succeed");
    }
}

