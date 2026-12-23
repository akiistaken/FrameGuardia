#![windows_subsystem = "windows"]

mod canvas;
mod config;
mod crosshair;
mod engine;
mod fps;
mod journal;
mod logger;
mod overlay;
mod ping;
mod power;
mod sessions;
mod system;
mod telemetry;
mod theme;
mod toast;
mod tray;
mod ui;
mod updater;

use config::{parse_hotkey, OverlayAnchor};
use crosshair::CrosshairOverlay;
use engine::{FrameGuardiaEngine, TickOutcome, ToastPayload};
use overlay::PerformanceOverlay;
use std::ffi::c_void;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use system::trim_current_working_set;
use toast::ToastManager;
use tray::{
    NativeTray, MENU_CAP_0, MENU_CAP_1, MENU_CAP_2, MENU_CAP_3, MENU_CAP_4, MENU_CLEAN_TEMP,
    MENU_EXIT, MENU_OPEN, MENU_PURGE_RAM, MENU_TOGGLE_CROSSHAIR, MENU_TOGGLE_GAMING,
    MENU_TOGGLE_OVERLAY, WM_TRAY_ICON,
};
use ui::{
    DashboardWindow, WM_UI_CLOSED, WM_UI_EXIT_APP, WM_UI_SHOW_TOAST, WM_UI_SYNC_OVERLAY,
    WM_UI_TOGGLE_OVERLAY_DRAG,
};
use updater::{UpdateManager, WM_UPDATER_EVENT};
use windows_sys::Win32::Foundation::{
    GetLastError, ERROR_ALREADY_EXISTS, HWND, LPARAM, LRESULT, WPARAM,
};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::System::Threading::CreateMutexW;
use windows_sys::Win32::UI::HiDpi::{
    SetProcessDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
};
use windows_sys::Win32::UI::Input::{
    GetRawInputData, RegisterRawInputDevices, HRAWINPUT, RAWINPUT, RAWINPUTDEVICE,
    RAWINPUTHEADER, RIDEV_INPUTSINK, RIDEV_REMOVE, RID_INPUT, RIM_TYPEKEYBOARD, RIM_TYPEMOUSE,
};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    RegisterHotKey, UnregisterHotKey, MOD_ALT, MOD_NOREPEAT, MOD_SHIFT,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, FindWindowW, GetMessageW,
    GetWindowLongPtrW, KillTimer, PostMessageW, PostQuitMessage, RegisterClassW, SetTimer,
    SetWindowLongPtrW, TranslateMessage, CREATESTRUCTW, GWLP_USERDATA, MSG,
    RI_MOUSE_LEFT_BUTTON_DOWN, RI_MOUSE_RIGHT_BUTTON_DOWN, RI_MOUSE_RIGHT_BUTTON_UP, WM_APP,
    WM_CREATE, WM_DESTROY, WM_ENDSESSION, WM_HOTKEY, WM_INPUT, WM_KEYDOWN, WM_LBUTTONDBLCLK,
    WM_LBUTTONUP, WM_POWERBROADCAST, WM_QUERYENDSESSION, WM_RBUTTONUP, WM_TIMER, WNDCLASSW,
};

const HOST_CLASS: &str = "FrameGuardia_HostController_v2";
const WM_ENGINE_TICK: u32 = WM_APP + 1;
const WM_OPEN_EXISTING: u32 = WM_APP + 2;
const HOTKEY_OVERLAY_ID: i32 = 0x4647;
const HOTKEY_CROSSHAIR_ID: i32 = 0x4648;
const TIMER_CURSOR_POLL: usize = 0x4649;
const PBT_APMPOWERSTATUSCHANGE: usize = 0x000A;

struct AppController {
    host_hwnd: HWND,
    engine: Arc<Mutex<FrameGuardiaEngine>>,
    updater: Arc<UpdateManager>,
    latest_tick: Arc<Mutex<Option<TickOutcome>>>,
    pending_toast: Arc<Mutex<Option<ToastPayload>>>,
    tray: Option<NativeTray>,
    toast: ToastManager,
    overlay: PerformanceOverlay,
    crosshair: CrosshairOverlay,
    dash_hwnd: HWND,
    raw_input_active: bool,
    xhair_hide_on_ads: bool,
    xhair_hide_on_cursor: bool,
    cursor_timer_active: bool,
    bound_ov_hotkey: String,
    bound_xh_hotkey: String,
}

impl AppController {
    fn open_or_focus_dashboard(&mut self) {
        if !self.dash_hwnd.is_null() {
            DashboardWindow::focus_existing(self.dash_hwnd);
            return;
        }
        if let Some(h) = DashboardWindow::open(
            self.host_hwnd,
            Arc::clone(&self.engine),
            Arc::clone(&self.updater),
            Arc::clone(&self.pending_toast),
            self.overlay.is_drag_unlocked(),
            self.overlay.is_visible(),
            self.crosshair.is_visible(),
        ) {
            self.dash_hwnd = h;
        }
    }

    fn set_raw_input_enabled(&mut self, enable: bool) {
        if self.raw_input_active == enable {
            return;
        }
        let flags = if enable { RIDEV_INPUTSINK } else { RIDEV_REMOVE };
        let target = if enable { self.host_hwnd } else { std::ptr::null_mut() };
        let devices = [
            // HID Generic Desktop: Mouse (0x02) + Keyboard (0x06)
            RAWINPUTDEVICE {
                usUsagePage: 0x01,
                usUsage: 0x02,
                dwFlags: flags,
                hwndTarget: target,
            },
            RAWINPUTDEVICE {
                usUsagePage: 0x01,
                usUsage: 0x06,
                dwFlags: flags,
                hwndTarget: target,
            },
        ];
        unsafe {
            if RegisterRawInputDevices(
                devices.as_ptr(),
                devices.len() as u32,
                std::mem::size_of::<RAWINPUTDEVICE>() as u32,
            ) != 0
            {
                self.raw_input_active = enable;
            }
        }
    }

    fn set_cursor_timer_enabled(&mut self, enable: bool) {
        if self.cursor_timer_active == enable {
            return;
        }
        unsafe {
            if enable {
                SetTimer(self.host_hwnd, TIMER_CURSOR_POLL, 150, None);
            } else {
                KillTimer(self.host_hwnd, TIMER_CURSOR_POLL);
            }
        }
        self.cursor_timer_active = enable;
    }

    fn sync_hotkeys(&mut self, ov_spec: &str, xh_spec: &str) {
        if self.bound_ov_hotkey != ov_spec {
            unsafe {
                UnregisterHotKey(self.host_hwnd, HOTKEY_OVERLAY_ID);
            }
            let (mods, vk) =
                parse_hotkey(ov_spec).unwrap_or((MOD_ALT | MOD_SHIFT | MOD_NOREPEAT, 0x4F));
            let ok = unsafe { RegisterHotKey(self.host_hwnd, HOTKEY_OVERLAY_ID, mods, vk) != 0 };
            self.bound_ov_hotkey = ov_spec.to_string();
            if !ok {
                if let Ok(mut e) = self.engine.lock() {
                    e.log(
                        "warn",
                        format!("Overlay hotkey '{ov_spec}' already in use by another app"),
                    );
                }
            }
        }
        if self.bound_xh_hotkey != xh_spec {
            unsafe {
                UnregisterHotKey(self.host_hwnd, HOTKEY_CROSSHAIR_ID);
            }
            let (mods, vk) =
                parse_hotkey(xh_spec).unwrap_or((MOD_ALT | MOD_SHIFT | MOD_NOREPEAT, 0x43));
            let ok = unsafe { RegisterHotKey(self.host_hwnd, HOTKEY_CROSSHAIR_ID, mods, vk) != 0 };
            self.bound_xh_hotkey = xh_spec.to_string();
            if !ok {
                if let Ok(mut e) = self.engine.lock() {
                    e.log(
                        "warn",
                        format!("Crosshair hotkey '{xh_spec}' already in use by another app"),
                    );
                }
            }
        }
    }

    fn sync_overlay_now(&mut self, repaint_dash: bool) {
        // Persist custom position if the user finished dragging the unlocked overlay
        if let Some((nx, ny)) = self.overlay.take_dragged_position() {
            if let Ok(mut eng) = self.engine.lock() {
                eng.update_overlay(|o| {
                    o.anchor = OverlayAnchor::Custom;
                    o.custom_x = nx;
                    o.custom_y = ny;
                });
            }
        }

        let (need_raw, need_cursor_timer, ov_hk, xh_hk) = if let Ok(eng) = self.engine.lock() {
            let visible = eng.should_show_overlay();
            self.overlay.update(
                visible,
                &eng.config.overlay,
                &eng.last_snapshot,
                eng.gaming_mode_active,
                eng.config.gpu_hot_threshold_c,
            );
            let xh_vis = eng.should_show_crosshair();
            self.xhair_hide_on_ads = xh_vis && eng.config.crosshair.hide_on_ads;
            self.xhair_hide_on_cursor = xh_vis && eng.config.crosshair.hide_on_cursor;
            self.crosshair.update(xh_vis, &eng.config.crosshair);
            if repaint_dash && !self.dash_hwnd.is_null() {
                DashboardWindow::notify_state_changed(
                    self.dash_hwnd,
                    self.overlay.is_drag_unlocked(),
                    self.overlay.is_visible(),
                    self.crosshair.is_visible(),
                );
            }
            (
                eng.needs_raw_input_sink(),
                self.xhair_hide_on_cursor,
                eng.config.overlay.hotkey.clone(),
                eng.config.crosshair.hotkey.clone(),
            )
        } else {
            (false, false, String::new(), String::new())
        };
        self.set_raw_input_enabled(need_raw);
        self.set_cursor_timer_enabled(need_cursor_timer);
        if !ov_hk.is_empty() && !xh_hk.is_empty() {
            self.sync_hotkeys(&ov_hk, &xh_hk);
        }
    }

    fn handle_tick(&mut self, repaint_dash: bool) {
        let outcome = self.latest_tick.lock().ok().and_then(|mut g| g.take());
        if let Some(out) = outcome {
            if let Some(tray) = &mut self.tray {
                tray.update(out.visual, &out.tooltip);
            }
            if let Some(toast) = out.toast {
                self.toast.show(&toast);
            }
        }
        self.sync_overlay_now(repaint_dash);
    }

    fn handle_tray_menu_cmd(&mut self, cmd: u32) {
        match cmd {
            MENU_OPEN => self.open_or_focus_dashboard(),
            MENU_TOGGLE_GAMING => {
                let toast = self
                    .engine
                    .lock()
                    .ok()
                    .and_then(|mut e| e.toggle_manual_gaming_mode());
                if let Some(t) = toast {
                    self.toast.show(&t);
                }
                self.sync_overlay_now(true);
            }
            MENU_TOGGLE_OVERLAY => {
                if let Ok(mut e) = self.engine.lock() {
                    e.toggle_overlay_manual();
                }
                self.sync_overlay_now(true);
            }
            MENU_TOGGLE_CROSSHAIR => {
                if let Ok(mut e) = self.engine.lock() {
                    e.toggle_crosshair_manual();
                }
                self.sync_overlay_now(true);
            }
            MENU_CAP_0 | MENU_CAP_1 | MENU_CAP_2 | MENU_CAP_3 | MENU_CAP_4 => {
                let idx = (cmd - MENU_CAP_0) as usize;
                if let Ok(mut e) = self.engine.lock() {
                    let mhz = e.cpu_scale().presets[idx.min(4)].0;
                    e.set_target_mhz(mhz);
                }
                self.sync_overlay_now(true);
            }
            MENU_PURGE_RAM => {
                if let Ok(mut e) = self.engine.lock() {
                    e.purge_ram_now();
                }
                self.sync_overlay_now(true);
            }
            MENU_CLEAN_TEMP => {
                if let Ok(mut e) = self.engine.lock() {
                    e.clean_temp_now();
                }
                self.sync_overlay_now(true);
            }
            MENU_EXIT => self.shutdown_and_exit(),
            _ => {}
        }
    }

    fn shutdown_and_exit(&mut self) {
        self.set_raw_input_enabled(false);
        self.set_cursor_timer_enabled(false);
        self.overlay.hide();
        self.crosshair.hide();
        self.toast.dismiss();
        if !self.dash_hwnd.is_null() {
            unsafe {
                DestroyWindow(self.dash_hwnd);
            }
            self.dash_hwnd = std::ptr::null_mut();
        }
        if let Ok(mut e) = self.engine.lock() {
            e.shutdown_cleanly();
        }
        self.tray = None;
        unsafe {
            UnregisterHotKey(self.host_hwnd, HOTKEY_OVERLAY_ID);
            UnregisterHotKey(self.host_hwnd, HOTKEY_CROSSHAIR_ID);
            PostQuitMessage(0);
        }
    }
}

fn main() {
    // 0. Standalone crash-safe rollback CLI (`frameguardia.exe --restore`)
    if std::env::args().any(|a| a.eq_ignore_ascii_case("--restore")) {
        let mut pm = power::PowerManager::new();
        let _ = journal::SessionJournal::recover_if_present(&mut pm);
        let _ = pm.restore_previous();
        let _ = pm.set_timer_resolution_boost(false);
        return;
    }

    // 1. Per-monitor DPI awareness
    unsafe {
        SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
    }

    let start_minimized = std::env::args().any(|a| a.eq_ignore_ascii_case("--minimized"));
    let start_overlay = std::env::args().any(|a| a.eq_ignore_ascii_case("--overlay"));
    let start_crosshair = std::env::args().any(|a| a.eq_ignore_ascii_case("--crosshair"));

    // 2. Single-instance guard: if already running, bring the existing Dashboard to front!
    let _mutex = unsafe {
        let name: Vec<u16> = "Global\\FrameGuardia_SingleInstance_v1\0"
            .encode_utf16()
            .collect();
        let h = CreateMutexW(std::ptr::null(), 1, name.as_ptr());
        if GetLastError() == ERROR_ALREADY_EXISTS {
            if !start_minimized {
                let cls: Vec<u16> = HOST_CLASS.encode_utf16().chain(std::iter::once(0)).collect();
                let existing = FindWindowW(cls.as_ptr(), std::ptr::null());
                if !existing.is_null() {
                    PostMessageW(existing, WM_OPEN_EXISTING, 0, 0);
                }
            }
            return;
        }
        h
    };

    let engine = Arc::new(Mutex::new(FrameGuardiaEngine::new()));
    if start_overlay || start_crosshair {
        if let Ok(mut e) = engine.lock() {
            if start_overlay {
                e.overlay_manual_toggle = Some(true);
            }
            if start_crosshair {
                e.crosshair_manual_toggle = Some(true);
            }
        }
    }
    let latest_tick = Arc::new(Mutex::new(None));
    let pending_toast = Arc::new(Mutex::new(None));
    let updater = Arc::new(UpdateManager::new());

    // 3. Register and create lightweight hidden host controller window
    let class_w: Vec<u16> = HOST_CLASS.encode_utf16().chain(std::iter::once(0)).collect();
    let hinst = unsafe { GetModuleHandleW(std::ptr::null()) };
    let wc = WNDCLASSW {
        style: 0,
        lpfnWndProc: Some(host_wnd_proc),
        cbClsExtra: 0,
        cbWndExtra: 0,
        hInstance: hinst,
        hIcon: std::ptr::null_mut(),
        hCursor: std::ptr::null_mut(),
        hbrBackground: std::ptr::null_mut(),
        lpszMenuName: std::ptr::null(),
        lpszClassName: class_w.as_ptr(),
    };
    unsafe {
        RegisterClassW(&wc);
    }

    let ctrl = Box::new(AppController {
        host_hwnd: std::ptr::null_mut(),
        engine: Arc::clone(&engine),
        updater: Arc::clone(&updater),
        latest_tick: Arc::clone(&latest_tick),
        pending_toast: Arc::clone(&pending_toast),
        tray: None,
        toast: ToastManager::new(),
        overlay: PerformanceOverlay::new(),
        crosshair: CrosshairOverlay::new(),
        dash_hwnd: std::ptr::null_mut(),
        raw_input_active: false,
        xhair_hide_on_ads: false,
        xhair_hide_on_cursor: false,
        cursor_timer_active: false,
        bound_ov_hotkey: String::new(),
        bound_xh_hotkey: String::new(),
    });
    let ctrl_ptr = Box::into_raw(ctrl);

    let host_hwnd = unsafe {
        CreateWindowExW(
            0,
            class_w.as_ptr(),
            std::ptr::null(),
            0,
            0,
            0,
            0,
            0,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            hinst,
            ctrl_ptr as *const c_void,
        )
    };
    if host_hwnd.is_null() {
        unsafe {
            drop(Box::from_raw(ctrl_ptr));
        }
        return;
    }

    // Dynamic global hotkeys & initial sync (bound from config via sync_overlay_now)
    unsafe {
        let app = &mut *ctrl_ptr;
        if !start_minimized {
            app.open_or_focus_dashboard();
        }
        app.sync_overlay_now(true);
    }

    trim_current_working_set();

    // 3b. Quiet startup GitHub update check (runs once after 4s if enabled)
    if engine
        .lock()
        .map(|e| e.config.auto_check_updates)
        .unwrap_or(true)
    {
        let upd = Arc::clone(&updater);
        let target_hwnd = host_hwnd as usize;
        let _ = std::thread::Builder::new()
            .name("fg-update-startup".into())
            .spawn(move || {
                std::thread::sleep(Duration::from_secs(4));
                upd.check_async(target_hwnd as HWND, true);
            });
    }

    // 4. Lightweight background telemetry daemon thread
    {
        let eng = Arc::clone(&engine);
        let tick_slot = Arc::clone(&latest_tick);
        let target_hwnd = host_hwnd as usize;
        let _ = std::thread::Builder::new()
            .name("fg-daemon".into())
            .spawn(move || {
                let mut tick_idx: u64 = 0;
                loop {
                    let sleep_ms = eng
                        .lock()
                        .map(|e| {
                            if e.should_show_overlay() && e.config.overlay.refresh_ms <= 1000 {
                                1000u64
                            } else {
                                2000u64
                            }
                        })
                        .unwrap_or(2000);
                    std::thread::sleep(Duration::from_millis(sleep_ms));
                    tick_idx = tick_idx.wrapping_add(1);

                    let outcome = match eng.lock() {
                        Ok(mut g) => g.tick(),
                        Err(_) => continue,
                    };
                    if let Ok(mut slot) = tick_slot.lock() {
                        *slot = Some(outcome);
                    }
                    let repaint_dash = if sleep_ms <= 1000 {
                        (tick_idx % 2) as WPARAM
                    } else {
                        1
                    };
                    unsafe {
                        PostMessageW(target_hwnd as HWND, WM_ENGINE_TICK, repaint_dash, 0);
                    }
                }
            });
    }

    // 5. Pure event-driven Win32 message loop
    unsafe {
        let mut msg: MSG = std::mem::zeroed();
        while GetMessageW(&mut msg, std::ptr::null_mut(), 0, 0) > 0 {
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
}

fn handle_raw_input(app: &mut AppController, lparam: LPARAM) {
    let want_fps = fps::wants_input_timestamp();
    let want_ads = app.xhair_hide_on_ads;
    if !want_fps && !want_ads {
        return;
    }
    let mut raw: RAWINPUT = unsafe { std::mem::zeroed() };
    let mut size = std::mem::size_of::<RAWINPUT>() as u32;
    let res = unsafe {
        GetRawInputData(
            lparam as HRAWINPUT,
            RID_INPUT,
            &mut raw as *mut RAWINPUT as *mut c_void,
            &mut size,
            std::mem::size_of::<RAWINPUTHEADER>() as u32,
        )
    };
    if res == u32::MAX {
        return;
    }
    let kind = raw.header.dwType;
    if kind == RIM_TYPEMOUSE {
        let flags = unsafe { raw.data.mouse.Anonymous.Anonymous.usButtonFlags as u32 };
        if want_ads {
            if (flags & RI_MOUSE_RIGHT_BUTTON_DOWN) != 0 {
                app.crosshair.set_ads_hidden(true);
            } else if (flags & RI_MOUSE_RIGHT_BUTTON_UP) != 0 {
                app.crosshair.set_ads_hidden(false);
            }
        }
        // Track mouse button clicks (ignores 4K-8K Hz motion flood -> near-zero CPU!)
        if want_fps && (flags & (RI_MOUSE_LEFT_BUTTON_DOWN | RI_MOUSE_RIGHT_BUTTON_DOWN)) != 0 {
            fps::record_input_event_qpc();
        }
    } else if kind == RIM_TYPEKEYBOARD && want_fps {
        let msg = unsafe { raw.data.keyboard.Message };
        if msg == WM_KEYDOWN {
            fps::record_input_event_qpc();
        }
    }
}

unsafe extern "system" fn host_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if msg == WM_CREATE {
        let cs = unsafe { &*(lparam as *const CREATESTRUCTW) };
        let ptr = cs.lpCreateParams as *mut AppController;
        unsafe {
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, ptr as isize);
            (*ptr).host_hwnd = hwnd;
            (*ptr).tray = Some(NativeTray::new(hwnd));
        }
        return 0;
    }

    let ptr = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut AppController };
    if ptr.is_null() {
        return unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) };
    }
    let app = unsafe { &mut *ptr };

    match msg {
        WM_INPUT => {
            handle_raw_input(app, lparam);
            0
        }
        WM_TIMER => {
            if wparam == TIMER_CURSOR_POLL {
                app.crosshair.poll_cursor_visibility(app.xhair_hide_on_cursor);
            }
            0
        }
        WM_POWERBROADCAST => {
            if wparam == PBT_APMPOWERSTATUSCHANGE {
                let toast = app
                    .engine
                    .lock()
                    .ok()
                    .and_then(|mut e| e.handle_power_broadcast());
                if let Some(t) = toast {
                    app.toast.show(&t);
                }
                app.sync_overlay_now(true);
            }
            1
        }
        WM_ENGINE_TICK => {
            app.handle_tick(wparam != 0);
            0
        }
        WM_OPEN_EXISTING => {
            app.open_or_focus_dashboard();
            0
        }
        WM_QUERYENDSESSION => 1,
        WM_ENDSESSION => {
            if wparam != 0 {
                app.shutdown_and_exit();
            }
            0
        }
        WM_TRAY_ICON => {
            let ev = (lparam & 0xFFFF) as u32;
            if ev == WM_LBUTTONUP || ev == WM_LBUTTONDBLCLK {
                app.open_or_focus_dashboard();
            } else if ev == WM_RBUTTONUP {
                let (gaming, ov, xh, presets) = app
                    .engine
                    .lock()
                    .map(|e| {
                        (
                            e.gaming_mode_active,
                            e.should_show_overlay(),
                            e.should_show_crosshair(),
                            e.cpu_scale().presets,
                        )
                    })
                    .unwrap_or((
                        false,
                        false,
                        false,
                        power::cpu_ceiling_scale(2800).presets,
                    ));
                if let Some(cmd) = app
                    .tray
                    .as_ref()
                    .and_then(|t| t.show_context_menu(gaming, ov, xh, &presets))
                {
                    app.handle_tray_menu_cmd(cmd);
                }
            }
            0
        }
        WM_HOTKEY => {
            let id = wparam as i32;
            if id == HOTKEY_OVERLAY_ID {
                if let Ok(mut e) = app.engine.lock() {
                    e.toggle_overlay_manual();
                }
                app.sync_overlay_now(true);
            } else if id == HOTKEY_CROSSHAIR_ID {
                if let Ok(mut e) = app.engine.lock() {
                    e.toggle_crosshair_manual();
                }
                app.sync_overlay_now(true);
            }
            0
        }
        WM_UI_CLOSED => {
            app.dash_hwnd = std::ptr::null_mut();
            trim_current_working_set();
            0
        }
        WM_UI_EXIT_APP => {
            app.shutdown_and_exit();
            0
        }
        WM_UI_SYNC_OVERLAY => {
            app.sync_overlay_now(true);
            0
        }
        WM_UI_TOGGLE_OVERLAY_DRAG => {
            let next = !app.overlay.is_drag_unlocked();
            app.overlay.set_drag_unlocked(next);
            if next && !app.overlay.is_visible() {
                if let Ok(mut e) = app.engine.lock() {
                    e.overlay_manual_toggle = Some(true);
                }
            }
            app.sync_overlay_now(true);
            0
        }
        WM_UI_SHOW_TOAST => {
            if let Some(payload) = app.pending_toast.lock().ok().and_then(|mut g| g.take()) {
                app.toast.show(&payload);
            }
            0
        }
        WM_UPDATER_EVENT => {
            if wparam == 1 {
                app.shutdown_and_exit();
            } else {
                if let Some(toast) = app.updater.take_pending_toast() {
                    let allow = app
                        .engine
                        .lock()
                        .map(|e| e.config.show_optimization_toast)
                        .unwrap_or(true);
                    if allow {
                        app.toast.show(&toast);
                    }
                }
                if !app.dash_hwnd.is_null() {
                    DashboardWindow::notify_state_changed(
                        app.dash_hwnd,
                        app.overlay.is_drag_unlocked(),
                        app.overlay.is_visible(),
                        app.crosshair.is_visible(),
                    );
                }
            }
            0
        }
        WM_DESTROY => {
            unsafe {
                SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
                drop(Box::from_raw(ptr));
            }
            0
        }
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}
