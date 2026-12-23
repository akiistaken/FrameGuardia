//! Pure Native Win32 Dashboard styled with the FrameGuardia Obsidian palette.
//! Zero WebView2, zero GPU driver context — transient DIB painting + native dark EDIT controls.

use crate::canvas::{Align, FontSet, Rect, Surface};
use crate::config::{
    format_hotkey, AppConfig, CrosshairMode, CrosshairShape, GameArchetype, OverlayAnchor,
    OverlayLayout, OverlayVisibility,
};
use crate::crosshair::{self, DecodedPng};
use crate::engine::{format_mhz, FrameGuardiaEngine, ToastPayload};
use crate::sessions::SessionDiff;
use crate::system::{HealthStatus, RunningAppInfo};
use crate::telemetry::BottleneckState;
use crate::theme::{self, Color, CROSSHAIR_COLOR_PRESETS, OVERLAY_ACCENT_PRESETS};
use crate::tray::load_app_icon;
use crate::updater::{
    self, UpdateManager, UpdatePhase, CURRENT_VERSION, REPO_RELEASES_URL, REPO_SLUG,
};
use std::ffi::c_void;
use std::sync::{Arc, Mutex, Once};
use windows_sys::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows_sys::Win32::Graphics::Dwm::DwmSetWindowAttribute;
use windows_sys::Win32::Graphics::Gdi::{
    BeginPaint, CreateSolidBrush, DeleteObject, EndPaint, InvalidateRect, SetBkColor, SetTextColor,
    HBRUSH, HDC, HGDIOBJ, PAINTSTRUCT,
};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    GetKeyState, ReleaseCapture, SetCapture, SetFocus, VK_CONTROL, VK_ESCAPE, VK_MENU, VK_SHIFT,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, GetClientRect, GetSystemMetrics,
    GetWindowLongPtrW, GetWindowTextLengthW, GetWindowTextW, LoadCursorW, PostMessageW,
    RegisterClassW, SendMessageW, SetCursor, SetForegroundWindow, SetWindowLongPtrW, SetWindowPos,
    SetWindowTextW, ShowWindow, CREATESTRUCTW, CS_DBLCLKS, ES_AUTOHSCROLL, ES_NUMBER,
    GWLP_USERDATA, HTCAPTION, IDC_ARROW, IDC_HAND, ICON_BIG, ICON_SMALL, SM_CXSCREEN, SM_CYSCREEN,
    SWP_NOACTIVATE, SWP_NOZORDER, SW_HIDE, SW_MINIMIZE, SW_RESTORE, SW_SHOW, WM_APP, WM_CLOSE,
    WM_COMMAND, WM_CREATE, WM_CTLCOLOREDIT, WM_DESTROY, WM_ERASEBKGND, WM_GETMINMAXINFO,
    WM_KEYDOWN, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEMOVE, WM_MOUSEWHEEL, WM_NCLBUTTONDOWN,
    WM_PAINT, WM_SETFONT, WM_SETICON, WM_SIZE, WM_SYSKEYDOWN, WNDCLASSW, WS_CHILD, WS_CLIPCHILDREN,
    WS_MINIMIZEBOX, WS_POPUP, WS_TABSTOP, WS_VISIBLE,
};

const DASH_CLASS: &str = "FrameGuardia_Dashboard_v2";
static REGISTER_ONCE: Once = Once::new();

pub const WM_UI_CLOSED: u32 = WM_APP + 20;
pub const WM_UI_EXIT_APP: u32 = WM_APP + 21;
pub const WM_UI_SYNC_OVERLAY: u32 = WM_APP + 22;
pub const WM_UI_SHOW_TOAST: u32 = WM_APP + 23;
pub const WM_UI_TOGGLE_OVERLAY_DRAG: u32 = WM_APP + 24;

const ID_EDIT_SEARCH: usize = 201;
const ID_EDIT_HOG: usize = 202;
const ID_EDIT_MODAL_NAME: usize = 203;
const ID_EDIT_MODAL_EXE: usize = 204;
const ID_EDIT_MODAL_MHZ: usize = 205;
const EN_CHANGE: u16 = 0x0300;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tab {
    Overview,
    Sessions,
    Games,
    Hogs,
    Overlay,
    Automation,
    Settings,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ModalMode {
    Closed,
    Custom,
    Picker,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum OverlaySubTab {
    Hud,
    Crosshair,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum HotkeyCaptureTarget {
    Overlay,
    Crosshair,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Action {
    DragWindow,
    Minimize,
    HideToTray,
    ExitApp,
    SwitchTab(Tab),
    ToggleGamingMode,
    PurgeRam,
    CleanTempNow,
    TestToast,
    SliderTrack(Rect),
    SetPresetMhz(u32),
    OpenModal(bool), // true = custom, false = picker
    CloseModal,
    ModalConfirmAdd,
    ModalPickProc(usize),
    ToggleAutoDetectLib,
    ToggleGameEnabled(String),
    CycleGameCap(String),
    CycleGameCoreMode(String),
    CycleGameArchetype(String),
    DeleteGame(String),
    AddHogSubmit,
    RemoveHog(String),
    // Automation & Native Core Engine settings
    ToggleAutoPower,
    ToggleAutoBoostPriority,
    ToggleSpikeGuard,
    StepSpikeGuardThresh(i32),
    TogglePCoreScheduling,
    ToggleEcoQos,
    TogglePCorePin,
    ToggleTimerBoost,
    ToggleIfeoHighPrio,
    ToggleAutoTame,
    ToggleAutoCool,
    ToggleAutoRam,
    ToggleAutoCleanTemp,
    // App Settings, Thresholds & In-App GitHub Updater
    ToggleShowToast,
    ToggleAutoStart,
    ToggleAutoCheckUpdates,
    StepGpuHot(i32),
    StepCpuFloor(i32),
    CheckUpdates,
    DownloadInstallUpdate,
    OpenReleaseUrl(String),
    OpenConfigFolder,
    // Overlay Studio settings
    OverlaySub(OverlaySubTab),
    OverlaySetVis(OverlayVisibility),
    OverlaySetLayout(OverlayLayout),
    OverlaySetAnchor(OverlayAnchor),
    OverlayToggleDrag,
    OverlayPreviewToggle,
    OverlayApplyPreset(u8),
    OverlayToggleTransparent,
    OverlayToggleMetric(u8),
    OverlayStepOpacity(i32),
    OverlayStepMasterOpacity(i32),
    OverlayStepFont(i32),
    OverlayStepRadius(i32),
    OverlayStepMarginX(i32),
    OverlayStepMarginY(i32),
    OverlayToggleMono,
    OverlayToggleBorder,
    OverlayToggleLabels,
    OverlayToggleRefresh,
    OverlaySetAccent(&'static str),
    // Crosshair Studio settings
    XhairPreviewToggle,
    XhairPreviewBgToggle,
    XhairSetVis(OverlayVisibility),
    XhairSetMode(CrosshairMode),
    XhairSetShape(CrosshairShape),
    XhairStepLen(i32),
    XhairStepThick(i32),
    XhairStepGap(i32),
    XhairStepDotR(i32),
    XhairStepCircleR(i32),
    XhairStepOutlineT(i32),
    XhairStepOpacity(i32),
    XhairStepOffsetX(i32),
    XhairStepOffsetY(i32),
    XhairToggleDot,
    XhairToggleOutline,
    XhairSetColor(&'static str),
    XhairBrowsePng,
    XhairClearPng,
    XhairStepPngSize(i32),
    XhairToggleHideOnAds,
    XhairToggleHideOnCursor,
    XhairCycleMonitor,
    StartHotkeyCapture(HotkeyCaptureTarget),
    // Sessions & A/B Compare
    SessionPickA(usize),
    SessionPickB(usize),
    SessionSaveSnapshot,
    SessionClearAll,
    // Safe Windows Gaming Health Audit
    HealthToggle(&'static str),
    HealthRefresh,
}

struct HitRegion {
    rect: Rect,
    action: Action,
    hand_cursor: bool,
}

pub struct DashboardWindow {
    pub hwnd: HWND,
    pub host_hwnd: HWND,
    engine: Arc<Mutex<FrameGuardiaEngine>>,
    updater: Arc<UpdateManager>,
    fonts: FontSet,
    edit_bg_brush: HBRUSH,
    active_tab: Tab,
    overlay_sub: OverlaySubTab,
    modal: ModalMode,
    picker_procs: Vec<RunningAppInfo>,
    scroll_games: i32,
    scroll_logs: i32,
    scroll_sessions: i32,
    scroll_picker: i32,
    scroll_overlay: i32,
    scroll_automation: i32,
    scroll_settings: i32,
    compare_a_idx: Option<usize>,
    compare_b_idx: Option<usize>,
    capturing_hotkey: Option<HotkeyCaptureTarget>,
    width: i32,
    height: i32,
    hits: Vec<HitRegion>,
    hovered_idx: Option<usize>,
    dragging_slider: Option<Rect>,
    slider_preview_mhz: Option<u32>,
    overlay_drag_unlocked: bool,
    overlay_preview_active: bool,
    crosshair_preview_active: bool,
    xhair_preview_light_bg: bool,
    preview_png: Option<DecodedPng>,
    // Native dark EDIT child controls
    edit_search: HWND,
    edit_hog: HWND,
    edit_modal_name: HWND,
    edit_modal_exe: HWND,
    edit_modal_mhz: HWND,
    search_filter: String,
    pending_toast: Arc<Mutex<Option<ToastPayload>>>,
}

impl DashboardWindow {
    pub fn open(
        host_hwnd: HWND,
        engine: Arc<Mutex<FrameGuardiaEngine>>,
        updater: Arc<UpdateManager>,
        pending_toast: Arc<Mutex<Option<ToastPayload>>>,
        overlay_drag_unlocked: bool,
        overlay_preview_active: bool,
        crosshair_preview_active: bool,
    ) -> Option<HWND> {
        ensure_registered();

        let sw = unsafe { GetSystemMetrics(SM_CXSCREEN) }.max(1024);
        let sh = unsafe { GetSystemMetrics(SM_CYSCREEN) }.max(700);
        let w = 1060.min(sw - 40);
        let h = 710.min(sh - 60);
        let x = (sw - w) / 2;
        let y = (sh - h) / 2;

        let state = Box::new(Self {
            hwnd: std::ptr::null_mut(),
            host_hwnd,
            engine,
            updater,
            fonts: FontSet::new(96),
            edit_bg_brush: unsafe { CreateSolidBrush(theme::BG_INSET.colorref()) },
            active_tab: Tab::Overview,
            overlay_sub: OverlaySubTab::Hud,
            modal: ModalMode::Closed,
            picker_procs: Vec::new(),
            scroll_games: 0,
            scroll_logs: 0,
            scroll_sessions: 0,
            scroll_picker: 0,
            scroll_overlay: 0,
            scroll_automation: 0,
            scroll_settings: 0,
            compare_a_idx: None,
            compare_b_idx: None,
            capturing_hotkey: None,
            width: w,
            height: h,
            hits: Vec::with_capacity(96),
            hovered_idx: None,
            dragging_slider: None,
            slider_preview_mhz: None,
            overlay_drag_unlocked,
            overlay_preview_active,
            crosshair_preview_active,
            xhair_preview_light_bg: false,
            preview_png: None,
            edit_search: std::ptr::null_mut(),
            edit_hog: std::ptr::null_mut(),
            edit_modal_name: std::ptr::null_mut(),
            edit_modal_exe: std::ptr::null_mut(),
            edit_modal_mhz: std::ptr::null_mut(),
            search_filter: String::new(),
            pending_toast,
        });

        let ptr = Box::into_raw(state);
        let class_w = to_wide(DASH_CLASS);
        let title_w = to_wide(&format!(
            "FrameGuardia v{CURRENT_VERSION} — Universal Thermal & Bottleneck Controller"
        ));

        let hwnd = unsafe {
            let hinst = GetModuleHandleW(std::ptr::null());
            CreateWindowExW(
                0,
                class_w.as_ptr(),
                title_w.as_ptr(),
                WS_POPUP | WS_CLIPCHILDREN | WS_MINIMIZEBOX | WS_VISIBLE,
                x,
                y,
                w,
                h,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                hinst,
                ptr as *const c_void,
            )
        };

        if hwnd.is_null() {
            unsafe {
                drop(Box::from_raw(ptr));
            }
            return None;
        }

        // Enable Windows 11 rounded corners & dark immersive frame
        unsafe {
            let dark: u32 = 1;
            let _ = DwmSetWindowAttribute(
                hwnd,
                20, // DWMWA_USE_IMMERSIVE_DARK_MODE
                &dark as *const u32 as *const c_void,
                4,
            );
            let corner: u32 = 2; // DWMWCP_ROUND
            let _ = DwmSetWindowAttribute(
                hwnd,
                33, // DWMWA_WINDOW_CORNER_PREFERENCE
                &corner as *const u32 as *const c_void,
                4,
            );
            let icon_big = load_app_icon(32);
            if !icon_big.is_null() {
                SendMessageW(hwnd, WM_SETICON, ICON_BIG as WPARAM, icon_big as LPARAM);
            }
            let icon_sm = load_app_icon(16);
            if !icon_sm.is_null() {
                SendMessageW(hwnd, WM_SETICON, ICON_SMALL as WPARAM, icon_sm as LPARAM);
            }
            ShowWindow(hwnd, SW_SHOW);
            SetForegroundWindow(hwnd);
        }

        Some(hwnd)
    }

    pub fn focus_existing(hwnd: HWND) {
        unsafe {
            ShowWindow(hwnd, SW_RESTORE);
            SetForegroundWindow(hwnd);
            InvalidateRect(hwnd, std::ptr::null(), 0);
        }
    }

    pub fn notify_state_changed(
        hwnd: HWND,
        overlay_drag_unlocked: bool,
        overlay_visible: bool,
        crosshair_visible: bool,
    ) {
        if hwnd.is_null() {
            return;
        }
        unsafe {
            let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut DashboardWindow;
            if !ptr.is_null() {
                (*ptr).overlay_drag_unlocked = overlay_drag_unlocked;
                (*ptr).overlay_preview_active = overlay_visible;
                (*ptr).crosshair_preview_active = crosshair_visible;
            }
            InvalidateRect(hwnd, std::ptr::null(), 0);
        }
    }

    fn init_child_edits(&mut self) {
        self.edit_search = create_dark_edit(self.hwnd, ID_EDIT_SEARCH, self.fonts.sans_12, false);
        self.edit_hog = create_dark_edit(self.hwnd, ID_EDIT_HOG, self.fonts.sans_12, false);
        self.edit_modal_name =
            create_dark_edit(self.hwnd, ID_EDIT_MODAL_NAME, self.fonts.sans_12, false);
        self.edit_modal_exe =
            create_dark_edit(self.hwnd, ID_EDIT_MODAL_EXE, self.fonts.sans_12, false);
        self.edit_modal_mhz =
            create_dark_edit(self.hwnd, ID_EDIT_MODAL_MHZ, self.fonts.sans_12, true);
        self.sync_edit_positions();
    }

    fn sync_edit_positions(&self) {
        let hide = |h: HWND| unsafe {
            if !h.is_null() {
                ShowWindow(h, SW_HIDE);
            }
        };
        let place = |h: HWND, r: Rect| unsafe {
            if !h.is_null() {
                SetWindowPos(
                    h,
                    std::ptr::null_mut(),
                    r.x,
                    r.y,
                    r.w,
                    r.h,
                    SWP_NOZORDER | SWP_NOACTIVATE,
                );
                ShowWindow(h, SW_SHOW);
            }
        };

        hide(self.edit_search);
        hide(self.edit_hog);
        hide(self.edit_modal_name);
        hide(self.edit_modal_exe);
        hide(self.edit_modal_mhz);

        if self.modal == ModalMode::Custom {
            let mw = 460;
            let mh = 368;
            let mx = (self.width - mw) / 2;
            let my = (self.height - mh) / 2;
            place(self.edit_modal_name, Rect::new(mx + 26, my + 122, mw - 52, 22));
            place(self.edit_modal_exe, Rect::new(mx + 26, my + 186, mw - 52, 22));
            place(self.edit_modal_mhz, Rect::new(mx + 26, my + 250, mw - 52, 22));
            return;
        }
        if self.modal != ModalMode::Closed {
            return;
        }

        let content_x = 214 + 18;
        let content_w = self.width - 214 - 36;
        match self.active_tab {
            Tab::Games => {
                // Inside search bar card
                let search_w = (content_w - 310).max(160);
                place(self.edit_search, Rect::new(content_x + 36, 121, search_w, 22));
            }
            Tab::Hogs => {
                let inp_w = (content_w - 156).max(200);
                place(self.edit_hog, Rect::new(content_x + 22, 137, inp_w, 22));
            }
            _ => {}
        }
    }

    fn repaint(&self) {
        if !self.hwnd.is_null() {
            unsafe {
                InvalidateRect(self.hwnd, std::ptr::null(), 0);
            }
        }
    }

    fn push_hit(&mut self, rect: Rect, action: Action, hand_cursor: bool) {
        self.hits.push(HitRegion {
            rect,
            action,
            hand_cursor,
        });
    }

    fn paint(&mut self, hdc: HDC) {
        let Some(mut surf) = Surface::new_opaque(self.width, self.height, theme::BG_WINDOW) else {
            return;
        };

        // Preserve previous hover rect so hover highlight works without flicker
        let prev_hover_rect = self.hovered_idx.and_then(|i| self.hits.get(i)).map(|h| h.rect);
        self.hits.clear();

        let engine_arc = Arc::clone(&self.engine);
        let Ok(eng) = engine_arc.lock() else {
            return;
        };

        // 1. Sidebar (214px wide)
        let sb_w = 214;
        surf.fill_rect(Rect::new(0, 0, sb_w, self.height), theme::BG_SIDEBAR);
        surf.fill_rect(Rect::new(sb_w, 0, 1, self.height), theme::BORDER);

        self.paint_sidebar(&mut surf, &eng, sb_w, prev_hover_rect);

        // 2. Topbar (54px tall)
        let main_x = sb_w + 1;
        let main_w = self.width - main_x;
        self.paint_topbar(&mut surf, &eng, main_x, main_w, prev_hover_rect);

        // 3. Content Area
        let content = Rect::new(main_x + 18, 54 + 14, main_w - 36, self.height - 54 - 30);
        match self.active_tab {
            Tab::Overview => self.paint_overview(&mut surf, &eng, content, prev_hover_rect),
            Tab::Sessions => self.paint_sessions(&mut surf, &eng, content, prev_hover_rect),
            Tab::Games => self.paint_games(&mut surf, &eng, content, prev_hover_rect),
            Tab::Hogs => self.paint_hogs(&mut surf, &eng, content, prev_hover_rect),
            Tab::Overlay => self.paint_overlay_tab(&mut surf, &eng, content, prev_hover_rect),
            Tab::Automation => self.paint_automation(&mut surf, &eng, content, prev_hover_rect),
            Tab::Settings => self.paint_settings(&mut surf, &eng, content, prev_hover_rect),
        }

        // 4. Unified Modal (drawn over dimmed/softened canvas)
        if self.modal != ModalMode::Closed {
            self.hits.clear(); // Modal captures all clicks
            surf.dim_and_soften(165);
            self.paint_modal(&mut surf, prev_hover_rect);
        }

        // 5. Outer 1px FrameGuardia Obsidian window border
        surf.fill_rect(Rect::new(0, 0, self.width, 1), theme::BORDER_WINDOW);
        surf.fill_rect(Rect::new(0, self.height - 1, self.width, 1), theme::BORDER_WINDOW);
        surf.fill_rect(Rect::new(0, 0, 1, self.height), theme::BORDER_WINDOW);
        surf.fill_rect(Rect::new(self.width - 1, 0, 1, self.height), theme::BORDER_WINDOW);

        drop(eng);
        surf.blit_to(hdc, 0, 0);
        // Transient `surf` is dropped immediately here -> frees DIB memory right after BitBlt!
    }

    fn paint_sidebar(
        &mut self,
        surf: &mut Surface,
        eng: &FrameGuardiaEngine,
        sb_w: i32,
        hover: Option<Rect>,
    ) {
        let t = &eng.last_snapshot;
        let hw = eng.hardware();

        // Brand Header (draggable)
        let brand_r = Rect::new(12, 12, sb_w - 24, 36);
        self.push_hit(brand_r, Action::DragWindow, false);
        let dot_c = if t.is_throttling {
            theme::AMBER
        } else if eng.gaming_mode_active {
            theme::EMERALD_BRIGHT
        } else {
            theme::CYAN
        };
        surf.draw_brand_logo(Rect::new(12, 16, 22, 22), dot_c, true);
        surf.draw_text(
            "FRAMEGUARDIA",
            Rect::new(38, 16, 114, 24),
            self.fonts.sans_13_semi,
            theme::TEXT_PRIMARY,
            Align::Left,
        );
        // Version pill (dynamically derived from Cargo.toml so it never goes stale)
        let ver_badge = format!("v{CURRENT_VERSION}");
        let pill = Rect::new(148, 18, 56, 20);
        surf.fill_rounded_rect(
            pill,
            10.0,
            theme::EMERALD.with_alpha(30),
            Some(theme::EMERALD.with_alpha(90)),
        );
        surf.fill_circle(156.0, 28.0, 3.0, dot_c);
        surf.draw_text(
            &ver_badge,
            Rect::new(162, 18, 40, 20),
            self.fonts.sans_11_bold,
            theme::EMERALD_BRIGHT,
            Align::Left,
        );

        // MAIN section label
        surf.draw_text(
            "MAIN",
            Rect::new(20, 56, 100, 16),
            self.fonts.sans_11_bold,
            theme::TEXT_MUTED,
            Align::Left,
        );

        // 7 Nav Items
        let nav_items: &[(Tab, &str, Option<usize>)] = &[
            (Tab::Overview, "Overview", None),
            (Tab::Sessions, "Sessions & A/B", Some(eng.sessions.records.len())),
            (Tab::Games, "Games", Some(eng.config.games.len())),
            (Tab::Hogs, "Background Hogs", Some(eng.config.background_hogs.len())),
            (Tab::Overlay, "Overlay", None),
            (Tab::Automation, "Automation", None),
            (Tab::Settings, "Settings", None),
        ];

        let has_update = self.updater.has_update();
        let mut y = 78;
        for &(tab, label, badge) in nav_items {
            let r = Rect::new(12, y, sb_w - 24, 36);
            let active = self.active_tab == tab;
            let hov = hover_match(hover, r);

            if active {
                surf.fill_rounded_rect_vgrad(
                    r,
                    theme::RADIUS_NAV,
                    theme::EMERALD.with_alpha(44),
                    theme::EMERALD.with_alpha(12),
                    Some(theme::BORDER_EMERALD),
                );
            } else if hov {
                surf.fill_rounded_rect(r, theme::RADIUS_NAV, Color::rgba(255, 255, 255, 10), None);
            }

            let ico_c = if active {
                theme::EMERALD_BRIGHT
            } else if hov {
                theme::TEXT_PRIMARY
            } else {
                theme::TEXT_MUTED
            };
            draw_nav_icon(surf, tab, r.x + 11, r.y + 10, ico_c);

            surf.draw_text(
                label,
                Rect::new(r.x + 34, r.y, r.w - 68, r.h),
                if active { self.fonts.sans_12_semi } else { self.fonts.sans_12 },
                if active || hov { theme::TEXT_PRIMARY } else { theme::TEXT_SECONDARY },
                Align::Left,
            );

            if let Some(cnt) = badge {
                let b_r = Rect::new(r.right() - 34, r.y + 9, 26, 18);
                surf.fill_rounded_rect(
                    b_r,
                    9.0,
                    if active { theme::EMERALD.with_alpha(56) } else { theme::BG_PILL },
                    Some(if active { theme::EMERALD.with_alpha(115) } else { theme::BORDER }),
                );
                surf.draw_text(
                    &cnt.to_string(),
                    b_r,
                    self.fonts.sans_11_bold,
                    if active { theme::EMERALD_BRIGHT } else { theme::TEXT_SECONDARY },
                    Align::Center,
                );
            } else if tab == Tab::Overlay && eng.should_show_overlay() {
                surf.fill_circle(r.right() as f32 - 14.0, r.y as f32 + 18.0, 3.5, theme::EMERALD_BRIGHT);
            } else if tab == Tab::Settings && has_update {
                let upd_pill = Rect::new(r.right() - 42, r.y + 9, 34, 18);
                surf.fill_rounded_rect(
                    upd_pill,
                    9.0,
                    theme::EMERALD.with_alpha(44),
                    Some(theme::BORDER_EMERALD),
                );
                surf.draw_text(
                    "NEW",
                    upd_pill,
                    self.fonts.sans_11_bold,
                    theme::EMERALD_BRIGHT,
                    Align::Center,
                );
            }

            self.push_hit(r, Action::SwitchTab(tab), true);
            y += 40;
        }

        // Sidebar Footer: Hardware Card + Gaming Mode Card
        let mode_h = 160;
        let mode_y = self.height - mode_h - 12;
        let hw_h = 68;
        let hw_y = mode_y - hw_h - 8;

        // Hardware Card
        let hw_r = Rect::new(12, hw_y, sb_w - 24, hw_h);
        surf.fill_rounded_rect(hw_r, 11.0, theme::BG_CARD, Some(theme::BORDER));
        surf.draw_text(
            "HARDWARE",
            Rect::new(hw_r.x + 10, hw_r.y + 8, 120, 14),
            self.fonts.sans_11_bold,
            theme::TEXT_MUTED,
            Align::Left,
        );
        let short_cpu = clean_cpu_name(&hw.cpu_name);
        surf.draw_text(
            &short_cpu,
            Rect::new(hw_r.x + 10, hw_r.y + 24, hw_r.w - 20, 18),
            self.fonts.sans_12_semi,
            theme::TEXT_PRIMARY,
            Align::Left,
        );
        surf.draw_text(
            &hw.gpu_name,
            Rect::new(hw_r.x + 10, hw_r.y + 44, hw_r.w - 72, 16),
            self.fonts.sans_11,
            theme::TEXT_SECONDARY,
            Align::Left,
        );
        let priv_col = if hw.is_elevated { theme::EMERALD_BRIGHT } else { theme::AMBER };
        surf.fill_circle((hw_r.right() - 56) as f32, (hw_r.y + 52) as f32, 3.0, priv_col);
        surf.draw_text(
            if hw.is_elevated { "Admin" } else { "Std" },
            Rect::new(hw_r.right() - 50, hw_r.y + 44, 42, 16),
            self.fonts.sans_11,
            theme::TEXT_SECONDARY,
            Align::Left,
        );

        // Gaming Mode Card
        let mode_r = Rect::new(12, mode_y, sb_w - 24, mode_h);
        let (top_g, brd) = if t.is_throttling {
            (theme::AMBER.with_alpha(30), theme::BORDER_AMBER)
        } else {
            (theme::EMERALD.with_alpha(20), theme::BORDER_EMERALD)
        };
        surf.fill_rounded_rect_vgrad(mode_r, 12.0, top_g, theme::BG_CARD, Some(brd));
        surf.draw_text(
            "Gaming Mode",
            Rect::new(mode_r.x + 11, mode_r.y + 10, mode_r.w - 22, 18),
            self.fonts.sans_12_semi,
            theme::TEXT_PRIMARY,
            Align::Left,
        );
        let mode_sub = if t.is_throttling {
            "Thermal step-down active".to_string()
        } else if eng.gaming_mode_active {
            format!("Cool & Steady · {} Tamed", eng.tamer.tamed_count())
        } else {
            "Standby · Watching library".to_string()
        };
        surf.draw_text(
            &mode_sub,
            Rect::new(mode_r.x + 11, mode_r.y + 27, mode_r.w - 22, 16),
            self.fonts.sans_11,
            theme::TEXT_SECONDARY,
            Align::Left,
        );

        // Primary Emerald Toggle Button
        let btn_mode = Rect::new(mode_r.x + 10, mode_r.y + 52, mode_r.w - 20, 32);
        let hov_m = hover_match(hover, btn_mode);
        if eng.gaming_mode_active {
            surf.fill_rounded_rect(
                btn_mode,
                theme::RADIUS_SM,
                theme::EMERALD.with_alpha(if hov_m { 62 } else { 42 }),
                Some(theme::EMERALD_BRIGHT.with_alpha(140)),
            );
            surf.draw_text(
                "Restore Normal Mode",
                btn_mode,
                self.fonts.sans_12_semi,
                theme::EMERALD_BRIGHT,
                Align::Center,
            );
        } else {
            surf.fill_rounded_rect(
                btn_mode,
                theme::RADIUS_SM,
                if hov_m { theme::EMERALD_HOVER } else { theme::EMERALD_BRIGHT },
                Some(theme::EMERALD_BRIGHT),
            );
            surf.draw_text(
                "Activate Gaming Mode",
                btn_mode,
                self.fonts.sans_12_semi,
                theme::TEXT_EMERALD_INK,
                Align::Center,
            );
        }
        self.push_hit(btn_mode, Action::ToggleGamingMode, true);

        // Secondary Dark Button: Purge RAM
        let btn_ram = Rect::new(mode_r.x + 10, mode_r.y + 90, mode_r.w - 20, 30);
        let hov_r = hover_match(hover, btn_ram);
        surf.fill_rounded_rect(
            btn_ram,
            theme::RADIUS_SM,
            if hov_r { theme::BG_PILL_HOVER } else { theme::BG_PILL },
            Some(theme::BORDER_STRONG),
        );
        surf.draw_text(
            "Purge Standby RAM",
            btn_ram,
            self.fonts.sans_12_semi,
            theme::TEXT_PRIMARY,
            Align::Center,
        );
        self.push_hit(btn_ram, Action::PurgeRam, true);

        // Exit & Restore link
        let btn_exit = Rect::new(mode_r.x + 10, mode_r.y + 128, mode_r.w - 20, 22);
        let hov_e = hover_match(hover, btn_exit);
        surf.draw_text(
            "Exit & Restore Normal",
            btn_exit,
            self.fonts.sans_11,
            if hov_e { theme::RED } else { theme::TEXT_MUTED },
            Align::Center,
        );
        self.push_hit(btn_exit, Action::ExitApp, true);
    }

    fn paint_topbar(
        &mut self,
        surf: &mut Surface,
        eng: &FrameGuardiaEngine,
        x: i32,
        w: i32,
        hover: Option<Rect>,
    ) {
        let bar = Rect::new(x, 0, w, 54);
        surf.fill_rect(bar, theme::BG_WINDOW);
        surf.fill_rect(Rect::new(x, 53, w, 1), theme::BORDER);
        self.push_hit(Rect::new(x, 0, w - 80, 54), Action::DragWindow, false);

        let (title, sub_tag) = match self.active_tab {
            Tab::Overview => ("Overview", "RUST"),
            Tab::Sessions => ("Sessions & A/B Compare", "BENCHMARK"),
            Tab::Games => ("Game Profiles", "PROFILES"),
            Tab::Hogs => ("Background CPU Hogs", "PRIORITY GUARD"),
            Tab::Overlay => ("Performance Overlay", "HUD & CROSSHAIR"),
            Tab::Automation => ("Automation, Cores & Health", "ENGINE"),
            Tab::Settings => ("Settings & Updates", "SYSTEM"),
        };
        let tag = format!("v{CURRENT_VERSION} · {sub_tag}");

        surf.draw_text(
            title,
            Rect::new(x + 18, 12, 260, 28),
            self.fonts.sans_17_bold,
            theme::TEXT_PRIMARY,
            Align::Left,
        );
        let tw = surf.measure_text(title, self.fonts.sans_17_bold).0;
        surf.draw_text(
            &tag,
            Rect::new(x + 28 + tw, 17, 230, 22),
            self.fonts.sans_11_bold,
            theme::TEXT_MUTED,
            Align::Left,
        );

        // Right window controls
        let btn_close = Rect::new(x + w - 42, 14, 28, 26);
        let btn_min = Rect::new(x + w - 74, 14, 28, 26);
        if hover_match(hover, btn_min) {
            surf.fill_rounded_rect(btn_min, 7.0, Color::rgba(255, 255, 255, 18), None);
        }
        if hover_match(hover, btn_close) {
            surf.fill_rounded_rect(btn_close, 7.0, theme::RED.with_alpha(64), None);
        }
        // Minimize icon
        surf.draw_line_aa(
            (btn_min.x + 9) as f32,
            (btn_min.y + 13) as f32,
            (btn_min.x + 19) as f32,
            (btn_min.y + 13) as f32,
            1.4,
            theme::TEXT_SECONDARY,
        );
        // Close (to tray) icon
        let cc = if hover_match(hover, btn_close) { theme::WHITE } else { theme::TEXT_SECONDARY };
        surf.draw_line_aa(
            (btn_close.x + 10) as f32,
            (btn_close.y + 9) as f32,
            (btn_close.x + 18) as f32,
            (btn_close.y + 17) as f32,
            1.4,
            cc,
        );
        surf.draw_line_aa(
            (btn_close.x + 18) as f32,
            (btn_close.y + 9) as f32,
            (btn_close.x + 10) as f32,
            (btn_close.y + 17) as f32,
            1.4,
            cc,
        );
        self.push_hit(btn_min, Action::Minimize, true);
        self.push_hit(btn_close, Action::HideToTray, true);

        // Power Plan pill
        let plan_txt = format!("Plan: {}", eng.last_snapshot.active_power_plan);
        let plan_w = (surf.measure_text(&plan_txt, self.fonts.sans_11).0 + 22).clamp(100, 195);
        let plan_r = Rect::new(btn_min.x - plan_w - 10, 15, plan_w, 24);
        surf.fill_rounded_rect(plan_r, 12.0, theme::BG_CARD, Some(theme::BORDER));
        surf.draw_text(
            &plan_txt,
            plan_r.inset(6),
            self.fonts.sans_11,
            theme::TEXT_SECONDARY,
            Align::Center,
        );

        // Status pill
        let (st_txt, st_col, st_bg, st_brd) = if eng.last_snapshot.is_throttling {
            (
                "THROTTLE GUARD",
                theme::AMBER,
                theme::AMBER.with_alpha(40),
                theme::AMBER.with_alpha(110),
            )
        } else if eng.gaming_mode_active {
            (
                "GAMING COOL",
                theme::EMERALD_BRIGHT,
                theme::EMERALD.with_alpha(36),
                theme::EMERALD.with_alpha(98),
            )
        } else {
            (
                "STANDBY",
                theme::CYAN,
                theme::CYAN.with_alpha(36),
                theme::CYAN.with_alpha(76),
            )
        };
        let st_w = surf.measure_text(st_txt, self.fonts.sans_11_bold).0 + 34;
        let st_r = Rect::new(plan_r.x - st_w - 8, 15, st_w, 24);
        surf.fill_rounded_rect(st_r, 12.0, st_bg, Some(st_brd));
        surf.fill_circle((st_r.x + 12) as f32, (st_r.y + 12) as f32, 3.0, st_col);
        surf.draw_text(
            st_txt,
            Rect::new(st_r.x + 20, st_r.y, st_r.w - 24, st_r.h),
            self.fonts.sans_11_bold,
            st_col,
            Align::Left,
        );
    }

    fn paint_overview(
        &mut self,
        surf: &mut Surface,
        eng: &FrameGuardiaEngine,
        area: Rect,
        hover: Option<Rect>,
    ) {
        let gap = 12;
        let top_h = ((area.h as f32) * 0.56).round() as i32;
        let bot_h = area.h - top_h - gap;
        let col_w = (area.w - gap * 2) / 3;
        let col3_w = area.w - col_w * 2 - gap * 2;

        let t = &eng.last_snapshot;
        let hw = eng.hardware();

        // --- Column 1: Hero Active Session Card ---
        let hero = Rect::new(area.x, area.y, col_w, top_h);
        surf.fill_rounded_rect(hero, theme::RADIUS_CARD, theme::BG_CARD, Some(theme::BORDER));
        surf.fill_radial_glow_in_rounded(
            hero,
            theme::RADIUS_CARD,
            hero.x as f32 + hero.w as f32 * 0.82,
            hero.y as f32 + hero.h as f32 * 0.24,
            hero.w as f32 * 0.58,
            theme::VIOLET.with_alpha(26),
        );
        // Dashed Bezier wave accent inside Hero card
        let prev_clip = surf.push_clip(hero.inset(2));
        for i in 0..6 {
            let dy = (i as f32) * 14.0;
            let base_y = hero.y as f32 + hero.h as f32 * 0.52 + dy;
            surf.draw_dashed_wave(
                (hero.x as f32 - 12.0, base_y),
                (hero.x as f32 + hero.w as f32 * 0.30, base_y - 46.0),
                (hero.x as f32 + hero.w as f32 * 0.68, base_y + 34.0),
                (hero.right() as f32 + 12.0, base_y - 26.0),
                theme::VIOLET.with_alpha(66),
                theme::CYAN.with_alpha(44),
                theme::EMERALD.with_alpha(60),
                48,
            );
        }
        surf.pop_clip(prev_clip);

        let (caption, game_title, game_sub, title_col) = if let Some(g) = &t.active_game {
            (
                if g.auto_discovered { "Active Session · Auto-Detected" } else { "Active Session" },
                g.name.clone(),
                format!(
                    "{:.0}% CPU · {:.2} GB · {}",
                    g.cpu_pct,
                    g.ram_mb / 1024.0,
                    fmt_duration(g.session_secs)
                ),
                if t.is_throttling { theme::AMBER } else { theme::WHITE },
            )
        } else if eng.gaming_mode_active {
            (
                "Manual Gaming Session",
                "GAMING MODE".into(),
                format!("Active · {} background hogs tamed", eng.tamer.tamed_count()),
                theme::EMERALD_BRIGHT,
            )
        } else {
            let enabled_cnt = eng.config.games.iter().filter(|g| g.enabled).count();
            (
                "Standby Monitor",
                "STANDBY".into(),
                format!("Watching {enabled_cnt} profiles + auto-detect"),
                theme::TEXT_PRIMARY,
            )
        };

        surf.draw_text(
            caption,
            Rect::new(hero.x + 15, hero.y + 14, hero.w - 30, 16),
            self.fonts.sans_11,
            theme::TEXT_SECONDARY,
            Align::Left,
        );
        surf.draw_text(
            &game_title,
            Rect::new(hero.x + 15, hero.y + 32, hero.w - 30, 32),
            self.fonts.sans_24_extra,
            title_col,
            Align::Left,
        );
        surf.draw_text(
            &game_sub,
            Rect::new(hero.x + 15, hero.y + 66, hero.w - 30, 18),
            self.fonts.sans_12,
            theme::TEXT_SECONDARY,
            Align::Left,
        );

        // 4 Hero Status Rows (including live Bottleneck Coach & AC/Battery status)
        let bnd_col = match t.bottleneck {
            BottleneckState::ThermalBound => theme::RED,
            BottleneckState::CpuBound => theme::AMBER,
            BottleneckState::GpuBound => theme::CYAN,
            BottleneckState::Balanced => theme::EMERALD_BRIGHT,
            BottleneckState::Unknown => theme::DOT_MUTED,
        };
        let power_val = match (t.on_ac_power, t.battery_pct) {
            (true, _) => format!("{} · AC", t.active_power_plan),
            (false, Some(pct)) => format!("Battery ({pct}%)"),
            (false, None) => "Battery".into(),
        };
        let rows: [(&str, String, Color); 4] = [
            (
                "Bottleneck Coach",
                t.bottleneck.badge_label().into(),
                bnd_col,
            ),
            (
                "Thermal Guard",
                if t.is_throttling { "Step-Down".into() } else { "Optimal".into() },
                if t.is_throttling { theme::AMBER } else { theme::EMERALD_BRIGHT },
            ),
            (
                "Power Source",
                power_val,
                if !t.on_ac_power {
                    theme::AMBER
                } else if eng.gaming_mode_active {
                    theme::EMERALD_BRIGHT
                } else {
                    theme::CYAN
                },
            ),
            (
                "Background Hogs",
                format!("{} Tamed", eng.tamer.tamed_count()),
                if eng.tamer.tamed_count() > 0 { theme::EMERALD_BRIGHT } else { theme::DOT_MUTED },
            ),
        ];

        let mut ry = hero.y + 104;
        for (key, val, dc) in &rows {
            surf.fill_circle((hero.x + 19) as f32, (ry + 10) as f32, 3.0, *dc);
            surf.draw_text(
                key,
                Rect::new(hero.x + 30, ry, 120, 20),
                self.fonts.sans_12,
                theme::TEXT_SECONDARY,
                Align::Left,
            );
            surf.draw_text(
                val,
                Rect::new(hero.x + 145, ry, hero.w - 160, 20),
                self.fonts.sans_12_semi,
                theme::TEXT_PRIMARY,
                Align::Right,
            );
            ry += 26;
        }

        // Actionable 1-line Coach Hint at bottom-left of Hero card
        surf.draw_text(
            t.bottleneck.coach_hint(t.present_mode),
            Rect::new(hero.x + 15, hero.bottom() - 34, hero.w - 116, 20),
            self.fonts.sans_11,
            bnd_col,
            Align::Left,
        );

        // Bottom-right "Profiles >" pill button
        let btn_prof = Rect::new(hero.right() - 92, hero.bottom() - 38, 78, 26);
        let hov_p = hover_match(hover, btn_prof);
        surf.fill_rounded_rect(
            btn_prof,
            8.0,
            if hov_p { theme::BG_PILL_HOVER } else { theme::BG_PILL },
            Some(if hov_p { theme::BORDER_EMERALD } else { theme::BORDER_STRONG }),
        );
        surf.draw_text(
            "Profiles ›",
            btn_prof,
            self.fonts.sans_11_bold,
            theme::TEXT_PRIMARY,
            Align::Center,
        );
        self.push_hit(btn_prof, Action::SwitchTab(Tab::Games), true);

        // --- Column 2: CPU Clock Gauge Card + GPU Thermal Gauge Card ---
        let col2_x = hero.right() + gap;
        let half_h = (top_h - gap) / 2;
        let half_h2 = top_h - half_h - gap;

        let cpu_card = Rect::new(col2_x, area.y, col_w, half_h);
        let cpu_ref = (hw.cpu_base_mhz + 1200).max(3800) as f32;
        let cpu_frac = ((t.effective_cpu_mhz as f32 - 1000.0) / (cpu_ref - 1000.0)).clamp(0.06, 1.0);
        paint_gauge_card(
            surf,
            &self.fonts,
            cpu_card,
            "CPU Clock",
            &clean_cpu_name(&hw.cpu_name),
            if t.is_throttling { ("Throttling", theme::AMBER) } else { ("Optimal", theme::EMERALD_BRIGHT) },
            &format!("{}", t.effective_cpu_mhz),
            "MHz",
            cpu_frac,
            if t.is_throttling { theme::AMBER } else { theme::CYAN },
            &format!("Cap: {}", format_mhz(t.active_cap_mhz)),
            t.total_cpu_pct.round() as i32,
            theme::EMERALD_BRIGHT,
        );

        let gpu_card = Rect::new(col2_x, cpu_card.bottom() + gap, col_w, half_h2);
        if t.gpu_available && t.gpu_temp_available {
            let gpu_hot = t.gpu_temp_c >= eng.config.gpu_hot_threshold_c;
            let gpu_warm = t.gpu_temp_c >= 75;
            let g_tone = if gpu_hot { theme::RED } else if gpu_warm { theme::AMBER } else { theme::CYAN };
            let g_st = if gpu_hot { ("Hot", theme::RED) } else if gpu_warm { ("Warm", theme::AMBER) } else { ("Optimal", theme::EMERALD_BRIGHT) };
            let g_frac = ((t.gpu_temp_c as f32 - 20.0) / 75.0).clamp(0.06, 1.0);
            let sub = if t.gpu_clock_mhz > 0 && t.gpu_power_w > 0.1 {
                format!("{} MHz · {:.0}W · {}", t.gpu_clock_mhz, t.gpu_power_w, hw.gpu_backend)
            } else if t.gpu_clock_mhz > 0 {
                format!("{} MHz · {}", t.gpu_clock_mhz, hw.gpu_backend)
            } else {
                format!("{} · {} MB VRAM", hw.gpu_backend, t.gpu_vram_used_mb)
            };
            paint_gauge_card(
                surf,
                &self.fonts,
                gpu_card,
                "GPU Thermal",
                &hw.gpu_name,
                g_st,
                &format!("{}°", t.gpu_temp_c),
                "Celsius",
                g_frac,
                g_tone,
                &sub,
                t.gpu_util_pct as i32,
                theme::VIOLET,
            );
        } else if t.gpu_available {
            let g_frac = (t.gpu_util_pct as f32 / 100.0).clamp(0.04, 1.0);
            paint_gauge_card(
                surf,
                &self.fonts,
                gpu_card,
                "GPU Telemetry",
                &hw.gpu_name,
                (&hw.gpu_backend, theme::CYAN),
                &format!("{}%", t.gpu_util_pct),
                "3D Load",
                g_frac,
                theme::CYAN,
                &format!("VRAM {} / {} MB", t.gpu_vram_used_mb, hw.gpu_vram_mb),
                t.gpu_util_pct as i32,
                theme::VIOLET,
            );
        } else {
            paint_gauge_card(
                surf,
                &self.fonts,
                gpu_card,
                "GPU Thermal",
                &hw.gpu_name,
                ("Unavailable", theme::DOT_MUTED),
                "N/A",
                &hw.gpu_backend,
                0.0,
                theme::CYAN,
                "No hardware GPU sensor active",
                0,
                theme::VIOLET,
            );
        }

        // --- Column 3: Free RAM Card + Telemetry 2m Chart ---
        let col3_x = col2_x + col_w + gap;
        let ram_card = Rect::new(col3_x, area.y, col3_w, half_h);
        surf.fill_rounded_rect(ram_card, theme::RADIUS_CARD, theme::BG_CARD, Some(theme::BORDER));
        let total_ram = if t.total_ram_gb > 0.1 { t.total_ram_gb } else { hw.total_ram_gb.max(16.0) };
        let used_pct = (((total_ram - t.free_ram_gb) / total_ram) * 100.0).clamp(0.0, 100.0).round() as i32;
        let low_ram = t.free_ram_gb < 2.5;

        surf.draw_text(
            "Free RAM",
            Rect::new(ram_card.x + 15, ram_card.y + 13, 120, 18),
            self.fonts.sans_13_semi,
            theme::TEXT_PRIMARY,
            Align::Left,
        );
        surf.draw_text(
            &format!("{total_ram:.1} GB Total Memory"),
            Rect::new(ram_card.x + 15, ram_card.y + 31, 160, 16),
            self.fonts.sans_11,
            theme::TEXT_SECONDARY,
            Align::Left,
        );
        let ram_st_c = if low_ram { theme::AMBER } else { theme::EMERALD_BRIGHT };
        surf.fill_circle((ram_card.right() - 62) as f32, (ram_card.y + 22) as f32, 3.0, ram_st_c);
        surf.draw_text(
            if low_ram { "Tight" } else { "Optimal" },
            Rect::new(ram_card.right() - 55, ram_card.y + 14, 44, 16),
            self.fonts.sans_11,
            theme::TEXT_SECONDARY,
            Align::Left,
        );

        surf.draw_text(
            &format!("{:.1} GB", t.free_ram_gb),
            Rect::new(ram_card.x + 15, ram_card.y + 58, 125, 30),
            self.fonts.sans_22_bold,
            theme::TEXT_PRIMARY,
            Align::Left,
        );

        let btn_qpurge = Rect::new(ram_card.right() - 78, ram_card.y + 62, 64, 24);
        let hov_qp = hover_match(hover, btn_qpurge);
        surf.fill_rounded_rect(
            btn_qpurge,
            8.0,
            if hov_qp { theme::BG_PILL_HOVER } else { theme::BG_PILL },
            Some(if hov_qp { theme::BORDER_EMERALD } else { theme::BORDER_STRONG }),
        );
        surf.draw_text("Purge ›", btn_qpurge, self.fonts.sans_11_bold, theme::TEXT_PRIMARY, Align::Center);
        self.push_hit(btn_qpurge, Action::PurgeRam, true);

        let btn_qtemp = Rect::new(btn_qpurge.x - 66, ram_card.y + 62, 60, 24);
        let hov_qt = hover_match(hover, btn_qtemp);
        surf.fill_rounded_rect(
            btn_qtemp,
            8.0,
            if hov_qt { theme::BG_PILL_HOVER } else { theme::BG_PILL },
            Some(if hov_qt { theme::BORDER_EMERALD } else { theme::BORDER_STRONG }),
        );
        surf.draw_text("Temp", btn_qtemp, self.fonts.sans_11_bold, theme::TEXT_SECONDARY, Align::Center);
        self.push_hit(btn_qtemp, Action::CleanTempNow, true);

        paint_meter_bar(
            surf,
            &self.fonts,
            Rect::new(ram_card.x + 15, ram_card.bottom() - 34, ram_card.w - 30, 22),
            &format!("of {total_ram:.1} GB available"),
            used_pct,
            if low_ram { theme::AMBER } else { theme::CYAN },
        );

        // Telemetry 2m Chart Card
        let chart_card = Rect::new(col3_x, ram_card.bottom() + gap, col3_w, half_h2);
        surf.fill_rounded_rect(chart_card, theme::RADIUS_CARD, theme::BG_CARD, Some(theme::BORDER));
        surf.draw_text(
            "Telemetry · 2m",
            Rect::new(chart_card.x + 14, chart_card.y + 11, 110, 18),
            self.fonts.sans_12_semi,
            theme::TEXT_PRIMARY,
            Align::Left,
        );
        surf.fill_circle((chart_card.right() - 114) as f32, (chart_card.y + 20) as f32, 3.0, theme::EMERALD_BRIGHT);
        surf.draw_text("CPU", Rect::new(chart_card.right() - 107, chart_card.y + 12, 34, 16), self.fonts.sans_11, theme::TEXT_SECONDARY, Align::Left);
        surf.fill_circle((chart_card.right() - 62) as f32, (chart_card.y + 20) as f32, 3.0, theme::VIOLET);
        surf.draw_text("GPU °C", Rect::new(chart_card.right() - 55, chart_card.y + 12, 46, 16), self.fonts.sans_11, theme::TEXT_SECONDARY, Align::Left);

        let plot = Rect::new(chart_card.x + 12, chart_card.y + 34, chart_card.w - 24, chart_card.h - 46);
        surf.fill_rounded_rect(plot, 8.0, theme::BG_INSET, Some(theme::BORDER));
        // Subtle horizontal grid lines
        for i in 1..=3 {
            let gy = plot.y + (plot.h * i) / 4;
            surf.fill_rect(Rect::new(plot.x + 4, gy, plot.w - 8, 1), Color::rgba(255, 255, 255, 10));
        }
        if eng.history.len() >= 2 {
            let cpu_vals: Vec<f32> = eng.history.iter().map(|h| h.cpu_mhz as f32).collect();
            let gpu_vals: Vec<f32> = eng.history.iter().map(|h| h.gpu_temp as f32).collect();
            let plot_in = plot.inset(4);
            surf.draw_chart_series(plot_in, &cpu_vals, 1400.0, 4400.0, theme::EMERALD_BRIGHT, 52);
            if t.gpu_available {
                surf.draw_chart_series(plot_in, &gpu_vals, 30.0, 95.0, theme::VIOLET, 44);
            }
        }

        // --- Bottom Row: Clock Ceiling Control (left) + Session Log (right) ---
        let bot_y = area.y + top_h + gap;
        let ctrl_w = ((area.w as f32) * 0.56).round() as i32;
        let log_w = area.w - ctrl_w - gap;

        let ctrl = Rect::new(area.x, bot_y, ctrl_w, bot_h);
        surf.fill_rounded_rect(ctrl, theme::RADIUS_CARD, theme::BG_CARD, Some(theme::BORDER));
        surf.draw_text(
            "CPU Thermal Clock Ceiling",
            Rect::new(ctrl.x + 16, ctrl.y + 14, ctrl.w - 130, 20),
            self.fonts.sans_13_semi,
            theme::TEXT_PRIMARY,
            Align::Left,
        );
        surf.draw_text(
            "Live Windows power cap — prevents multi-match heat-soak throttling",
            Rect::new(ctrl.x + 16, ctrl.y + 34, ctrl.w - 130, 16),
            self.fonts.sans_11,
            theme::TEXT_SECONDARY,
            Align::Left,
        );

        let cur_mhz = self.slider_preview_mhz.unwrap_or(eng.config.target_cpu_mhz);
        let readout_r = Rect::new(ctrl.right() - 108, ctrl.y + 16, 92, 26);
        surf.fill_rounded_rect(
            readout_r,
            8.0,
            theme::EMERALD.with_alpha(30),
            Some(theme::BORDER_EMERALD),
        );
        surf.draw_text(
            &format_mhz(cur_mhz),
            readout_r,
            self.fonts.mono_12,
            theme::EMERALD_BRIGHT,
            Align::Center,
        );

        // CPU-aware interactive slider (auto-scaled to detected laptop/desktop clock range)
        let scale = eng.cpu_scale();
        let slider_hit = Rect::new(ctrl.x + 16, ctrl.y + 72, ctrl.w - 32, 26);
        let track = Rect::new(slider_hit.x, slider_hit.y + 10, slider_hit.w, 6);
        let clamped_v = if cur_mhz == 0 || cur_mhz >= scale.max_slider_mhz {
            scale.max_slider_mhz
        } else {
            cur_mhz.clamp(scale.min_mhz, scale.max_slider_mhz)
        };
        let span = (scale.max_slider_mhz - scale.min_mhz).max(400) as f32;
        let frac = ((clamped_v - scale.min_mhz) as f32 / span).clamp(0.0, 1.0);
        let fill_w = ((track.w as f32) * frac).round() as i32;
        surf.fill_rounded_rect(track, 3.0, theme::BG_TRACK, None);
        if fill_w > 4 {
            surf.fill_rounded_rect(
                Rect::new(track.x, track.y, fill_w, track.h),
                3.0,
                theme::EMERALD_BRIGHT,
                None,
            );
        }
        let thumb_x = track.x as f32 + (track.w as f32) * frac;
        let thumb_y = track.y as f32 + 3.0;
        surf.fill_circle(thumb_x, thumb_y + 1.5, 9.5, Color::rgba(0, 0, 0, 120));
        surf.fill_circle(thumb_x, thumb_y, 8.5, theme::EMERALD_BRIGHT);
        surf.fill_circle(thumb_x, thumb_y, 4.0, theme::BG_WINDOW);
        self.push_hit(slider_hit, Action::SliderTrack(slider_hit), true);

        // 5 CPU-Aware Dynamic Preset Buttons
        let p_gap = 8;
        let p_w = (ctrl.w - 32 - p_gap * 4) / 5;
        let p_y = ctrl.bottom() - 62;
        for (i, &(mhz, lbl)) in scale.presets.iter().enumerate() {
            let val = if mhz == 0 {
                "Max".to_string()
            } else {
                mhz.to_string()
            };
            let pr = Rect::new(ctrl.x + 16 + i as i32 * (p_w + p_gap), p_y, p_w, 46);
            let sel = eng.config.target_cpu_mhz == mhz
                || (mhz == 0 && eng.config.target_cpu_mhz >= scale.max_slider_mhz);
            let hov = hover_match(hover, pr);
            surf.fill_rounded_rect(
                pr,
                9.0,
                if sel {
                    theme::EMERALD.with_alpha(38)
                } else if hov {
                    theme::BG_PILL_HOVER
                } else {
                    theme::BG_INSET
                },
                Some(if sel { theme::EMERALD_BRIGHT } else { theme::BORDER_STRONG }),
            );
            surf.draw_text(
                lbl,
                Rect::new(pr.x + 4, pr.y + 6, pr.w - 8, 16),
                self.fonts.sans_11_bold,
                if sel { theme::EMERALD_BRIGHT } else { theme::TEXT_PRIMARY },
                Align::Center,
            );
            surf.draw_text(
                &val,
                Rect::new(pr.x + 4, pr.y + 23, pr.w - 8, 16),
                self.fonts.mono_11,
                theme::TEXT_SECONDARY,
                Align::Center,
            );
            self.push_hit(pr, Action::SetPresetMhz(mhz), true);
        }

        // Session & Thermal Log Card
        let log_r = Rect::new(ctrl.right() + gap, bot_y, log_w, bot_h);
        surf.fill_rounded_rect(log_r, theme::RADIUS_CARD, theme::BG_CARD, Some(theme::BORDER));
        surf.draw_text(
            "Session & Thermal Log",
            Rect::new(log_r.x + 14, log_r.y + 12, 180, 18),
            self.fonts.sans_12_semi,
            theme::TEXT_PRIMARY,
            Align::Left,
        );
        surf.draw_text(
            &format!("{} events", eng.logs.len()),
            Rect::new(log_r.right() - 84, log_r.y + 12, 70, 18),
            self.fonts.sans_11,
            theme::TEXT_MUTED,
            Align::Right,
        );

        let list_r = Rect::new(log_r.x + 10, log_r.y + 36, log_r.w - 20, log_r.h - 46);
        surf.fill_rounded_rect(list_r, 8.0, theme::BG_INSET, Some(theme::BORDER));
        let prev_c = surf.push_clip(list_r.inset(4));
        let mut ly = list_r.y + 6 - self.scroll_logs;
        for entry in eng.logs.iter().rev() {
            if ly + 20 >= list_r.y && ly <= list_r.bottom() {
                let lc = match entry.level.as_str() {
                    "ok" => theme::EMERALD_BRIGHT,
                    "warn" => theme::AMBER,
                    _ => theme::CYAN,
                };
                surf.fill_circle((list_r.x + 12) as f32, (ly + 9) as f32, 2.5, lc);
                surf.draw_text(
                    &entry.time,
                    Rect::new(list_r.x + 20, ly, 56, 18),
                    self.fonts.mono_11,
                    theme::TEXT_MUTED,
                    Align::Left,
                );
                surf.draw_text(
                    &entry.message,
                    Rect::new(list_r.x + 76, ly, list_r.w - 84, 18),
                    self.fonts.sans_11,
                    theme::TEXT_SECONDARY,
                    Align::Left,
                );
            }
            ly += 20;
        }
        surf.pop_clip(prev_c);
    }

    fn paint_games(
        &mut self,
        surf: &mut Surface,
        eng: &FrameGuardiaEngine,
        area: Rect,
        hover: Option<Rect>,
    ) {
        // Section Bar
        surf.draw_text(
            "Built-in profiles, Steam / Epic / Riot / FiveM auto-detect, or any custom .exe.",
            Rect::new(area.x, area.y + 6, area.w - 280, 20),
            self.fonts.sans_12,
            theme::TEXT_SECONDARY,
            Align::Left,
        );

        let btn_add = Rect::new(area.right() - 134, area.y, 134, 32);
        let btn_pick = Rect::new(btn_add.x - 132, area.y, 124, 32);
        draw_button(surf, &self.fonts, btn_pick, "+ Pick Running", false, hover_match(hover, btn_pick));
        draw_button(surf, &self.fonts, btn_add, "+ Add Custom", true, hover_match(hover, btn_add));
        self.push_hit(btn_pick, Action::OpenModal(false), true);
        self.push_hit(btn_add, Action::OpenModal(true), true);

        // Search & Auto-detect bar
        let bar = Rect::new(area.x, area.y + 42, area.w, 46);
        surf.fill_rounded_rect(bar, 12.0, theme::BG_CARD, Some(theme::BORDER));
        let sw = (area.w - 310).max(160);
        let inp_box = Rect::new(bar.x + 12, bar.y + 8, sw + 30, 30);
        surf.fill_rounded_rect(inp_box, 8.0, theme::BG_INSET, Some(theme::BORDER_STRONG));
        // Search icon
        surf.stroke_circle((inp_box.x + 14) as f32, (inp_box.y + 14) as f32, 4.5, 1.4, theme::TEXT_MUTED);
        surf.draw_line_aa(
            (inp_box.x + 17) as f32,
            (inp_box.y + 17) as f32,
            (inp_box.x + 21) as f32,
            (inp_box.y + 21) as f32,
            1.5,
            theme::TEXT_MUTED,
        );

        let auto_lbl = Rect::new(bar.right() - 285, bar.y + 13, 224, 20);
        surf.draw_text(
            "Auto-detect Steam / Epic / Riot / GOG",
            auto_lbl,
            self.fonts.sans_11,
            theme::TEXT_SECONDARY,
            Align::Right,
        );
        let sw_r = Rect::new(bar.right() - 52, bar.y + 13, 38, 20);
        draw_switch(surf, sw_r, eng.config.auto_detect_library_games);
        self.push_hit(sw_r, Action::ToggleAutoDetectLib, true);

        // Scrollable Games List
        let list = Rect::new(area.x, bar.bottom() + 12, area.w, area.bottom() - bar.bottom() - 12);
        let filter = self.search_filter.to_ascii_lowercase();
        let active_id = eng.last_snapshot.active_game.as_ref().map(|g| g.id.as_str());

        let prev_c = surf.push_clip(list);
        let row_h = 54;
        let row_gap = 8;
        let mut y = list.y - self.scroll_games;

        for g in &eng.config.games {
            let exes_str = g.executables.join(", ");
            if !filter.is_empty()
                && !g.name.to_ascii_lowercase().contains(&filter)
                && !exes_str.to_ascii_lowercase().contains(&filter)
            {
                continue;
            }
            if y + row_h >= list.y && y <= list.bottom() {
                let r = Rect::new(list.x, y, list.w, row_h);
                let is_active = active_id == Some(g.id.as_str());
                if is_active {
                    surf.fill_rounded_rect_vgrad(
                        r,
                        11.0,
                        theme::EMERALD.with_alpha(28),
                        theme::BG_CARD,
                        Some(theme::BORDER_EMERALD),
                    );
                } else {
                    surf.fill_rounded_rect(r, 11.0, theme::BG_CARD, Some(theme::BORDER));
                }

                surf.fill_circle(
                    (r.x + 16) as f32,
                    (r.y + row_h / 2) as f32,
                    3.5,
                    if is_active {
                        theme::EMERALD_BRIGHT
                    } else if g.enabled {
                        theme::CYAN
                    } else {
                        theme::DOT_MUTED
                    },
                );
                surf.draw_text(
                    &g.name,
                    Rect::new(r.x + 28, r.y + 9, r.w - 280, 18),
                    self.fonts.sans_13_semi,
                    theme::TEXT_PRIMARY,
                    Align::Left,
                );
                surf.draw_text(
                    &exes_str,
                    Rect::new(r.x + 28, r.y + 29, (r.w - 486).max(60), 16),
                    self.fonts.mono_11,
                    theme::TEXT_MUTED,
                    Align::Left,
                );

                // Per-game Workload Archetype cycler pill (CPU-Bound vs GPU-Bound)
                let arch_col = match g.archetype {
                    GameArchetype::CpuBound => theme::EMERALD_BRIGHT,
                    GameArchetype::GpuBound => theme::AMBER,
                    GameArchetype::Auto => theme::TEXT_SECONDARY,
                };
                let arch_r = Rect::new(r.right() - 428, r.y + 14, 90, 26);
                let hov_ar = hover_match(hover, arch_r);
                surf.fill_rounded_rect(
                    arch_r,
                    7.0,
                    if hov_ar { theme::BG_PILL_HOVER } else { theme::BG_PILL },
                    Some(theme::BORDER_STRONG),
                );
                surf.draw_text(
                    g.archetype.label(),
                    arch_r,
                    self.fonts.sans_11_bold,
                    arch_col,
                    Align::Center,
                );
                if arch_r.y >= list.y && arch_r.bottom() <= list.bottom() {
                    self.push_hit(arch_r, Action::CycleGameArchetype(g.id.clone()), true);
                }

                // Per-game CPU Sets / Core Mode cycler pill
                let core_txt = format!("Cores: {}", g.core_mode.label());
                let core_r = Rect::new(r.right() - 332, r.y + 14, 114, 26);
                let hov_cm = hover_match(hover, core_r);
                surf.fill_rounded_rect(
                    core_r,
                    7.0,
                    if hov_cm { theme::BG_PILL_HOVER } else { theme::BG_PILL },
                    Some(theme::BORDER_STRONG),
                );
                surf.draw_text(&core_txt, core_r, self.fonts.sans_11_bold, theme::CYAN, Align::Center);
                if core_r.y >= list.y && core_r.bottom() <= list.bottom() {
                    self.push_hit(core_r, Action::CycleGameCoreMode(g.id.clone()), true);
                }

                // Per-game CPU cap cycler pill
                let cap_txt = g
                    .target_cpu_mhz
                    .map(format_mhz)
                    .unwrap_or_else(|| {
                        if g.archetype == GameArchetype::CpuBound {
                            "Cap: Uncapped".into()
                        } else {
                            "Cap: Global".into()
                        }
                    });
                let cap_r = Rect::new(r.right() - 210, r.y + 14, 108, 26);
                let hov_c = hover_match(hover, cap_r);
                surf.fill_rounded_rect(
                    cap_r,
                    7.0,
                    if hov_c { theme::BG_PILL_HOVER } else { theme::BG_PILL },
                    Some(theme::BORDER_STRONG),
                );
                surf.draw_text(&cap_txt, cap_r, self.fonts.sans_11_bold, theme::TEXT_SECONDARY, Align::Center);
                if cap_r.y >= list.y && cap_r.bottom() <= list.bottom() {
                    self.push_hit(cap_r, Action::CycleGameCap(g.id.clone()), true);
                }

                // Enable switch
                let gsw = Rect::new(r.right() - 88, r.y + 17, 38, 20);
                draw_switch(surf, gsw, g.enabled);
                if gsw.y >= list.y && gsw.bottom() <= list.bottom() {
                    self.push_hit(gsw, Action::ToggleGameEnabled(g.id.clone()), true);
                }

                // Delete button for custom profiles
                if !g.builtin {
                    let del = Rect::new(r.right() - 38, r.y + 14, 26, 26);
                    let hov_d = hover_match(hover, del);
                    surf.fill_rounded_rect(
                        del,
                        7.0,
                        if hov_d { theme::RED.with_alpha(52) } else { theme::BG_INSET },
                        Some(theme::BORDER),
                    );
                    surf.draw_text("×", del, self.fonts.sans_14_bold, if hov_d { theme::RED } else { theme::TEXT_MUTED }, Align::Center);
                    if del.y >= list.y && del.bottom() <= list.bottom() {
                        self.push_hit(del, Action::DeleteGame(g.id.clone()), true);
                    }
                }
            }
            y += row_h + row_gap;
        }
        surf.pop_clip(prev_c);
    }

    fn paint_hogs(
        &mut self,
        surf: &mut Surface,
        eng: &FrameGuardiaEngine,
        area: Rect,
        hover: Option<Rect>,
    ) {
        surf.draw_text(
            "Lowered to BelowNormal priority & trimmed only while a game is active. Restored automatically on exit.",
            Rect::new(area.x, area.y + 4, area.w, 20),
            self.fonts.sans_12,
            theme::TEXT_SECONDARY,
            Align::Left,
        );

        // Add Process Card
        let add_card = Rect::new(area.x, area.y + 32, area.w, 74);
        surf.fill_rounded_rect(add_card, theme::RADIUS_CARD, theme::BG_CARD, Some(theme::BORDER));
        surf.draw_text(
            "ADD PROCESS",
            Rect::new(add_card.x + 15, add_card.y + 11, 120, 14),
            self.fonts.sans_11_bold,
            theme::TEXT_MUTED,
            Align::Left,
        );
        let inp_w = (area.w - 156).max(200);
        surf.fill_rounded_rect(
            Rect::new(add_card.x + 15, add_card.y + 32, inp_w + 14, 30),
            8.0,
            theme::BG_INSET,
            Some(theme::BORDER_STRONG),
        );
        let btn_add = Rect::new(add_card.right() - 124, add_card.y + 32, 108, 30);
        draw_button(surf, &self.fonts, btn_add, "Add Process", true, hover_match(hover, btn_add));
        self.push_hit(btn_add, Action::AddHogSubmit, true);

        // Summary Card at bottom
        let sum_h = 74;
        let sum_r = Rect::new(area.x, area.bottom() - sum_h, area.w, sum_h);

        // Monitored Processes Chip Card
        let chips_r = Rect::new(
            area.x,
            add_card.bottom() + 12,
            area.w,
            sum_r.y - add_card.bottom() - 24,
        );
        surf.fill_rounded_rect(chips_r, theme::RADIUS_CARD, theme::BG_CARD, Some(theme::BORDER));
        surf.draw_text(
            &format!("MONITORED PROCESSES ({})", eng.config.background_hogs.len()),
            Rect::new(chips_r.x + 15, chips_r.y + 13, 240, 16),
            self.fonts.sans_11_bold,
            theme::TEXT_MUTED,
            Align::Left,
        );
        surf.fill_circle((chips_r.right() - 134) as f32, (chips_r.y + 21) as f32, 3.0, theme::EMERALD_BRIGHT);
        surf.draw_text(
            "Active when gaming",
            Rect::new(chips_r.right() - 126, chips_r.y + 13, 114, 16),
            self.fonts.sans_11,
            theme::TEXT_SECONDARY,
            Align::Left,
        );

        let mut cx = chips_r.x + 15;
        let mut cy = chips_r.y + 42;
        for exe in &eng.config.background_hogs {
            let tw = surf.measure_text(exe, self.fonts.mono_11).0;
            let cw = tw + 34;
            if cx + cw > chips_r.right() - 15 {
                cx = chips_r.x + 15;
                cy += 34;
            }
            if cy + 28 > chips_r.bottom() - 10 {
                break;
            }
            let chip = Rect::new(cx, cy, cw, 28);
            let hov = hover_match(hover, chip);
            surf.fill_rounded_rect(
                chip,
                8.0,
                if hov { theme::BG_PILL_HOVER } else { theme::BG_PILL },
                Some(if hov { theme::RED.with_alpha(120) } else { theme::BORDER_STRONG }),
            );
            surf.draw_text(
                exe,
                Rect::new(chip.x + 10, chip.y, tw + 4, chip.h),
                self.fonts.mono_11,
                theme::TEXT_PRIMARY,
                Align::Left,
            );
            surf.draw_text(
                "×",
                Rect::new(chip.right() - 22, chip.y, 18, chip.h),
                self.fonts.sans_13_semi,
                if hov { theme::RED } else { theme::TEXT_MUTED },
                Align::Center,
            );
            self.push_hit(chip, Action::RemoveHog(exe.clone()), true);
            cx += cw + 8;
        }

        // Bottom Summary Card with emerald wave accent
        surf.fill_rounded_rect(sum_r, theme::RADIUS_CARD, theme::BG_CARD, Some(theme::BORDER));
        let prev_c = surf.push_clip(sum_r.inset(2));
        for i in 0..3 {
            let dy = i as f32 * 12.0;
            surf.draw_dashed_wave(
                (sum_r.x as f32, sum_r.y as f32 + 40.0 + dy),
                (sum_r.x as f32 + sum_r.w as f32 * 0.35, sum_r.y as f32 + 6.0 + dy),
                (sum_r.x as f32 + sum_r.w as f32 * 0.65, sum_r.y as f32 + 66.0 + dy),
                (sum_r.right() as f32, sum_r.y as f32 + 24.0 + dy),
                theme::EMERALD.with_alpha(52),
                theme::CYAN.with_alpha(40),
                theme::EMERALD.with_alpha(52),
                56,
            );
        }
        surf.pop_clip(prev_c);

        let third = sum_r.w / 3;
        surf.draw_text(
            &format!("{}  Monitored", eng.config.background_hogs.len()),
            Rect::new(sum_r.x, sum_r.y, third, sum_r.h),
            self.fonts.sans_13_semi,
            theme::TEXT_PRIMARY,
            Align::Center,
        );
        surf.fill_rect(Rect::new(sum_r.x + third, sum_r.y + 18, 1, sum_r.h - 36), theme::BORDER);
        surf.draw_text(
            &format!("{}  Currently Tamed", eng.tamer.tamed_count()),
            Rect::new(sum_r.x + third, sum_r.y, third, sum_r.h),
            self.fonts.sans_13_semi,
            theme::EMERALD_BRIGHT,
            Align::Center,
        );
        surf.fill_rect(Rect::new(sum_r.x + third * 2, sum_r.y + 18, 1, sum_r.h - 36), theme::BORDER);
        surf.draw_text(
            "Priority: BelowNormal",
            Rect::new(sum_r.x + third * 2, sum_r.y, third, sum_r.h),
            self.fonts.sans_13_semi,
            theme::TEXT_PRIMARY,
            Align::Center,
        );
    }

    fn paint_overlay_tab(
        &mut self,
        surf: &mut Surface,
        eng: &FrameGuardiaEngine,
        area: Rect,
        hover: Option<Rect>,
    ) {
        // Top Sub-Tab Bar: Performance HUD | Crosshair Studio + Live Action Buttons
        let tab_hud = Rect::new(area.x, area.y, 146, 30);
        let tab_xh = Rect::new(tab_hud.right() + 8, area.y, 138, 30);
        draw_seg_pill(
            surf,
            &self.fonts,
            tab_hud,
            "Performance HUD",
            self.overlay_sub == OverlaySubTab::Hud,
            hover_match(hover, tab_hud),
        );
        draw_seg_pill(
            surf,
            &self.fonts,
            tab_xh,
            "Crosshair Studio",
            self.overlay_sub == OverlaySubTab::Crosshair,
            hover_match(hover, tab_xh),
        );
        self.push_hit(tab_hud, Action::OverlaySub(OverlaySubTab::Hud), true);
        self.push_hit(tab_xh, Action::OverlaySub(OverlaySubTab::Crosshair), true);

        if self.overlay_sub == OverlaySubTab::Crosshair {
            self.paint_crosshair_subtab(surf, eng, area, hover);
            return;
        }

        let ov = &eng.config.overlay;

        let btn_drag = Rect::new(area.right() - 134, area.y, 134, 30);
        let btn_prev = Rect::new(btn_drag.x - 130, area.y, 122, 30);
        draw_button(
            surf,
            &self.fonts,
            btn_prev,
            if self.overlay_preview_active { "Hide Overlay" } else { "Show Overlay" },
            self.overlay_preview_active,
            hover_match(hover, btn_prev),
        );
        draw_button(
            surf,
            &self.fonts,
            btn_drag,
            if self.overlay_drag_unlocked { "Lock Position" } else { "Unlock & Drag" },
            self.overlay_drag_unlocked,
            hover_match(hover, btn_drag),
        );
        self.push_hit(btn_prev, Action::OverlayPreviewToggle, true);
        self.push_hit(btn_drag, Action::OverlayToggleDrag, true);

        let scroll_area = Rect::new(area.x, area.y + 40, area.w, area.h - 40);
        let prev_c = surf.push_clip(scroll_area);
        let mut y = scroll_area.y - self.scroll_overlay;

        // --- Card 1: Visibility, Layout, Presets & Position ---
        let c1 = Rect::new(scroll_area.x, y, scroll_area.w, 224);
        surf.fill_rounded_rect(c1, theme::RADIUS_CARD, theme::BG_CARD, Some(theme::BORDER));
        surf.draw_text(
            "VISIBILITY, LAYOUT & POSITION",
            Rect::new(c1.x + 15, c1.y + 12, 260, 15),
            self.fonts.sans_11_bold,
            theme::TEXT_MUTED,
            Align::Left,
        );
        let cap_ov = self.capturing_hotkey == Some(HotkeyCaptureTarget::Overlay);
        let hk_ov_lbl = if cap_ov {
            "Press keys… (Esc cancel)".to_string()
        } else {
            format!("Hotkey: {} (Rebind)", ov.hotkey)
        };
        let hk_ov_r = Rect::new(c1.right() - 224, c1.y + 7, 208, 24);
        draw_seg_pill(
            surf,
            &self.fonts,
            hk_ov_r,
            &hk_ov_lbl,
            cap_ov,
            hover_match(hover, hk_ov_r),
        );
        if hk_ov_r.y >= scroll_area.y && hk_ov_r.bottom() <= scroll_area.bottom() {
            self.push_hit(hk_ov_r, Action::StartHotkeyCapture(HotkeyCaptureTarget::Overlay), true);
        }

        // Quick Presets row
        surf.draw_text("Quick Presets", Rect::new(c1.x + 15, c1.y + 36, 120, 24), self.fonts.sans_12_semi, theme::TEXT_PRIMARY, Align::Left);
        let preset_defs: [(u8, &str); 3] = [(0, "Esports Minimal"), (1, "Latency Focus"), (2, "Full Telemetry")];
        let mut px = c1.x + 140;
        for (pid, lbl) in preset_defs {
            let pr = Rect::new(px, c1.y + 34, 124, 26);
            draw_seg_pill(surf, &self.fonts, pr, lbl, false, hover_match(hover, pr));
            if pr.y >= scroll_area.y && pr.bottom() <= scroll_area.bottom() {
                self.push_hit(pr, Action::OverlayApplyPreset(pid), true);
            }
            px += 132;
        }

        // Visibility pills
        surf.draw_text("Display Mode", Rect::new(c1.x + 15, c1.y + 72, 120, 24), self.fonts.sans_12_semi, theme::TEXT_PRIMARY, Align::Left);
        let vis_opts = [OverlayVisibility::Off, OverlayVisibility::GamingOnly, OverlayVisibility::AlwaysOn];
        let mut px = c1.x + 140;
        for v in vis_opts {
            let pr = Rect::new(px, c1.y + 70, 108, 26);
            draw_seg_pill(surf, &self.fonts, pr, v.label(), ov.visibility == v, hover_match(hover, pr));
            if pr.y >= scroll_area.y && pr.bottom() <= scroll_area.bottom() {
                self.push_hit(pr, Action::OverlaySetVis(v), true);
            }
            px += 116;
        }

        // Layout pills
        surf.draw_text("HUD Layout", Rect::new(c1.x + 15, c1.y + 108, 120, 24), self.fonts.sans_12_semi, theme::TEXT_PRIMARY, Align::Left);
        let lay_opts = [OverlayLayout::HorizontalBar, OverlayLayout::VerticalHud, OverlayLayout::CompactPill];
        let mut px = c1.x + 140;
        for l in lay_opts {
            let pr = Rect::new(px, c1.y + 106, 118, 26);
            draw_seg_pill(surf, &self.fonts, pr, l.label(), ov.layout == l, hover_match(hover, pr));
            if pr.y >= scroll_area.y && pr.bottom() <= scroll_area.bottom() {
                self.push_hit(pr, Action::OverlaySetLayout(l), true);
            }
            px += 126;
        }

        // Anchor pills
        surf.draw_text("Screen Anchor", Rect::new(c1.x + 15, c1.y + 144, 120, 24), self.fonts.sans_12_semi, theme::TEXT_PRIMARY, Align::Left);
        let anc_opts = [
            OverlayAnchor::TopLeft,
            OverlayAnchor::TopCenter,
            OverlayAnchor::TopRight,
            OverlayAnchor::BottomLeft,
            OverlayAnchor::BottomRight,
            OverlayAnchor::Custom,
        ];
        let mut px = c1.x + 140;
        for a in anc_opts {
            let pr = Rect::new(px, c1.y + 142, 92, 26);
            draw_seg_pill(surf, &self.fonts, pr, a.label(), ov.anchor == a, hover_match(hover, pr));
            if pr.y >= scroll_area.y && pr.bottom() <= scroll_area.bottom() {
                self.push_hit(pr, Action::OverlaySetAnchor(a), true);
            }
            px += 98;
        }

        // Margin X & Margin Y steppers
        let mw = (c1.w - 170) / 2;
        surf.draw_text("Edge Margins", Rect::new(c1.x + 15, c1.y + 182, 120, 26), self.fonts.sans_12_semi, theme::TEXT_PRIMARY, Align::Left);
        self.paint_stepper_inline(
            surf,
            Rect::new(c1.x + 140, c1.y + 180, mw, 28),
            "Margin X",
            &format!("{}px", ov.margin_x),
            Action::OverlayStepMarginX(-8),
            Action::OverlayStepMarginX(8),
            scroll_area,
            hover,
        );
        self.paint_stepper_inline(
            surf,
            Rect::new(c1.x + 150 + mw, c1.y + 180, mw, 28),
            "Margin Y",
            &format!("{}px", ov.margin_y),
            Action::OverlayStepMarginY(-8),
            Action::OverlayStepMarginY(8),
            scroll_area,
            hover,
        );
        y = c1.bottom() + 12;

        // --- Card 2: Displayed Metrics (23 toggleable stats in 2 columns) ---
        let metrics_meta: [(u8, &str, bool); 23] = [
            (0, "Framerate / FPS (ETW, Admin)", ov.metrics.fps),
            (14, "1% Low FPS (Stutter Monitor)", ov.metrics.fps_1_low),
            (19, "0.1% Low FPS (Deep Micro-Stutter)", ov.metrics.fps_0_1_low),
            (15, "Frametime (ms)", ov.metrics.frametime),
            (20, "Frametime Sparkline Graph (Live)", ov.metrics.frametime_graph),
            (21, "PresentMode Flip Badge (iFLIP/cFLIP)", ov.metrics.present_mode),
            (22, "Bottleneck Coach (CPU/GPU/Thermal)", ov.metrics.bottleneck),
            (16, "Render Latency (ms, GPU Queue)", ov.metrics.render_latency),
            (17, "Input Latency (ms, Click-to-Frame)", ov.metrics.input_latency),
            (18, "Network Ping (ms, 1.1.1.1 ICMP)", ov.metrics.network_ping),
            (1, "CPU Clock (MHz)", ov.metrics.cpu_mhz),
            (2, "CPU Load (%)", ov.metrics.cpu_pct),
            (3, "CPU Thermal Cap", ov.metrics.cpu_cap),
            (4, "GPU Temperature (°C)", ov.metrics.gpu_temp),
            (5, "GPU Utilization (%)", ov.metrics.gpu_util),
            (6, "GPU Clock (MHz)", ov.metrics.gpu_clock),
            (7, "GPU Power (W)", ov.metrics.gpu_power),
            (8, "GPU VRAM Used", ov.metrics.gpu_vram),
            (9, "System RAM Used/Total", ov.metrics.ram),
            (10, "Active Game Name", ov.metrics.game_name),
            (11, "Session Duration Timer", ov.metrics.session_time),
            (12, "Thermal Guard Status", ov.metrics.thermal_status),
            (13, "System Clock (HH:MM)", ov.metrics.clock_time),
        ];

        let rows_n = ((metrics_meta.len() + 1) / 2) as i32;
        let c2_h = 44 + rows_n * 30 + 10;
        let c2 = Rect::new(scroll_area.x, y, scroll_area.w, c2_h);
        surf.fill_rounded_rect(c2, theme::RADIUS_CARD, theme::BG_CARD, Some(theme::BORDER));
        surf.draw_text("OVERLAY METRICS (TOGGLE EACH STAT ON / OFF)", Rect::new(c2.x + 15, c2.y + 12, 360, 15), self.fonts.sans_11_bold, theme::TEXT_MUTED, Align::Left);

        let col_w = (c2.w - 46) / 2;
        for (i, &(idx, label, on)) in metrics_meta.iter().enumerate() {
            let col = (i % 2) as i32;
            let row = (i / 2) as i32;
            let rx = c2.x + 15 + col * (col_w + 16);
            let ry = c2.y + 38 + row * 30;
            surf.draw_text(label, Rect::new(rx, ry, col_w - 50, 24), self.fonts.sans_12, theme::TEXT_PRIMARY, Align::Left);
            let sw = Rect::new(rx + col_w - 42, ry + 2, 38, 20);
            draw_switch(surf, sw, on);
            if sw.y >= scroll_area.y && sw.bottom() <= scroll_area.bottom() {
                self.push_hit(sw, Action::OverlayToggleMetric(idx), true);
            }
        }
        y = c2.bottom() + 12;

        // --- Card 3: Transparency & Styling ---
        let c3 = Rect::new(scroll_area.x, y, scroll_area.w, 224);
        surf.fill_rounded_rect(c3, theme::RADIUS_CARD, theme::BG_CARD, Some(theme::BORDER));
        surf.draw_text("TRANSPARENCY & VISUAL STYLING", Rect::new(c3.x + 15, c3.y + 12, 260, 15), self.fonts.sans_11_bold, theme::TEXT_MUTED, Align::Left);

        // Quick Transparent Mode toggle pill in top-right of card
        let tr_btn = Rect::new(c3.right() - 186, c3.y + 8, 170, 24);
        draw_seg_pill(
            surf,
            &self.fonts,
            tr_btn,
            if ov.bg_opacity == 0 { "Transparent Mode: ON" } else { "Make Fully Transparent" },
            ov.bg_opacity == 0,
            hover_match(hover, tr_btn),
        );
        if tr_btn.y >= scroll_area.y && tr_btn.bottom() <= scroll_area.bottom() {
            self.push_hit(tr_btn, Action::OverlayToggleTransparent, true);
        }

        // Steppers row 1 (2x2 grid for Bg Opacity, HUD Opacity, Font Size, Radius)
        let st_w = (c3.w - 40) / 2;
        self.paint_stepper_inline(
            surf,
            Rect::new(c3.x + 15, c3.y + 40, st_w, 28),
            "Bg Opacity",
            &format!("{}%", ov.bg_opacity),
            Action::OverlayStepOpacity(-10),
            Action::OverlayStepOpacity(10),
            scroll_area,
            hover,
        );
        self.paint_stepper_inline(
            surf,
            Rect::new(c3.x + 25 + st_w, c3.y + 40, st_w, 28),
            "HUD Opacity",
            &format!("{}%", ov.master_opacity),
            Action::OverlayStepMasterOpacity(-10),
            Action::OverlayStepMasterOpacity(10),
            scroll_area,
            hover,
        );
        self.paint_stepper_inline(
            surf,
            Rect::new(c3.x + 15, c3.y + 76, st_w, 28),
            "Font Size",
            &format!("{}px", ov.font_size),
            Action::OverlayStepFont(-1),
            Action::OverlayStepFont(1),
            scroll_area,
            hover,
        );
        self.paint_stepper_inline(
            surf,
            Rect::new(c3.x + 25 + st_w, c3.y + 76, st_w, 28),
            "Radius",
            &format!("{}px", ov.corner_radius),
            Action::OverlayStepRadius(-2),
            Action::OverlayStepRadius(2),
            scroll_area,
            hover,
        );

        // Style toggle pills row
        let style_pills: [(&str, bool, Action); 4] = [
            ("Monospace", ov.monospace, Action::OverlayToggleMono),
            ("Show Border", ov.show_border, Action::OverlayToggleBorder),
            ("Show Labels", ov.show_labels, Action::OverlayToggleLabels),
            (
                if ov.refresh_ms <= 1000 { "Refresh: 1s" } else { "Refresh: 2s" },
                ov.refresh_ms <= 1000,
                Action::OverlayToggleRefresh,
            ),
        ];
        let sp_w = (c3.w - 30 - 30) / 4;
        for (i, (lbl, on, act)) in style_pills.into_iter().enumerate() {
            let pr = Rect::new(c3.x + 15 + i as i32 * (sp_w + 10), c3.y + 120, sp_w, 28);
            draw_seg_pill(surf, &self.fonts, pr, lbl, on, hover_match(hover, pr));
            if pr.y >= scroll_area.y && pr.bottom() <= scroll_area.bottom() {
                self.push_hit(pr, act, true);
            }
        }

        // Accent color swatches row
        surf.draw_text("Accent Color", Rect::new(c3.x + 15, c3.y + 168, 110, 26), self.fonts.sans_12_semi, theme::TEXT_PRIMARY, Align::Left);
        let mut sx = c3.x + 130;
        for &(name, hex) in OVERLAY_ACCENT_PRESETS {
            let rgb = crate::config::parse_hex_rgb(hex, [22, 199, 132]);
            let col = Color::rgb(rgb[0], rgb[1], rgb[2]);
            let sr = Rect::new(sx, c3.y + 166, 92, 28);
            let sel = ov.accent_hex.eq_ignore_ascii_case(hex);
            surf.fill_rounded_rect(
                sr,
                8.0,
                if sel { col.with_alpha(44) } else { theme::BG_INSET },
                Some(if sel { col } else { theme::BORDER_STRONG }),
            );
            surf.fill_circle((sr.x + 14) as f32, (sr.y + 14) as f32, 5.0, col);
            surf.draw_text(
                name,
                Rect::new(sr.x + 24, sr.y, sr.w - 28, sr.h),
                self.fonts.sans_11_bold,
                if sel { theme::TEXT_PRIMARY } else { theme::TEXT_SECONDARY },
                Align::Left,
            );
            if sr.y >= scroll_area.y && sr.bottom() <= scroll_area.bottom() {
                self.push_hit(sr, Action::OverlaySetAccent(hex), true);
            }
            sx += 100;
        }

        surf.pop_clip(prev_c);
    }

    fn paint_crosshair_subtab(
        &mut self,
        surf: &mut Surface,
        eng: &FrameGuardiaEngine,
        area: Rect,
        hover: Option<Rect>,
    ) {
        let xh = &eng.config.crosshair;

        // Top right quick show/hide button
        let btn_xh = Rect::new(area.right() - 150, area.y, 150, 30);
        draw_button(
            surf,
            &self.fonts,
            btn_xh,
            if self.crosshair_preview_active { "Hide Crosshair" } else { "Show Crosshair" },
            self.crosshair_preview_active,
            hover_match(hover, btn_xh),
        );
        self.push_hit(btn_xh, Action::XhairPreviewToggle, true);

        let body = Rect::new(area.x, area.y + 40, area.w, area.h - 40);

        // Ensure PNG preview cache is synced if in PNG mode
        if xh.mode == CrosshairMode::Png && !xh.png_path.is_empty() {
            let need = self
                .preview_png
                .as_ref()
                .map(|p| p.path != xh.png_path || p.size != xh.png_size)
                .unwrap_or(true);
            if need {
                self.preview_png = crosshair::load_png_scaled(&xh.png_path, xh.png_size);
            }
        } else {
            self.preview_png = None;
        }

        // Top Card: Live Crosshair Preview + Mode/Visibility
        let top_card = Rect::new(body.x, body.y, body.w, 168);
        surf.fill_rounded_rect(top_card, theme::RADIUS_CARD, theme::BG_CARD, Some(theme::BORDER));

        // 136x136 live preview box on the left
        let prev_box = Rect::new(top_card.x + 16, top_card.y + 16, 136, 136);
        let bg_col = if self.xhair_preview_light_bg {
            Color::rgb(0xD8, 0xDF, 0xEA)
        } else {
            theme::BG_INSET
        };
        surf.fill_rounded_rect(prev_box, 12.0, bg_col, Some(theme::BORDER_STRONG));
        // Subtle center guide hairlines
        let g_col = if self.xhair_preview_light_bg {
            Color::rgba(0, 0, 0, 22)
        } else {
            Color::rgba(255, 255, 255, 14)
        };
        surf.fill_rect(Rect::new(prev_box.x + prev_box.w / 2, prev_box.y + 6, 1, prev_box.h - 12), g_col);
        surf.fill_rect(Rect::new(prev_box.x + 6, prev_box.y + prev_box.h / 2, prev_box.w - 12, 1), g_col);

        let old_clip = surf.push_clip(prev_box.inset(2));
        crosshair::paint_crosshair(
            surf,
            prev_box.x + prev_box.w / 2,
            prev_box.y + prev_box.h / 2,
            xh,
            self.preview_png.as_ref(),
        );
        surf.pop_clip(old_clip);

        // Backdrop toggle pill inside preview corner
        let bg_btn = Rect::new(prev_box.x + 8, prev_box.bottom() - 26, 62, 20);
        draw_seg_pill(
            surf,
            &self.fonts,
            bg_btn,
            if self.xhair_preview_light_bg { "Light" } else { "Dark" },
            false,
            hover_match(hover, bg_btn),
        );
        self.push_hit(bg_btn, Action::XhairPreviewBgToggle, true);

        // Right side of Top Card: Visibility + Crosshair Mode + Rebindable Hotkey
        let rx = prev_box.right() + 20;
        surf.draw_text(
            "CROSSHAIR OVERLAY (0.00% IN-GAME CPU)",
            Rect::new(rx, top_card.y + 14, 280, 16),
            self.fonts.sans_11_bold,
            theme::TEXT_MUTED,
            Align::Left,
        );
        let cap_xh = self.capturing_hotkey == Some(HotkeyCaptureTarget::Crosshair);
        let hk_xh_lbl = if cap_xh {
            "Press keys… (Esc)".to_string()
        } else {
            format!("Hotkey: {} (Rebind)", xh.hotkey)
        };
        let hk_xh_r = Rect::new(top_card.right() - 220, top_card.y + 9, 204, 24);
        draw_seg_pill(
            surf,
            &self.fonts,
            hk_xh_r,
            &hk_xh_lbl,
            cap_xh,
            hover_match(hover, hk_xh_r),
        );
        self.push_hit(hk_xh_r, Action::StartHotkeyCapture(HotkeyCaptureTarget::Crosshair), true);

        surf.draw_text("Display Mode", Rect::new(rx, top_card.y + 44, 110, 26), self.fonts.sans_12_semi, theme::TEXT_PRIMARY, Align::Left);
        let mut px = rx + 118;
        for v in [OverlayVisibility::Off, OverlayVisibility::GamingOnly, OverlayVisibility::AlwaysOn] {
            let pr = Rect::new(px, top_card.y + 42, 108, 26);
            draw_seg_pill(surf, &self.fonts, pr, v.label(), xh.visibility == v, hover_match(hover, pr));
            self.push_hit(pr, Action::XhairSetVis(v), true);
            px += 116;
        }

        surf.draw_text("Crosshair Type", Rect::new(rx, top_card.y + 84, 110, 26), self.fonts.sans_12_semi, theme::TEXT_PRIMARY, Align::Left);
        let mut px = rx + 118;
        for m in [CrosshairMode::Vector, CrosshairMode::Png] {
            let pr = Rect::new(px, top_card.y + 82, 130, 26);
            draw_seg_pill(surf, &self.fonts, pr, m.label(), xh.mode == m, hover_match(hover, pr));
            self.push_hit(pr, Action::XhairSetMode(m), true);
            px += 138;
        }

        // Opacity + Offset X/Y right inside top card bottom row
        let mini_w = (top_card.right() - rx - 32) / 3;
        self.paint_stepper_inline(
            surf,
            Rect::new(rx, top_card.y + 122, mini_w, 28),
            "Opacity",
            &format!("{}%", xh.opacity),
            Action::XhairStepOpacity(-10),
            Action::XhairStepOpacity(10),
            body,
            hover,
        );
        self.paint_stepper_inline(
            surf,
            Rect::new(rx + mini_w + 8, top_card.y + 122, mini_w, 28),
            "Offset X",
            &format!("{}", xh.offset_x),
            Action::XhairStepOffsetX(-1),
            Action::XhairStepOffsetX(1),
            body,
            hover,
        );
        self.paint_stepper_inline(
            surf,
            Rect::new(rx + (mini_w + 8) * 2, top_card.y + 122, mini_w, 28),
            "Offset Y",
            &format!("{}", xh.offset_y),
            Action::XhairStepOffsetY(-1),
            Action::XhairStepOffsetY(1),
            body,
            hover,
        );

        // Bottom Card: Vector Customizer OR Custom PNG Loader
        let bot_card = Rect::new(body.x, top_card.bottom() + 12, body.w, body.bottom() - top_card.bottom() - 12);
        surf.fill_rounded_rect(bot_card, theme::RADIUS_CARD, theme::BG_CARD, Some(theme::BORDER));

        if xh.mode == CrosshairMode::Png {
            surf.draw_text("CUSTOM PNG CROSSHAIR", Rect::new(bot_card.x + 16, bot_card.y + 14, 240, 16), self.fonts.sans_11_bold, theme::TEXT_MUTED, Align::Left);
            surf.draw_text(
                "Load any transparent 32-bit PNG reticle. Decoded once via Windows GDI+ and cached in <64 KB.",
                Rect::new(bot_card.x + 16, bot_card.y + 34, bot_card.w - 32, 18),
                self.fonts.sans_12,
                theme::TEXT_SECONDARY,
                Align::Left,
            );

            let path_box = Rect::new(bot_card.x + 16, bot_card.y + 66, bot_card.w - 250, 32);
            surf.fill_rounded_rect(path_box, 8.0, theme::BG_INSET, Some(theme::BORDER_STRONG));
            let display_path = if xh.png_path.is_empty() {
                "No PNG selected — click Browse PNG to load a crosshair image..."
            } else {
                &xh.png_path
            };
            surf.draw_text(
                display_path,
                path_box.inset(8),
                self.fonts.mono_11,
                if xh.png_path.is_empty() { theme::TEXT_MUTED } else { theme::TEXT_PRIMARY },
                Align::Left,
            );

            let btn_browse = Rect::new(path_box.right() + 10, bot_card.y + 66, 128, 32);
            let btn_clear = Rect::new(btn_browse.right() + 8, bot_card.y + 66, 72, 32);
            draw_button(surf, &self.fonts, btn_browse, "Browse PNG...", true, hover_match(hover, btn_browse));
            draw_button(surf, &self.fonts, btn_clear, "Clear", false, hover_match(hover, btn_clear));
            self.push_hit(btn_browse, Action::XhairBrowsePng, true);
            self.push_hit(btn_clear, Action::XhairClearPng, true);

            self.paint_stepper_inline(
                surf,
                Rect::new(bot_card.x + 16, bot_card.y + 116, 260, 30),
                "PNG Size",
                &format!("{}px", xh.png_size),
                Action::XhairStepPngSize(-4),
                Action::XhairStepPngSize(4),
                body,
                hover,
            );
        } else {
            surf.draw_text("VECTOR CROSSHAIR GEOMETRY & COLOR", Rect::new(bot_card.x + 16, bot_card.y + 14, 300, 16), self.fonts.sans_11_bold, theme::TEXT_MUTED, Align::Left);

            // 5 Shape pills
            surf.draw_text("Shape", Rect::new(bot_card.x + 16, bot_card.y + 42, 72, 26), self.fonts.sans_12_semi, theme::TEXT_PRIMARY, Align::Left);
            let mut sx = bot_card.x + 92;
            for sh in [
                CrosshairShape::Cross,
                CrosshairShape::Dot,
                CrosshairShape::CircleDot,
                CrosshairShape::TShape,
                CrosshairShape::DiagonalX,
            ] {
                let pr = Rect::new(sx, bot_card.y + 40, 114, 26);
                draw_seg_pill(surf, &self.fonts, pr, sh.label(), xh.shape == sh, hover_match(hover, pr));
                self.push_hit(pr, Action::XhairSetShape(sh), true);
                sx += 122;
            }

            // 6 Geometry Steppers (2 rows x 3 cols)
            let gw = (bot_card.w - 52) / 3;
            self.paint_stepper_inline(
                surf,
                Rect::new(bot_card.x + 16, bot_card.y + 82, gw, 28),
                "Length",
                &format!("{}px", xh.length),
                Action::XhairStepLen(-1),
                Action::XhairStepLen(1),
                body,
                hover,
            );
            self.paint_stepper_inline(
                surf,
                Rect::new(bot_card.x + 26 + gw, bot_card.y + 82, gw, 28),
                "Thickness",
                &format!("{}px", xh.thickness),
                Action::XhairStepThick(-1),
                Action::XhairStepThick(1),
                body,
                hover,
            );
            self.paint_stepper_inline(
                surf,
                Rect::new(bot_card.x + 36 + gw * 2, bot_card.y + 82, gw, 28),
                "Center Gap",
                &format!("{}px", xh.gap),
                Action::XhairStepGap(-1),
                Action::XhairStepGap(1),
                body,
                hover,
            );
            self.paint_stepper_inline(
                surf,
                Rect::new(bot_card.x + 16, bot_card.y + 118, gw, 28),
                "Dot Radius",
                &format!("{}px", xh.dot_radius),
                Action::XhairStepDotR(-1),
                Action::XhairStepDotR(1),
                body,
                hover,
            );
            self.paint_stepper_inline(
                surf,
                Rect::new(bot_card.x + 26 + gw, bot_card.y + 118, gw, 28),
                "Circle R",
                &format!("{}px", xh.circle_radius),
                Action::XhairStepCircleR(-1),
                Action::XhairStepCircleR(1),
                body,
                hover,
            );
            self.paint_stepper_inline(
                surf,
                Rect::new(bot_card.x + 36 + gw * 2, bot_card.y + 118, gw, 28),
                "Outline",
                &format!("{}px", xh.outline_thickness),
                Action::XhairStepOutlineT(-1),
                Action::XhairStepOutlineT(1),
                body,
                hover,
            );

            // Toggle pills: Center Dot, Black Outline, Hide on ADS (RMB), Hide in Menus (Cursor), Monitor
            let b_dot = Rect::new(bot_card.x + 16, bot_card.y + 160, 102, 28);
            let b_out = Rect::new(b_dot.right() + 6, bot_card.y + 160, 102, 28);
            let b_ads = Rect::new(b_out.right() + 6, bot_card.y + 160, 146, 28);
            let b_cur = Rect::new(b_ads.right() + 6, bot_card.y + 160, 160, 28);
            let mon_cnt = crosshair::monitor_count();
            let mon_lbl = if xh.monitor_index == 0 {
                format!("Mon 1/{mon_cnt} (Pri)")
            } else {
                format!("Mon {}/{mon_cnt}", xh.monitor_index + 1)
            };
            let b_mon = Rect::new(b_cur.right() + 6, bot_card.y + 160, 118, 28);
            draw_seg_pill(surf, &self.fonts, b_dot, "Center Dot", xh.center_dot, hover_match(hover, b_dot));
            draw_seg_pill(surf, &self.fonts, b_out, "Outline", xh.outline, hover_match(hover, b_out));
            draw_seg_pill(surf, &self.fonts, b_ads, "Hide ADS (RMB)", xh.hide_on_ads, hover_match(hover, b_ads));
            draw_seg_pill(surf, &self.fonts, b_cur, "Hide on Cursor", xh.hide_on_cursor, hover_match(hover, b_cur));
            draw_seg_pill(surf, &self.fonts, b_mon, &mon_lbl, xh.monitor_index > 0, hover_match(hover, b_mon));
            self.push_hit(b_dot, Action::XhairToggleDot, true);
            self.push_hit(b_out, Action::XhairToggleOutline, true);
            self.push_hit(b_ads, Action::XhairToggleHideOnAds, true);
            self.push_hit(b_cur, Action::XhairToggleHideOnCursor, true);
            self.push_hit(b_mon, Action::XhairCycleMonitor, true);

            // 6 High-Contrast Esports Color Swatches
            surf.draw_text("Color", Rect::new(bot_card.x + 16, bot_card.y + 206, 68, 28), self.fonts.sans_12_semi, theme::TEXT_PRIMARY, Align::Left);
            let mut cx = bot_card.x + 88;
            for &(name, hex) in CROSSHAIR_COLOR_PRESETS {
                let rgb = crate::config::parse_hex_rgb(hex, [0, 255, 102]);
                let col = Color::rgb(rgb[0], rgb[1], rgb[2]);
                let sr = Rect::new(cx, bot_card.y + 204, 96, 28);
                let sel = xh.color_hex.eq_ignore_ascii_case(hex);
                surf.fill_rounded_rect(
                    sr,
                    8.0,
                    if sel { col.with_alpha(44) } else { theme::BG_INSET },
                    Some(if sel { col } else { theme::BORDER_STRONG }),
                );
                surf.fill_circle((sr.x + 14) as f32, (sr.y + 14) as f32, 5.0, col);
                surf.draw_text(
                    name,
                    Rect::new(sr.x + 24, sr.y, sr.w - 28, sr.h),
                    self.fonts.sans_11_bold,
                    if sel { theme::TEXT_PRIMARY } else { theme::TEXT_SECONDARY },
                    Align::Left,
                );
                self.push_hit(sr, Action::XhairSetColor(hex), true);
                cx += 104;
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn paint_stepper_inline(
        &mut self,
        surf: &mut Surface,
        r: Rect,
        label: &str,
        val: &str,
        dec: Action,
        inc: Action,
        clip: Rect,
        hover: Option<Rect>,
    ) {
        surf.fill_rounded_rect(r, 8.0, theme::BG_INSET, Some(theme::BORDER));
        surf.draw_text(label, Rect::new(r.x + 10, r.y, 82, r.h), self.fonts.sans_11, theme::TEXT_SECONDARY, Align::Left);
        let btn_inc = Rect::new(r.right() - 28, r.y + 3, 24, 24);
        let btn_dec = Rect::new(btn_inc.x - 76, r.y + 3, 24, 24);
        let val_r = Rect::new(btn_dec.right() + 2, r.y, 48, r.h);

        surf.fill_rounded_rect(btn_dec, 6.0, if hover_match(hover, btn_dec) { theme::BG_PILL_HOVER } else { theme::BG_PILL }, Some(theme::BORDER_STRONG));
        surf.draw_text("−", btn_dec, self.fonts.sans_13_semi, theme::TEXT_PRIMARY, Align::Center);

        surf.draw_text(val, val_r, self.fonts.mono_11, theme::EMERALD_BRIGHT, Align::Center);

        surf.fill_rounded_rect(btn_inc, 6.0, if hover_match(hover, btn_inc) { theme::BG_PILL_HOVER } else { theme::BG_PILL }, Some(theme::BORDER_STRONG));
        surf.draw_text("+", btn_inc, self.fonts.sans_13_semi, theme::TEXT_PRIMARY, Align::Center);

        if r.y >= clip.y && r.bottom() <= clip.bottom() {
            self.push_hit(btn_dec, dec, true);
            self.push_hit(btn_inc, inc, true);
        }
    }

    fn paint_automation(
        &mut self,
        surf: &mut Surface,
        eng: &FrameGuardiaEngine,
        area: Rect,
        hover: Option<Rect>,
    ) {
        let cfg = &eng.config;

        surf.draw_text(
            "Native FrameGuardia CPU, core & thermal automation — zero-injection user-mode APIs & auto-restored on exit (scroll for more).",
            Rect::new(area.x, area.y + 4, area.w, 18),
            self.fonts.sans_12,
            theme::TEXT_SECONDARY,
            Align::Left,
        );

        let scroll_area = Rect::new(area.x, area.y + 28, area.w, area.h - 28);
        let prev_c = surf.push_clip(scroll_area);
        let mut y = scroll_area.y - self.scroll_automation;

        // Card 1: Native Priority & Hybrid Core Engine
        let opt_rows: [(&str, &str, bool, Action); 7] = [
            (
                "Boost Active Game to High Priority",
                "Elevates running game to HIGH_PRIORITY_CLASS and restores cleanly on exit",
                cfg.auto_boost_game_priority,
                Action::ToggleAutoBoostPriority,
            ),
            (
                "Dynamic Spike Guard CPU Restrainer",
                "Auto-restrains any background process spiking CPU during gameplay, then releases it",
                cfg.spike_guard_enabled,
                Action::ToggleSpikeGuard,
            ),
            (
                "Core Unparking & Hybrid P-Core Scheduling",
                "Unparks 100% of P/E cores (AC & DC) and directs foreground game threads to P-cores",
                cfg.pcore_scheduling,
                Action::TogglePCoreScheduling,
            ),
            (
                "EcoQoS (E-Cores) & Low I/O for Background Apps",
                "Steers browsers, Discord & restrained apps onto E-cores with Low I/O during play",
                cfg.eco_qos_background,
                Action::ToggleEcoQos,
            ),
            (
                "Steer Games to P-Cores / AMD 3D V-Cache CCD (Windows CPU Sets)",
                "Uses Windows SetProcessDefaultCpuSets for Intel Hybrid P-Cores & AMD X3D V-Cache CCDs",
                cfg.pcore_pin_game,
                Action::TogglePCorePin,
            ),
            (
                "Windows Timer Resolution Boost (0.5 ms Frame Pacing)",
                "Tightens OS timer resolution during gaming to cut stutter & scheduling jitter",
                cfg.timer_resolution_boost,
                Action::ToggleTimerBoost,
            ),
            (
                "IFEO High-Priority Registry (For Anti-Cheat Protected Games)",
                "Registers Windows launch-time High Priority for configured game .exes (Admin, reversible)",
                cfg.ifeo_high_priority,
                Action::ToggleIfeoHighPrio,
            ),
        ];

        let row_h = 48;
        let c0_h = 34 + opt_rows.len() as i32 * row_h + 6;
        let c0 = Rect::new(scroll_area.x, y, scroll_area.w, c0_h);
        surf.fill_rounded_rect(c0, theme::RADIUS_CARD, theme::BG_CARD, Some(theme::BORDER));
        surf.draw_text(
            "GAME PRIORITY & HYBRID CORE ENGINE",
            Rect::new(c0.x + 15, c0.y + 11, c0.w - 30, 15),
            self.fonts.sans_11_bold,
            theme::EMERALD_BRIGHT,
            Align::Left,
        );

        let mut ry = c0.y + 32;
        for (i, (title, sub, val, act)) in opt_rows.into_iter().enumerate() {
            if i > 0 {
                surf.fill_rect(Rect::new(c0.x + 15, ry, c0.w - 30, 1), theme::BORDER);
            }
            surf.draw_text(title, Rect::new(c0.x + 15, ry + 6, c0.w - 230, 18), self.fonts.sans_12_semi, theme::TEXT_PRIMARY, Align::Left);
            surf.draw_text(sub, Rect::new(c0.x + 15, ry + 25, c0.w - 230, 16), self.fonts.sans_11, theme::TEXT_SECONDARY, Align::Left);

            if i == 1 {
                // Inline Spike Guard CPU % threshold stepper
                self.paint_stepper_inline(
                    surf,
                    Rect::new(c0.right() - 216, ry + 10, 150, 26),
                    "Spike",
                    &format!("{}%", cfg.spike_guard_cpu_threshold),
                    Action::StepSpikeGuardThresh(-2),
                    Action::StepSpikeGuardThresh(2),
                    scroll_area,
                    hover,
                );
            }

            let sw = Rect::new(c0.right() - 54, ry + 14, 38, 20);
            draw_switch(surf, sw, val);
            if sw.y >= scroll_area.y && sw.bottom() <= scroll_area.bottom() {
                self.push_hit(sw, act, true);
            }
            ry += row_h;
        }
        y = c0.bottom() + 12;

        // Card 2: Gaming Automation & Cleanup (5 rows)
        let rows: [(&str, &str, bool, Action, Option<(&str, Action)>); 5] = [
            (
                "Auto-switch to Cool & Steady Power Plan",
                "Enforces thermal MHz ceiling & active cooling while any game is running",
                cfg.auto_switch_power_plan,
                Action::ToggleAutoPower,
                None,
            ),
            (
                "Auto-tame Background CPU Hogs",
                "Drops browsers, Discord, SearchIndexer, and overlays to BelowNormal during play",
                cfg.auto_tame_background,
                Action::ToggleAutoTame,
                None,
            ),
            (
                "Auto-Cool Step-Down on Thermal Throttle",
                "Lowers CPU MHz ceiling by 200 MHz on sustained throttling, then restores when cool",
                cfg.auto_cool_step_down,
                Action::ToggleAutoCool,
                None,
            ),
            (
                "Auto-Purge Standby RAM on Game Start & Exit",
                "Clears cached standby pages between sessions to prevent frame hitching",
                cfg.auto_purge_standby_ram,
                Action::ToggleAutoRam,
                None,
            ),
            (
                "Auto-clean Windows Temp & %TEMP% on Game Start",
                "Safely deletes stale files in C:\\Windows\\Temp & %TEMP% when a game launches",
                cfg.auto_clean_temp,
                Action::ToggleAutoCleanTemp,
                Some(("Clean Now", Action::CleanTempNow)),
            ),
        ];

        let c1_h = 34 + rows.len() as i32 * row_h + 6;
        let c1 = Rect::new(scroll_area.x, y, scroll_area.w, c1_h);
        surf.fill_rounded_rect(c1, theme::RADIUS_CARD, theme::BG_CARD, Some(theme::BORDER));
        surf.draw_text("GAMING AUTOMATION & CLEANUP", Rect::new(c1.x + 15, c1.y + 11, 240, 15), self.fonts.sans_11_bold, theme::TEXT_MUTED, Align::Left);

        let mut ry = c1.y + 32;
        for (i, (title, sub, val, act, extra)) in rows.into_iter().enumerate() {
            if i > 0 {
                surf.fill_rect(Rect::new(c1.x + 15, ry, c1.w - 30, 1), theme::BORDER);
            }
            surf.draw_text(title, Rect::new(c1.x + 15, ry + 6, c1.w - 190, 18), self.fonts.sans_12_semi, theme::TEXT_PRIMARY, Align::Left);
            surf.draw_text(sub, Rect::new(c1.x + 15, ry + 25, c1.w - 190, 16), self.fonts.sans_11, theme::TEXT_SECONDARY, Align::Left);

            if let Some((btn_lbl, btn_act)) = extra {
                let br = Rect::new(c1.right() - 146, ry + 11, 82, 24);
                let hov = hover_match(hover, br);
                surf.fill_rounded_rect(br, 7.0, if hov { theme::BG_PILL_HOVER } else { theme::BG_PILL }, Some(theme::BORDER_STRONG));
                surf.draw_text(btn_lbl, br, self.fonts.sans_11_bold, theme::TEXT_PRIMARY, Align::Center);
                if br.y >= scroll_area.y && br.bottom() <= scroll_area.bottom() {
                    self.push_hit(br, btn_act, true);
                }
            }

            let sw = Rect::new(c1.right() - 54, ry + 14, 38, 20);
            draw_switch(surf, sw, val);
            if sw.y >= scroll_area.y && sw.bottom() <= scroll_area.bottom() {
                self.push_hit(sw, act, true);
            }
            ry += row_h;
        }
        y = c1.bottom() + 12;

        // Card 3: Safe Windows Gaming Health Audit (Zero Sketchy Tweaks)
        let audit_items = &eng.health_audit;
        let c2_h = 38 + (audit_items.len() as i32) * 46 + 8;
        let c2 = Rect::new(scroll_area.x, y, scroll_area.w, c2_h);
        surf.fill_rounded_rect(c2, theme::RADIUS_CARD, theme::BG_CARD, Some(theme::BORDER));
        surf.draw_text(
            "WINDOWS GAMING HEALTH AUDIT (SAFE · REVERSIBLE)",
            Rect::new(c2.x + 15, c2.y + 11, 380, 15),
            self.fonts.sans_11_bold,
            theme::CYAN,
            Align::Left,
        );
        let rescan_r = Rect::new(c2.right() - 88, c2.y + 7, 74, 22);
        draw_seg_pill(
            surf,
            &self.fonts,
            rescan_r,
            "Re-scan",
            false,
            hover_match(hover, rescan_r),
        );
        if rescan_r.y >= scroll_area.y && rescan_r.bottom() <= scroll_area.bottom() {
            self.push_hit(rescan_r, Action::HealthRefresh, true);
        }

        let mut ay = c2.y + 34;
        for (i, item) in audit_items.iter().enumerate() {
            if i > 0 {
                surf.fill_rect(Rect::new(c2.x + 15, ay, c2.w - 30, 1), theme::BORDER);
            }
            let (badge_txt, badge_col) = match item.status {
                HealthStatus::Optimal => ("OPTIMAL", theme::EMERALD_BRIGHT),
                HealthStatus::Info => ("INFO", theme::CYAN),
                HealthStatus::Warning => ("CHECK", theme::AMBER),
            };
            surf.fill_circle((c2.x + 22) as f32, (ay + 15) as f32, 3.5, badge_col);
            surf.draw_text(
                item.title,
                Rect::new(c2.x + 34, ay + 5, c2.w - 230, 18),
                self.fonts.sans_12_semi,
                theme::TEXT_PRIMARY,
                Align::Left,
            );
            surf.draw_text(
                &item.detail,
                Rect::new(c2.x + 34, ay + 23, c2.w - 230, 16),
                self.fonts.sans_11,
                theme::TEXT_SECONDARY,
                Align::Left,
            );

            let br_status = Rect::new(c2.right() - 82, ay + 12, 68, 22);
            surf.fill_rounded_rect(
                br_status,
                6.0,
                badge_col.with_alpha(26),
                Some(badge_col.with_alpha(96)),
            );
            surf.draw_text(
                badge_txt,
                br_status,
                self.fonts.sans_11_bold,
                badge_col,
                Align::Center,
            );

            if let Some(lbl) = item.toggle_label {
                let act_r = Rect::new(br_status.x - 96, ay + 11, 88, 24);
                let hov = hover_match(hover, act_r);
                surf.fill_rounded_rect(
                    act_r,
                    7.0,
                    if hov { theme::BG_PILL_HOVER } else { theme::BG_PILL },
                    Some(theme::BORDER_STRONG),
                );
                surf.draw_text(
                    lbl,
                    act_r,
                    self.fonts.sans_11_bold,
                    theme::TEXT_PRIMARY,
                    Align::Center,
                );
                if act_r.y >= scroll_area.y && act_r.bottom() <= scroll_area.bottom() {
                    self.push_hit(act_r, Action::HealthToggle(item.id), true);
                }
            }
            ay += 46;
        }

        surf.pop_clip(prev_c);
    }

    fn paint_sessions(
        &mut self,
        surf: &mut Surface,
        eng: &FrameGuardiaEngine,
        area: Rect,
        hover: Option<Rect>,
    ) {
        let recs = &eng.sessions.records;
        if self.compare_a_idx.map(|i| i >= recs.len()).unwrap_or(false) {
            self.compare_a_idx = None;
        }
        if self.compare_b_idx.map(|i| i >= recs.len()).unwrap_or(false) {
            self.compare_b_idx = None;
        }
        if self.compare_a_idx.is_none() && recs.len() >= 2 {
            self.compare_a_idx = Some(1);
            self.compare_b_idx = Some(0);
        }

        surf.draw_text(
            "Automatic per-session ETW & thermal history — pick any two runs (A vs B) to prove FPS & thermal gains.",
            Rect::new(area.x, area.y + 4, area.w - 250, 18),
            self.fonts.sans_12,
            theme::TEXT_SECONDARY,
            Align::Left,
        );
        let btn_snap = Rect::new(area.right() - 236, area.y, 132, 26);
        let btn_clr = Rect::new(area.right() - 96, area.y, 96, 26);
        draw_seg_pill(
            surf,
            &self.fonts,
            btn_snap,
            "Save Snapshot",
            eng.last_snapshot.active_game.is_some(),
            hover_match(hover, btn_snap),
        );
        draw_seg_pill(
            surf,
            &self.fonts,
            btn_clr,
            "Clear All",
            false,
            hover_match(hover, btn_clr),
        );
        self.push_hit(btn_snap, Action::SessionSaveSnapshot, true);
        self.push_hit(btn_clr, Action::SessionClearAll, true);

        // Card 1: A/B Benchmark Comparator
        let ab_r = Rect::new(area.x, area.y + 34, area.w, 132);
        surf.fill_rounded_rect(ab_r, theme::RADIUS_CARD, theme::BG_CARD, Some(theme::BORDER_EMERALD));
        surf.draw_text(
            "A / B SESSION COMPARATOR (B RELATIVE TO BASELINE A)",
            Rect::new(ab_r.x + 15, ab_r.y + 11, ab_r.w - 30, 15),
            self.fonts.sans_11_bold,
            theme::EMERALD_BRIGHT,
            Align::Left,
        );

        if let (Some(ia), Some(ib)) = (self.compare_a_idx, self.compare_b_idx) {
            if let (Some(a), Some(b)) = (recs.get(ia), recs.get(ib)) {
                let d = SessionDiff::compare(a, b);
                let hdr = format!(
                    "A: {} ({} · {})   vs   B: {} ({} · {})",
                    a.game_name,
                    if a.optimized { "FrameGuardia" } else { "Stock" },
                    a.timestamp_label,
                    b.game_name,
                    if b.optimized { "FrameGuardia" } else { "Stock" },
                    b.timestamp_label,
                );
                surf.draw_text(
                    &hdr,
                    Rect::new(ab_r.x + 15, ab_r.y + 30, ab_r.w - 30, 18),
                    self.fonts.sans_12_semi,
                    theme::TEXT_PRIMARY,
                    Align::Left,
                );

                let tiles: [(&str, String, Color); 6] = [
                    (
                        "Avg FPS",
                        d.fps_delta_pct
                            .map(|p| format!("{:+.1}%", p))
                            .unwrap_or_else(|| "--".into()),
                        match d.fps_delta_pct {
                            Some(p) if p >= 0.5 => theme::EMERALD_BRIGHT,
                            Some(p) if p <= -0.5 => theme::RED,
                            _ => theme::TEXT_SECONDARY,
                        },
                    ),
                    (
                        "1% Low",
                        d.low1_delta_pct
                            .map(|p| format!("{:+.1}%", p))
                            .unwrap_or_else(|| "--".into()),
                        match d.low1_delta_pct {
                            Some(p) if p >= 0.5 => theme::EMERALD_BRIGHT,
                            Some(p) if p <= -0.5 => theme::RED,
                            _ => theme::TEXT_SECONDARY,
                        },
                    ),
                    (
                        "0.1% Low",
                        d.low01_delta_pct
                            .map(|p| format!("{:+.1}%", p))
                            .unwrap_or_else(|| "--".into()),
                        match d.low01_delta_pct {
                            Some(p) if p >= 0.5 => theme::EMERALD_BRIGHT,
                            Some(p) if p <= -0.5 => theme::RED,
                            _ => theme::TEXT_SECONDARY,
                        },
                    ),
                    (
                        "Frametime",
                        d.ft_delta_ms
                            .map(|m| format!("{:+.1} ms", m))
                            .unwrap_or_else(|| "--".into()),
                        match d.ft_delta_ms {
                            Some(m) if m <= -0.2 => theme::EMERALD_BRIGHT,
                            Some(m) if m >= 0.2 => theme::RED,
                            _ => theme::TEXT_SECONDARY,
                        },
                    ),
                    (
                        "Peak GPU",
                        if a.peak_gpu_temp_c > 0 && b.peak_gpu_temp_c > 0 {
                            format!("{:+}°C", d.temp_delta_c)
                        } else {
                            "--".into()
                        },
                        if d.temp_delta_c < 0 {
                            theme::EMERALD_BRIGHT
                        } else if d.temp_delta_c > 0 {
                            theme::AMBER
                        } else {
                            theme::TEXT_SECONDARY
                        },
                    ),
                    (
                        "Stutters",
                        format!("{:+}", d.stutter_delta),
                        if d.stutter_delta < 0 {
                            theme::EMERALD_BRIGHT
                        } else if d.stutter_delta > 0 {
                            theme::RED
                        } else {
                            theme::TEXT_SECONDARY
                        },
                    ),
                ];

                let gap = 8;
                let tw = (ab_r.w - 30 - gap * 5) / 6;
                for (k, (lbl, val, col)) in tiles.iter().enumerate() {
                    let tr = Rect::new(ab_r.x + 15 + k as i32 * (tw + gap), ab_r.y + 56, tw, 60);
                    surf.fill_rounded_rect(tr, 8.0, theme::BG_INSET, Some(theme::BORDER));
                    surf.draw_text(
                        lbl,
                        Rect::new(tr.x + 6, tr.y + 8, tr.w - 12, 14),
                        self.fonts.sans_11,
                        theme::TEXT_MUTED,
                        Align::Center,
                    );
                    surf.draw_text(
                        val,
                        Rect::new(tr.x + 6, tr.y + 26, tr.w - 12, 24),
                        self.fonts.sans_14_bold,
                        *col,
                        Align::Center,
                    );
                }
            }
        } else {
            surf.draw_text(
                "Play at least two sessions (≥ 15s each) — or click [A] and [B] below — to compare Stock vs. FrameGuardia.",
                Rect::new(ab_r.x + 15, ab_r.y + 54, ab_r.w - 30, 22),
                self.fonts.sans_12,
                theme::TEXT_MUTED,
                Align::Left,
            );
        }

        // Card 2: Recorded Sessions List
        let list_r = Rect::new(area.x, ab_r.bottom() + 12, area.w, area.bottom() - ab_r.bottom() - 12);
        surf.fill_rounded_rect(list_r, theme::RADIUS_CARD, theme::BG_CARD, Some(theme::BORDER));
        surf.draw_text(
            &format!("RECORDED GAMING SESSIONS ({})", recs.len()),
            Rect::new(list_r.x + 15, list_r.y + 11, 280, 15),
            self.fonts.sans_11_bold,
            theme::TEXT_MUTED,
            Align::Left,
        );

        let body = Rect::new(list_r.x + 10, list_r.y + 34, list_r.w - 20, list_r.h - 42);
        let prev_c = surf.push_clip(body);
        if recs.is_empty() {
            surf.draw_text(
                "No sessions recorded yet. Launch any detected game for 15+ seconds and FrameGuardia will log your FPS, 1%/0.1% lows, PresentMode, and peak GPU temp automatically.",
                Rect::new(body.x + 8, body.y + 16, body.w - 16, 40),
                self.fonts.sans_12,
                theme::TEXT_MUTED,
                Align::Left,
            );
        } else {
            let row_h = 56;
            let mut y = body.y - self.scroll_sessions;
            for (i, rec) in recs.iter().enumerate() {
                let r = Rect::new(body.x, y, body.w, row_h - 6);
                if r.bottom() >= body.y && r.y <= body.bottom() {
                    let is_a = self.compare_a_idx == Some(i);
                    let is_b = self.compare_b_idx == Some(i);
                    let brd = if is_b {
                        theme::BORDER_EMERALD
                    } else if is_a {
                        theme::CYAN.with_alpha(120)
                    } else {
                        theme::BORDER
                    };
                    surf.fill_rounded_rect(r, 9.0, theme::BG_INSET, Some(brd));

                    let mode_col = if rec.optimized { theme::EMERALD_BRIGHT } else { theme::AMBER };
                    surf.fill_circle((r.x + 14) as f32, (r.y + 16) as f32, 3.5, mode_col);
                    surf.draw_text(
                        &format!(
                            "{}  ·  {}  ·  {}",
                            rec.game_name,
                            fmt_duration(rec.duration_secs),
                            rec.timestamp_label
                        ),
                        Rect::new(r.x + 24, r.y + 6, r.w - 150, 18),
                        self.fonts.sans_12_semi,
                        theme::TEXT_PRIMARY,
                        Align::Left,
                    );

                    let fps_part = if rec.avg_fps > 0.5 {
                        format!(
                            "Avg {:.0} FPS · 1%L {:.0} · 0.1%L {:.0} · {} stutters · {}",
                            rec.avg_fps, rec.avg_1_low, rec.avg_0_1_low, rec.stutters, rec.present_mode
                        )
                    } else {
                        format!("ETW inactive · Cap {}", format_mhz(rec.cpu_cap_mhz))
                    };
                    let therm_part = if rec.peak_gpu_temp_c > 0 {
                        format!(" · Peak {}°C · {} steps", rec.peak_gpu_temp_c, rec.thermal_step_downs)
                    } else {
                        format!(" · Avg {} MHz", rec.avg_cpu_mhz)
                    };
                    let bnd_tag = if !rec.dominant_bottleneck.is_empty() && rec.dominant_bottleneck != "--" {
                        format!(" · {}", rec.dominant_bottleneck)
                    } else {
                        String::new()
                    };
                    surf.draw_text(
                        &format!("{fps_part}{therm_part}{bnd_tag}"),
                        Rect::new(r.x + 24, r.y + 26, r.w - 150, 16),
                        self.fonts.mono_11,
                        theme::TEXT_SECONDARY,
                        Align::Left,
                    );

                    let ba = Rect::new(r.right() - 102, r.y + 12, 44, 26);
                    let bb = Rect::new(r.right() - 52, r.y + 12, 44, 26);
                    draw_seg_pill(surf, &self.fonts, ba, "A", is_a, hover_match(hover, ba));
                    draw_seg_pill(surf, &self.fonts, bb, "B", is_b, hover_match(hover, bb));
                    if ba.y >= body.y && ba.bottom() <= body.bottom() {
                        self.push_hit(ba, Action::SessionPickA(i), true);
                        self.push_hit(bb, Action::SessionPickB(i), true);
                    }
                }
                y += row_h;
            }
        }
        surf.pop_clip(prev_c);
    }

    fn paint_settings(
        &mut self,
        surf: &mut Surface,
        eng: &FrameGuardiaEngine,
        area: Rect,
        hover: Option<Rect>,
    ) {
        let cfg = &eng.config;
        let upd = self.updater.snapshot();

        surf.draw_text(
            "Application preferences, thermal safety thresholds, and in-app GitHub Releases updater.",
            Rect::new(area.x, area.y + 4, area.w, 18),
            self.fonts.sans_12,
            theme::TEXT_SECONDARY,
            Align::Left,
        );

        let scroll_area = Rect::new(area.x, area.y + 28, area.w, area.h - 28);
        let prev_c = surf.push_clip(scroll_area);
        let mut y = scroll_area.y - self.scroll_settings;
        let row_h = 48;

        // Card 1: Software Updates (GitHub)
        let is_avail = matches!(upd.phase, UpdatePhase::Available(_));
        let is_dl = matches!(upd.phase, UpdatePhase::Downloading { .. });
        let cu_h = if is_avail || is_dl { 176 } else { 154 };
        let cu = Rect::new(scroll_area.x, y, scroll_area.w, cu_h);
        let cu_border = if is_avail || is_dl {
            theme::BORDER_EMERALD
        } else {
            theme::BORDER
        };
        surf.fill_rounded_rect(cu, theme::RADIUS_CARD, theme::BG_CARD, Some(cu_border));
        surf.draw_text(
            "SOFTWARE UPDATES (GITHUB)",
            Rect::new(cu.x + 15, cu.y + 11, 240, 15),
            self.fonts.sans_11_bold,
            theme::EMERALD_BRIGHT,
            Align::Left,
        );

        let (pill_txt, pill_col, headline, subline, release_url) = match &upd.phase {
            UpdatePhase::Idle => (
                "READY",
                theme::CYAN,
                format!("Installed: FrameGuardia v{CURRENT_VERSION}"),
                format!("Checks github.com/{REPO_SLUG} for newer releases"),
                REPO_RELEASES_URL.to_string(),
            ),
            UpdatePhase::Checking => (
                "CHECKING",
                theme::CYAN,
                "Checking GitHub Releases...".to_string(),
                format!("Contacting github.com/{REPO_SLUG} over TLS"),
                REPO_RELEASES_URL.to_string(),
            ),
            UpdatePhase::UpToDate { latest_tag } => (
                "UP TO DATE",
                theme::EMERALD_BRIGHT,
                format!("You're on the latest version (v{CURRENT_VERSION})"),
                format!("Latest GitHub release: {latest_tag}"),
                REPO_RELEASES_URL.to_string(),
            ),
            UpdatePhase::Available(rel) => {
                let sz = if rel.asset_size > 0 {
                    format!(" · {:.1} MB", rel.asset_size as f64 / (1024.0 * 1024.0))
                } else {
                    String::new()
                };
                let date = if rel.published_date.is_empty() {
                    String::new()
                } else {
                    format!(" ({})", rel.published_date)
                };
                (
                    "UPDATE AVAILABLE",
                    theme::EMERALD_BRIGHT,
                    format!("{} is ready to update{date}{sz}", rel.title),
                    rel.summary.clone(),
                    rel.html_url.clone(),
                )
            }
            UpdatePhase::Downloading {
                release,
                downloaded,
                total,
            } => {
                let pct = if *total > 0 {
                    ((*downloaded as f64 / *total as f64) * 100.0).clamp(0.0, 100.0)
                } else {
                    0.0
                };
                let dl_mb = *downloaded as f64 / (1024.0 * 1024.0);
                let tot_mb = *total as f64 / (1024.0 * 1024.0);
                (
                    "DOWNLOADING",
                    theme::EMERALD_BRIGHT,
                    format!("Downloading FrameGuardia {}...", release.tag),
                    if *total > 0 {
                        format!("{pct:.0}% · {dl_mb:.2} / {tot_mb:.2} MB — will launch updater automatically")
                    } else {
                        format!("{dl_mb:.2} MB downloaded...")
                    },
                    release.html_url.clone(),
                )
            }
            UpdatePhase::Launching { tag } => (
                "UPDATING",
                theme::EMERALD_BRIGHT,
                format!("Launching FrameGuardia {tag} updater..."),
                "Restoring normal mode and handing off to the updater".to_string(),
                REPO_RELEASES_URL.to_string(),
            ),
            UpdatePhase::Error(err) => (
                "CHECK FAILED",
                theme::AMBER,
                format!("Update check failed (current: v{CURRENT_VERSION})"),
                err.clone(),
                REPO_RELEASES_URL.to_string(),
            ),
        };

        // Status pill top-right
        let pill_w = (surf.measure_text(pill_txt, self.fonts.sans_11_bold).0 + 22).max(78);
        let st_pill = Rect::new(cu.right() - pill_w - 15, cu.y + 9, pill_w, 20);
        surf.fill_rounded_rect(
            st_pill,
            10.0,
            pill_col.with_alpha(30),
            Some(pill_col.with_alpha(110)),
        );
        surf.draw_text(pill_txt, st_pill, self.fonts.sans_11_bold, pill_col, Align::Center);

        surf.draw_text(
            &headline,
            Rect::new(cu.x + 15, cu.y + 36, cu.w - 260, 20),
            self.fonts.sans_13_semi,
            theme::TEXT_PRIMARY,
            Align::Left,
        );
        surf.draw_text(
            &subline,
            Rect::new(cu.x + 15, cu.y + 57, cu.w - 260, 17),
            self.fonts.sans_11,
            theme::TEXT_SECONDARY,
            Align::Left,
        );

        // Action buttons on right side of update card
        let btn_sec = Rect::new(cu.right() - 110, cu.y + 42, 95, 28);
        let hov_sec = hover_match(hover, btn_sec);
        surf.fill_rounded_rect(
            btn_sec,
            8.0,
            if hov_sec { theme::BG_PILL_HOVER } else { theme::BG_PILL },
            Some(theme::BORDER_STRONG),
        );
        surf.draw_text(
            "GitHub",
            btn_sec,
            self.fonts.sans_11_bold,
            theme::TEXT_PRIMARY,
            Align::Center,
        );
        if btn_sec.y >= scroll_area.y && btn_sec.bottom() <= scroll_area.bottom() {
            self.push_hit(btn_sec, Action::OpenReleaseUrl(release_url), true);
        }

        let btn_pri = Rect::new(btn_sec.x - 146, cu.y + 42, 138, 28);
        match &upd.phase {
            UpdatePhase::Available(_) => {
                let hov = hover_match(hover, btn_pri);
                surf.fill_rounded_rect(
                    btn_pri,
                    8.0,
                    if hov { theme::EMERALD_HOVER } else { theme::EMERALD_BRIGHT },
                    None,
                );
                surf.draw_text(
                    "Download & Update",
                    btn_pri,
                    self.fonts.sans_11_bold,
                    theme::TEXT_EMERALD_INK,
                    Align::Center,
                );
                if btn_pri.y >= scroll_area.y && btn_pri.bottom() <= scroll_area.bottom() {
                    self.push_hit(btn_pri, Action::DownloadInstallUpdate, true);
                }
            }
            UpdatePhase::Checking | UpdatePhase::Downloading { .. } | UpdatePhase::Launching { .. } => {
                surf.fill_rounded_rect(btn_pri, 8.0, theme::BG_INSET, Some(theme::BORDER));
                surf.draw_text(
                    if is_dl { "Downloading..." } else { "Working..." },
                    btn_pri,
                    self.fonts.sans_11_bold,
                    theme::TEXT_MUTED,
                    Align::Center,
                );
            }
            _ => {
                let hov = hover_match(hover, btn_pri);
                surf.fill_rounded_rect(
                    btn_pri,
                    8.0,
                    if hov { theme::EMERALD.with_alpha(52) } else { theme::EMERALD.with_alpha(30) },
                    Some(theme::BORDER_EMERALD),
                );
                surf.draw_text(
                    "Check for Updates",
                    btn_pri,
                    self.fonts.sans_11_bold,
                    theme::EMERALD_BRIGHT,
                    Align::Center,
                );
                if btn_pri.y >= scroll_area.y && btn_pri.bottom() <= scroll_area.bottom() {
                    self.push_hit(btn_pri, Action::CheckUpdates, true);
                }
            }
        }

        // Progress bar when downloading (or subtle spacer when update available)
        if let UpdatePhase::Downloading {
            downloaded, total, ..
        } = &upd.phase
        {
            let bar = Rect::new(cu.x + 15, cu.y + 84, cu.w - 30, 8);
            surf.fill_rounded_rect(bar, 4.0, theme::BG_TRACK, None);
            let frac = if *total > 0 {
                (*downloaded as f32 / *total as f32).clamp(0.02, 1.0)
            } else {
                0.25
            };
            let fill_w = ((bar.w as f32) * frac).round() as i32;
            surf.fill_rounded_rect(Rect::new(bar.x, bar.y, fill_w.max(8), bar.h), 4.0, theme::EMERALD_BRIGHT, None);
        }

        // Auto-check toggle row at bottom of update card
        let auto_y = cu.bottom() - 50;
        surf.fill_rect(Rect::new(cu.x + 15, auto_y, cu.w - 30, 1), theme::BORDER);
        surf.draw_text(
            "Automatically Check for GitHub Updates on Startup",
            Rect::new(cu.x + 15, auto_y + 7, cu.w - 110, 18),
            self.fonts.sans_12_semi,
            theme::TEXT_PRIMARY,
            Align::Left,
        );
        surf.draw_text(
            "Quietly checks once on launch and notifies inside Settings when a new release drops",
            Rect::new(cu.x + 15, auto_y + 26, cu.w - 110, 16),
            self.fonts.sans_11,
            theme::TEXT_SECONDARY,
            Align::Left,
        );
        let sw_upd = Rect::new(cu.right() - 54, auto_y + 15, 38, 20);
        draw_switch(surf, sw_upd, cfg.auto_check_updates);
        if sw_upd.y >= scroll_area.y && sw_upd.bottom() <= scroll_area.bottom() {
            self.push_hit(sw_upd, Action::ToggleAutoCheckUpdates, true);
        }
        y = cu.bottom() + 12;

        // Card 2: General App Settings (moved from Automation)
        let app_rows: [(&str, &str, bool, Action, Option<(&str, Action)>); 2] = [
            (
                "Start with Windows (Silent Tray Mode, Admin)",
                "Runs pure native Rust daemon in tray (<1 MB RAM, <0.1% CPU)",
                eng.autostart_enabled,
                Action::ToggleAutoStart,
                None,
            ),
            (
                "Show Animated Optimization Toast on Game Start",
                "Displays a smooth non-focus-stealing FrameGuardia notification when optimizing",
                cfg.show_optimization_toast,
                Action::ToggleShowToast,
                Some(("Test Toast", Action::TestToast)),
            ),
        ];

        let c_app_h = 34 + app_rows.len() as i32 * row_h + 6;
        let c_app = Rect::new(scroll_area.x, y, scroll_area.w, c_app_h);
        surf.fill_rounded_rect(c_app, theme::RADIUS_CARD, theme::BG_CARD, Some(theme::BORDER));
        surf.draw_text(
            "GENERAL APP SETTINGS",
            Rect::new(c_app.x + 15, c_app.y + 11, 220, 15),
            self.fonts.sans_11_bold,
            theme::TEXT_MUTED,
            Align::Left,
        );

        let mut ry = c_app.y + 32;
        for (i, (title, sub, val, act, extra)) in app_rows.into_iter().enumerate() {
            if i > 0 {
                surf.fill_rect(Rect::new(c_app.x + 15, ry, c_app.w - 30, 1), theme::BORDER);
            }
            surf.draw_text(title, Rect::new(c_app.x + 15, ry + 6, c_app.w - 190, 18), self.fonts.sans_12_semi, theme::TEXT_PRIMARY, Align::Left);
            surf.draw_text(sub, Rect::new(c_app.x + 15, ry + 25, c_app.w - 190, 16), self.fonts.sans_11, theme::TEXT_SECONDARY, Align::Left);

            if let Some((btn_lbl, btn_act)) = extra {
                let br = Rect::new(c_app.right() - 146, ry + 11, 82, 24);
                let hov = hover_match(hover, br);
                surf.fill_rounded_rect(br, 7.0, if hov { theme::BG_PILL_HOVER } else { theme::BG_PILL }, Some(theme::BORDER_STRONG));
                surf.draw_text(btn_lbl, br, self.fonts.sans_11_bold, theme::TEXT_PRIMARY, Align::Center);
                if br.y >= scroll_area.y && br.bottom() <= scroll_area.bottom() {
                    self.push_hit(br, btn_act, true);
                }
            }

            let sw = Rect::new(c_app.right() - 54, ry + 14, 38, 20);
            draw_switch(surf, sw, val);
            if sw.y >= scroll_area.y && sw.bottom() <= scroll_area.bottom() {
                self.push_hit(sw, act, true);
            }
            ry += row_h;
        }
        y = c_app.bottom() + 12;

        // Card 3: Thermal Thresholds (moved from Automation)
        let c2 = Rect::new(scroll_area.x, y, scroll_area.w, 134);
        surf.fill_rounded_rect(c2, theme::RADIUS_CARD, theme::BG_CARD, Some(theme::BORDER));
        surf.draw_text("THERMAL THRESHOLDS", Rect::new(c2.x + 15, c2.y + 11, 200, 15), self.fonts.sans_11_bold, theme::TEXT_MUTED, Align::Left);

        let r1y = c2.y + 34;
        surf.draw_text("GPU Hot Threshold (°C)", Rect::new(c2.x + 15, r1y + 4, c2.w - 220, 18), self.fonts.sans_12_semi, theme::TEXT_PRIMARY, Align::Left);
        surf.draw_text("Trigger thermal guard alert & step-down above this temperature", Rect::new(c2.x + 15, r1y + 23, c2.w - 220, 16), self.fonts.sans_11, theme::TEXT_SECONDARY, Align::Left);
        self.paint_stepper_inline(
            surf,
            Rect::new(c2.right() - 186, r1y + 7, 170, 30),
            "Limit",
            &format!("{}°C", cfg.gpu_hot_threshold_c),
            Action::StepGpuHot(-1),
            Action::StepGpuHot(1),
            scroll_area,
            hover,
        );

        let r2y = r1y + 48;
        surf.fill_rect(Rect::new(c2.x + 15, r2y - 2, c2.w - 30, 1), theme::BORDER);
        surf.draw_text("CPU Throttle Detection Floor (MHz)", Rect::new(c2.x + 15, r2y + 4, c2.w - 220, 18), self.fonts.sans_12_semi, theme::TEXT_PRIMARY, Align::Left);
        surf.draw_text("Alert if CPU clock drops below this floor while a game is loaded", Rect::new(c2.x + 15, r2y + 23, c2.w - 220, 16), self.fonts.sans_11, theme::TEXT_SECONDARY, Align::Left);
        self.paint_stepper_inline(
            surf,
            Rect::new(c2.right() - 186, r2y + 7, 170, 30),
            "Floor",
            &format!("{}", cfg.cpu_throttle_mhz_threshold),
            Action::StepCpuFloor(-50),
            Action::StepCpuFloor(50),
            scroll_area,
            hover,
        );
        y = c2.bottom() + 12;

        // Card 4: About FrameGuardia & Config Folder
        let c3 = Rect::new(scroll_area.x, y, scroll_area.w, 68);
        surf.fill_rounded_rect(c3, theme::RADIUS_CARD, theme::BG_CARD, Some(theme::BORDER));
        surf.draw_brand_logo(Rect::new(c3.x + 15, c3.y + 16, 36, 36), theme::EMERALD_BRIGHT, true);
        surf.draw_text(
            &format!("FrameGuardia v{CURRENT_VERSION}  ·  Native Rust & Win32"),
            Rect::new(c3.x + 62, c3.y + 16, c3.w - 230, 18),
            self.fonts.sans_12_semi,
            theme::TEXT_PRIMARY,
            Align::Left,
        );
        let cfg_path = AppConfig::config_path();
        surf.draw_text(
            &format!("Config: {}", cfg_path.display()),
            Rect::new(c3.x + 62, c3.y + 36, c3.w - 230, 16),
            self.fonts.mono_11,
            theme::TEXT_MUTED,
            Align::Left,
        );
        let btn_cfg = Rect::new(c3.right() - 146, c3.y + 20, 130, 28);
        let hov_cfg = hover_match(hover, btn_cfg);
        surf.fill_rounded_rect(
            btn_cfg,
            8.0,
            if hov_cfg { theme::BG_PILL_HOVER } else { theme::BG_PILL },
            Some(theme::BORDER_STRONG),
        );
        surf.draw_text(
            "Open Config Folder",
            btn_cfg,
            self.fonts.sans_11_bold,
            theme::TEXT_PRIMARY,
            Align::Center,
        );
        if btn_cfg.y >= scroll_area.y && btn_cfg.bottom() <= scroll_area.bottom() {
            self.push_hit(btn_cfg, Action::OpenConfigFolder, true);
        }

        surf.pop_clip(prev_c);
    }

    fn paint_modal(&mut self, surf: &mut Surface, hover: Option<Rect>) {
        let mw = 460;
        let mh = 368;
        let mx = (self.width - mw) / 2;
        let my = (self.height - mh) / 2;
        let mr = Rect::new(mx, my, mw, mh);

        // Subtle drop shadow + modal card
        surf.fill_rounded_rect(
            Rect::new(mx + 4, my + 8, mw, mh),
            16.0,
            Color::rgba(0, 0, 0, 140),
            None,
        );
        surf.fill_rounded_rect(mr, 14.0, theme::BG_CARD, Some(theme::BORDER_STRONG));

        let title = if self.modal == ModalMode::Custom {
            "Add Custom Game Profile"
        } else {
            "Pick From Running Applications"
        };
        surf.draw_text(title, Rect::new(mx + 20, my + 16, mw - 64, 24), self.fonts.sans_14_bold, theme::TEXT_PRIMARY, Align::Left);

        let btn_x = Rect::new(mr.right() - 40, my + 14, 26, 26);
        if hover_match(hover, btn_x) {
            surf.fill_rounded_rect(btn_x, 7.0, theme::RED.with_alpha(56), None);
        }
        surf.draw_text("×", btn_x, self.fonts.sans_14_bold, theme::TEXT_SECONDARY, Align::Center);
        self.push_hit(btn_x, Action::CloseModal, true);

        // Modal Tabs
        let t_cust = Rect::new(mx + 20, my + 52, (mw - 48) / 2, 30);
        let t_pick = Rect::new(t_cust.right() + 8, my + 52, (mw - 48) / 2, 30);
        draw_seg_pill(surf, &self.fonts, t_cust, "Custom .exe", self.modal == ModalMode::Custom, hover_match(hover, t_cust));
        draw_seg_pill(surf, &self.fonts, t_pick, "Pick Running App", self.modal == ModalMode::Picker, hover_match(hover, t_pick));
        self.push_hit(t_cust, Action::OpenModal(true), true);
        self.push_hit(t_pick, Action::OpenModal(false), true);

        if self.modal == ModalMode::Custom {
            let fields = [
                ("Game Name", my + 98),
                ("Executable Name (supports * wildcard)", my + 162),
                ("Custom CPU Cap MHz (optional)", my + 226),
            ];
            for (lbl, fy) in fields {
                surf.draw_text(lbl, Rect::new(mx + 20, fy, mw - 40, 18), self.fonts.sans_11_bold, theme::TEXT_SECONDARY, Align::Left);
                surf.fill_rounded_rect(Rect::new(mx + 20, fy + 20, mw - 40, 30), 8.0, theme::BG_INSET, Some(theme::BORDER_STRONG));
            }

            let btn_save = Rect::new(mr.right() - 124, mr.bottom() - 48, 104, 32);
            let btn_cancel = Rect::new(btn_save.x - 92, mr.bottom() - 48, 84, 32);
            draw_button(surf, &self.fonts, btn_cancel, "Cancel", false, hover_match(hover, btn_cancel));
            draw_button(surf, &self.fonts, btn_save, "Save Game", true, hover_match(hover, btn_save));
            self.push_hit(btn_cancel, Action::CloseModal, true);
            self.push_hit(btn_save, Action::ModalConfirmAdd, true);
        } else {
            let list_r = Rect::new(mx + 20, my + 94, mw - 40, mh - 114);
            surf.fill_rounded_rect(list_r, 10.0, theme::BG_INSET, Some(theme::BORDER));
            if self.picker_procs.is_empty() {
                surf.draw_text("No user applications detected.", list_r, self.fonts.sans_12, theme::TEXT_MUTED, Align::Center);
            } else {
                let prev_c = surf.push_clip(list_r.inset(4));
                let mut py = list_r.y + 6 - self.scroll_picker;
                let proc_count = self.picker_procs.len();
                for i in 0..proc_count {
                    if py + 44 >= list_r.y && py <= list_r.bottom() {
                        let rr = Rect::new(list_r.x + 6, py, list_r.w - 12, 42);
                        surf.fill_rounded_rect(rr, 8.0, theme::BG_CARD, Some(theme::BORDER));
                        let (lbl, is_lib, ram_mb, path_s) = {
                            let p = &self.picker_procs[i];
                            let lbl = if p.is_library_game {
                                format!("{}  [GAME]", p.exe)
                            } else {
                                p.exe.clone()
                            };
                            (lbl, p.is_library_game, p.ram_mb, p.path.clone())
                        };
                        surf.draw_text(
                            &lbl,
                            Rect::new(rr.x + 10, rr.y + 5, rr.w - 80, 17),
                            self.fonts.sans_12_semi,
                            if is_lib { theme::EMERALD_BRIGHT } else { theme::TEXT_PRIMARY },
                            Align::Left,
                        );
                        surf.draw_text(
                            &format!("{:.0} MB · {}", ram_mb, path_s),
                            Rect::new(rr.x + 10, rr.y + 22, rr.w - 80, 15),
                            self.fonts.sans_11,
                            theme::TEXT_MUTED,
                            Align::Left,
                        );
                        let add_b = Rect::new(rr.right() - 60, rr.y + 8, 52, 26);
                        draw_button(surf, &self.fonts, add_b, "Add", false, hover_match(hover, add_b));
                        if add_b.y >= list_r.y && add_b.bottom() <= list_r.bottom() {
                            self.push_hit(add_b, Action::ModalPickProc(i), true);
                        }
                    }
                    py += 48;
                }
                surf.pop_clip(prev_c);
            }
        }
    }

    fn handle_click(&mut self, x: i32, y: i32) {
        let hit = self.hits.iter().rev().find(|h| h.rect.contains(x, y)).cloned();
        let Some(hit) = hit else {
            if self.capturing_hotkey.take().is_some() {
                self.repaint();
            }
            return;
        };
        if !matches!(hit.action, Action::StartHotkeyCapture(_)) {
            self.capturing_hotkey = None;
        }

        match hit.action {
            Action::DragWindow => unsafe {
                ReleaseCapture();
                SendMessageW(self.hwnd, WM_NCLBUTTONDOWN, HTCAPTION as WPARAM, 0);
            },
            Action::Minimize => unsafe {
                ShowWindow(self.hwnd, SW_MINIMIZE);
            },
            Action::HideToTray => unsafe {
                DestroyWindow(self.hwnd);
            },
            Action::ExitApp => unsafe {
                PostMessageW(self.host_hwnd, WM_UI_EXIT_APP, 0, 0);
            },
            Action::SwitchTab(tab) => {
                self.active_tab = tab;
                self.sync_edit_positions();
                self.repaint();
            }
            Action::ToggleGamingMode => {
                let toast = if let Ok(mut eng) = self.engine.lock() {
                    eng.toggle_manual_gaming_mode()
                } else {
                    None
                };
                if let Some(t) = toast {
                    self.dispatch_toast(t);
                }
                self.notify_overlay_sync();
                self.repaint();
            }
            Action::PurgeRam => {
                if let Ok(mut eng) = self.engine.lock() {
                    eng.purge_ram_now();
                }
                self.repaint();
            }
            Action::CleanTempNow => {
                if let Ok(mut eng) = self.engine.lock() {
                    eng.clean_temp_now();
                }
                self.repaint();
            }
            Action::TestToast => {
                self.dispatch_toast(ToastPayload {
                    title: "Optimizing for Game Session".into(),
                    subtitle: "Cap Active · Temp & Standby RAM Cleaned".into(),
                    accent_emerald: true,
                });
            }
            Action::SliderTrack(rect) => {
                self.dragging_slider = Some(rect);
                let (min_m, max_m) = self
                    .engine
                    .lock()
                    .map(|e| {
                        let s = e.cpu_scale();
                        (s.min_mhz, s.max_slider_mhz)
                    })
                    .unwrap_or((2400, 3800));
                self.slider_preview_mhz = Some(slider_x_to_mhz(rect, x, min_m, max_m));
                unsafe {
                    SetCapture(self.hwnd);
                }
                self.repaint();
            }
            Action::SetPresetMhz(mhz) => {
                if let Ok(mut eng) = self.engine.lock() {
                    eng.set_target_mhz(mhz);
                }
                self.notify_overlay_sync();
                self.repaint();
            }
            Action::OpenModal(custom) => {
                self.modal = if custom { ModalMode::Custom } else { ModalMode::Picker };
                self.scroll_picker = 0;
                if !custom {
                    if let Ok(eng) = self.engine.lock() {
                        self.picker_procs = eng.list_running_processes();
                    }
                }
                self.sync_edit_positions();
                if custom {
                    unsafe {
                        SetFocus(self.edit_modal_name);
                    }
                }
                self.repaint();
            }
            Action::CloseModal => {
                self.modal = ModalMode::Closed;
                self.sync_edit_positions();
                self.repaint();
            }
            Action::ModalConfirmAdd => {
                let name = read_edit_text(self.edit_modal_name);
                let exe = read_edit_text(self.edit_modal_exe);
                let mhz_s = read_edit_text(self.edit_modal_mhz);
                if !exe.trim().is_empty() {
                    let cap = mhz_s.trim().parse::<u32>().ok().filter(|&v| v >= 1600);
                    if let Ok(mut eng) = self.engine.lock() {
                        eng.add_game(name, exe, cap);
                    }
                    set_edit_text(self.edit_modal_name, "");
                    set_edit_text(self.edit_modal_exe, "");
                    set_edit_text(self.edit_modal_mhz, "");
                    self.modal = ModalMode::Closed;
                    self.sync_edit_positions();
                    self.repaint();
                }
            }
            Action::ModalPickProc(idx) => {
                if let Some(p) = self.picker_procs.get(idx).cloned() {
                    let nice = p.exe.strip_suffix(".exe").or_else(|| p.exe.strip_suffix(".EXE")).unwrap_or(&p.exe).to_string();
                    if let Ok(mut eng) = self.engine.lock() {
                        eng.add_game(nice, p.exe, None);
                    }
                    self.modal = ModalMode::Closed;
                    self.sync_edit_positions();
                    self.repaint();
                }
            }
            Action::ToggleAutoDetectLib => {
                if let Ok(mut eng) = self.engine.lock() {
                    eng.config.auto_detect_library_games = !eng.config.auto_detect_library_games;
                    eng.save_config();
                }
                self.repaint();
            }
            Action::ToggleGameEnabled(id) => {
                if let Ok(mut eng) = self.engine.lock() {
                    eng.toggle_game_enabled(&id);
                }
                self.repaint();
            }
            Action::CycleGameCap(id) => {
                if let Ok(mut eng) = self.engine.lock() {
                    eng.cycle_game_cap(&id);
                }
                self.repaint();
            }
            Action::CycleGameCoreMode(id) => {
                if let Ok(mut eng) = self.engine.lock() {
                    eng.cycle_game_core_mode(&id);
                }
                self.repaint();
            }
            Action::CycleGameArchetype(id) => {
                if let Ok(mut eng) = self.engine.lock() {
                    eng.cycle_game_archetype(&id);
                }
                self.repaint();
            }
            Action::DeleteGame(id) => {
                if let Ok(mut eng) = self.engine.lock() {
                    eng.delete_game(&id);
                }
                self.repaint();
            }
            Action::AddHogSubmit => {
                let txt = read_edit_text(self.edit_hog);
                if !txt.trim().is_empty() {
                    if let Ok(mut eng) = self.engine.lock() {
                        eng.add_background_hog(txt);
                    }
                    set_edit_text(self.edit_hog, "");
                    self.repaint();
                }
            }
            Action::RemoveHog(exe) => {
                if let Ok(mut eng) = self.engine.lock() {
                    eng.remove_background_hog(&exe);
                }
                self.repaint();
            }
            Action::ToggleAutoPower => {
                if let Ok(mut eng) = self.engine.lock() {
                    eng.config.auto_switch_power_plan = !eng.config.auto_switch_power_plan;
                    eng.save_config();
                }
                self.repaint();
            }
            Action::ToggleAutoBoostPriority => {
                if let Ok(mut eng) = self.engine.lock() {
                    eng.config.auto_boost_game_priority = !eng.config.auto_boost_game_priority;
                    eng.save_config();
                }
                self.repaint();
            }
            Action::ToggleSpikeGuard => {
                if let Ok(mut eng) = self.engine.lock() {
                    eng.config.spike_guard_enabled = !eng.config.spike_guard_enabled;
                    eng.save_config();
                }
                self.repaint();
            }
            Action::StepSpikeGuardThresh(d) => {
                if let Ok(mut eng) = self.engine.lock() {
                    eng.config.spike_guard_cpu_threshold =
                        ((eng.config.spike_guard_cpu_threshold as i32) + d).clamp(3, 30) as u32;
                    eng.save_config();
                }
                self.repaint();
            }
            Action::TogglePCoreScheduling => {
                if let Ok(mut eng) = self.engine.lock() {
                    eng.config.pcore_scheduling = !eng.config.pcore_scheduling;
                    eng.save_config();
                }
                self.repaint();
            }
            Action::ToggleEcoQos => {
                if let Ok(mut eng) = self.engine.lock() {
                    eng.config.eco_qos_background = !eng.config.eco_qos_background;
                    eng.save_config();
                }
                self.repaint();
            }
            Action::TogglePCorePin => {
                if let Ok(mut eng) = self.engine.lock() {
                    eng.config.pcore_pin_game = !eng.config.pcore_pin_game;
                    eng.save_config();
                }
                self.repaint();
            }
            Action::ToggleTimerBoost => {
                if let Ok(mut eng) = self.engine.lock() {
                    eng.config.timer_resolution_boost = !eng.config.timer_resolution_boost;
                    eng.save_config();
                }
                self.repaint();
            }
            Action::ToggleIfeoHighPrio => {
                if let Ok(mut eng) = self.engine.lock() {
                    eng.toggle_ifeo_high_priority();
                }
                self.repaint();
            }
            Action::ToggleAutoTame => {
                if let Ok(mut eng) = self.engine.lock() {
                    eng.config.auto_tame_background = !eng.config.auto_tame_background;
                    eng.save_config();
                }
                self.repaint();
            }
            Action::ToggleAutoCool => {
                if let Ok(mut eng) = self.engine.lock() {
                    eng.config.auto_cool_step_down = !eng.config.auto_cool_step_down;
                    eng.save_config();
                }
                self.repaint();
            }
            Action::ToggleAutoRam => {
                if let Ok(mut eng) = self.engine.lock() {
                    eng.config.auto_purge_standby_ram = !eng.config.auto_purge_standby_ram;
                    eng.save_config();
                }
                self.repaint();
            }
            Action::ToggleAutoCleanTemp => {
                if let Ok(mut eng) = self.engine.lock() {
                    eng.config.auto_clean_temp = !eng.config.auto_clean_temp;
                    let on = eng.config.auto_clean_temp;
                    eng.save_config();
                    eng.log("info", format!("Auto-clean Temp & %TEMP% on game start: {}", if on { "ON" } else { "OFF" }));
                }
                self.repaint();
            }
            Action::ToggleShowToast => {
                if let Ok(mut eng) = self.engine.lock() {
                    eng.config.show_optimization_toast = !eng.config.show_optimization_toast;
                    eng.save_config();
                }
                self.repaint();
            }
            Action::ToggleAutoStart => {
                if let Ok(mut eng) = self.engine.lock() {
                    let next = !eng.autostart_enabled;
                    eng.set_autostart_enabled(next);
                }
                self.repaint();
            }
            Action::ToggleAutoCheckUpdates => {
                if let Ok(mut eng) = self.engine.lock() {
                    eng.config.auto_check_updates = !eng.config.auto_check_updates;
                    eng.save_config();
                }
                self.repaint();
            }
            Action::CheckUpdates => {
                self.updater.check_async(self.host_hwnd, false);
                self.repaint();
            }
            Action::DownloadInstallUpdate => {
                self.updater.download_and_install_async(self.host_hwnd);
                self.repaint();
            }
            Action::OpenReleaseUrl(url) => {
                updater::open_url(&url);
            }
            Action::OpenConfigFolder => {
                let p = AppConfig::config_path();
                if let Some(dir) = p.parent() {
                    updater::open_folder(dir);
                }
            }
            Action::StepGpuHot(d) => {
                if let Ok(mut eng) = self.engine.lock() {
                    eng.config.gpu_hot_threshold_c =
                        ((eng.config.gpu_hot_threshold_c as i32) + d).clamp(65, 95) as u32;
                    eng.save_config();
                }
                self.notify_overlay_sync();
                self.repaint();
            }
            Action::StepCpuFloor(d) => {
                if let Ok(mut eng) = self.engine.lock() {
                    eng.config.cpu_throttle_mhz_threshold =
                        ((eng.config.cpu_throttle_mhz_threshold as i32) + d).clamp(1600, 3500) as u32;
                    eng.save_config();
                }
                self.repaint();
            }
            Action::OverlaySub(sub) => {
                self.overlay_sub = sub;
                self.scroll_overlay = 0;
                self.repaint();
            }
            Action::OverlaySetVis(v) => {
                if let Ok(mut eng) = self.engine.lock() {
                    eng.update_overlay(|o| o.visibility = v);
                }
                self.notify_overlay_sync();
                self.repaint();
            }
            Action::OverlaySetLayout(l) => {
                if let Ok(mut eng) = self.engine.lock() {
                    eng.update_overlay(|o| o.layout = l);
                }
                self.notify_overlay_sync();
                self.repaint();
            }
            Action::OverlaySetAnchor(a) => {
                if let Ok(mut eng) = self.engine.lock() {
                    eng.update_overlay(|o| o.anchor = a);
                }
                self.notify_overlay_sync();
                self.repaint();
            }
            Action::OverlayToggleDrag => {
                self.overlay_drag_unlocked = !self.overlay_drag_unlocked;
                unsafe {
                    PostMessageW(self.host_hwnd, WM_UI_TOGGLE_OVERLAY_DRAG, 0, 0);
                }
                self.repaint();
            }
            Action::OverlayPreviewToggle => {
                if let Ok(mut eng) = self.engine.lock() {
                    self.overlay_preview_active = eng.toggle_overlay_manual();
                }
                self.notify_overlay_sync();
                self.repaint();
            }
            Action::OverlayApplyPreset(pid) => {
                if let Ok(mut eng) = self.engine.lock() {
                    eng.update_overlay(|o| {
                        let m = &mut o.metrics;
                        match pid {
                            0 => {
                                // Esports Minimal: transparent floating FPS, 1%L, Input Latency, Ping
                                o.layout = OverlayLayout::CompactPill;
                                o.bg_opacity = 0;
                                o.show_border = false;
                                m.fps = true; m.fps_1_low = true; m.fps_0_1_low = false;
                                m.frametime = false; m.frametime_graph = false; m.present_mode = false;
                                m.render_latency = false; m.input_latency = true; m.network_ping = true;
                                m.cpu_mhz = false; m.cpu_pct = false; m.cpu_cap = false;
                                m.gpu_temp = true; m.gpu_util = false; m.gpu_clock = false;
                                m.gpu_power = false; m.gpu_vram = false; m.ram = false;
                                m.game_name = false; m.session_time = false; m.thermal_status = false; m.clock_time = false;
                            }
                            1 => {
                                // Latency Focus
                                o.layout = OverlayLayout::HorizontalBar;
                                o.bg_opacity = 78;
                                o.show_border = true;
                                m.fps = true; m.fps_1_low = true; m.fps_0_1_low = true;
                                m.frametime = true; m.frametime_graph = true; m.present_mode = true;
                                m.render_latency = true; m.input_latency = true; m.network_ping = true;
                                m.cpu_mhz = true; m.cpu_pct = false; m.cpu_cap = false;
                                m.gpu_temp = true; m.gpu_util = false; m.gpu_clock = false;
                                m.gpu_power = false; m.gpu_vram = false; m.ram = false;
                                m.game_name = false; m.session_time = false; m.thermal_status = true; m.clock_time = false;
                            }
                            _ => {
                                // Full Telemetry
                                o.layout = OverlayLayout::VerticalHud;
                                o.bg_opacity = 85;
                                o.show_border = true;
                                m.fps = true; m.fps_1_low = true; m.fps_0_1_low = true;
                                m.frametime = true; m.frametime_graph = true; m.present_mode = true;
                                m.render_latency = true; m.input_latency = true; m.network_ping = true;
                                m.cpu_mhz = true; m.cpu_pct = true; m.cpu_cap = true;
                                m.gpu_temp = true; m.gpu_util = true; m.gpu_clock = true;
                                m.gpu_power = true; m.gpu_vram = true; m.ram = true;
                                m.game_name = true; m.session_time = true; m.thermal_status = true; m.clock_time = true;
                            }
                        }
                    });
                }
                self.notify_overlay_sync();
                self.repaint();
            }
            Action::OverlayToggleTransparent => {
                if let Ok(mut eng) = self.engine.lock() {
                    eng.update_overlay(|o| {
                        if o.bg_opacity == 0 {
                            o.bg_opacity = 82;
                            o.show_border = true;
                        } else {
                            o.bg_opacity = 0;
                            o.show_border = false;
                        }
                    });
                }
                self.notify_overlay_sync();
                self.repaint();
            }
            Action::OverlayToggleMetric(idx) => {
                if let Ok(mut eng) = self.engine.lock() {
                    eng.update_overlay(|o| {
                        let m = &mut o.metrics;
                        match idx {
                            0 => m.fps = !m.fps,
                            1 => m.cpu_mhz = !m.cpu_mhz,
                            2 => m.cpu_pct = !m.cpu_pct,
                            3 => m.cpu_cap = !m.cpu_cap,
                            4 => m.gpu_temp = !m.gpu_temp,
                            5 => m.gpu_util = !m.gpu_util,
                            6 => m.gpu_clock = !m.gpu_clock,
                            7 => m.gpu_power = !m.gpu_power,
                            8 => m.gpu_vram = !m.gpu_vram,
                            9 => m.ram = !m.ram,
                            10 => m.game_name = !m.game_name,
                            11 => m.session_time = !m.session_time,
                            12 => m.thermal_status = !m.thermal_status,
                            13 => m.clock_time = !m.clock_time,
                            14 => m.fps_1_low = !m.fps_1_low,
                            15 => m.frametime = !m.frametime,
                            16 => m.render_latency = !m.render_latency,
                            17 => m.input_latency = !m.input_latency,
                            18 => m.network_ping = !m.network_ping,
                            19 => m.fps_0_1_low = !m.fps_0_1_low,
                            20 => m.frametime_graph = !m.frametime_graph,
                            21 => m.present_mode = !m.present_mode,
                            22 => m.bottleneck = !m.bottleneck,
                            _ => {}
                        }
                    });
                }
                self.notify_overlay_sync();
                self.repaint();
            }
            Action::OverlayStepOpacity(d) => {
                if let Ok(mut eng) = self.engine.lock() {
                    eng.update_overlay(|o| {
                        o.bg_opacity = ((o.bg_opacity as i32) + d).clamp(0, 100) as u8;
                    });
                }
                self.notify_overlay_sync();
                self.repaint();
            }
            Action::OverlayStepMasterOpacity(d) => {
                if let Ok(mut eng) = self.engine.lock() {
                    eng.update_overlay(|o| {
                        o.master_opacity = ((o.master_opacity as i32) + d).clamp(25, 100) as u8;
                    });
                }
                self.notify_overlay_sync();
                self.repaint();
            }
            Action::OverlayStepFont(d) => {
                if let Ok(mut eng) = self.engine.lock() {
                    eng.update_overlay(|o| {
                        o.font_size = ((o.font_size as i32) + d).clamp(10, 22) as u8;
                    });
                }
                self.notify_overlay_sync();
                self.repaint();
            }
            Action::OverlayStepRadius(d) => {
                if let Ok(mut eng) = self.engine.lock() {
                    eng.update_overlay(|o| {
                        o.corner_radius = ((o.corner_radius as i32) + d).clamp(0, 18) as u8;
                    });
                }
                self.notify_overlay_sync();
                self.repaint();
            }
            Action::OverlayStepMarginX(d) => {
                if let Ok(mut eng) = self.engine.lock() {
                    eng.update_overlay(|o| {
                        o.margin_x = (o.margin_x + d).clamp(0, 400);
                    });
                }
                self.notify_overlay_sync();
                self.repaint();
            }
            Action::OverlayStepMarginY(d) => {
                if let Ok(mut eng) = self.engine.lock() {
                    eng.update_overlay(|o| {
                        o.margin_y = (o.margin_y + d).clamp(0, 400);
                    });
                }
                self.notify_overlay_sync();
                self.repaint();
            }
            Action::OverlayToggleMono => {
                if let Ok(mut eng) = self.engine.lock() {
                    eng.update_overlay(|o| o.monospace = !o.monospace);
                }
                self.notify_overlay_sync();
                self.repaint();
            }
            Action::OverlayToggleBorder => {
                if let Ok(mut eng) = self.engine.lock() {
                    eng.update_overlay(|o| o.show_border = !o.show_border);
                }
                self.notify_overlay_sync();
                self.repaint();
            }
            Action::OverlayToggleLabels => {
                if let Ok(mut eng) = self.engine.lock() {
                    eng.update_overlay(|o| o.show_labels = !o.show_labels);
                }
                self.notify_overlay_sync();
                self.repaint();
            }
            Action::OverlayToggleRefresh => {
                if let Ok(mut eng) = self.engine.lock() {
                    eng.update_overlay(|o| {
                        o.refresh_ms = if o.refresh_ms <= 1000 { 2000 } else { 1000 };
                    });
                }
                self.notify_overlay_sync();
                self.repaint();
            }
            Action::OverlaySetAccent(hex) => {
                if let Ok(mut eng) = self.engine.lock() {
                    eng.update_overlay(|o| o.accent_hex = hex.to_string());
                }
                self.notify_overlay_sync();
                self.repaint();
            }
            // Crosshair Actions
            Action::XhairPreviewToggle => {
                if let Ok(mut eng) = self.engine.lock() {
                    self.crosshair_preview_active = eng.toggle_crosshair_manual();
                }
                self.notify_overlay_sync();
                self.repaint();
            }
            Action::XhairPreviewBgToggle => {
                self.xhair_preview_light_bg = !self.xhair_preview_light_bg;
                self.repaint();
            }
            Action::XhairSetVis(v) => {
                if let Ok(mut eng) = self.engine.lock() {
                    eng.update_crosshair(|c| c.visibility = v);
                }
                self.notify_overlay_sync();
                self.repaint();
            }
            Action::XhairSetMode(m) => {
                if let Ok(mut eng) = self.engine.lock() {
                    eng.update_crosshair(|c| c.mode = m);
                }
                self.notify_overlay_sync();
                self.repaint();
            }
            Action::XhairSetShape(sh) => {
                if let Ok(mut eng) = self.engine.lock() {
                    eng.update_crosshair(|c| c.shape = sh);
                }
                self.notify_overlay_sync();
                self.repaint();
            }
            Action::XhairStepLen(d) => {
                if let Ok(mut eng) = self.engine.lock() {
                    eng.update_crosshair(|c| c.length = ((c.length as i32) + d).clamp(2, 32) as u8);
                }
                self.notify_overlay_sync();
                self.repaint();
            }
            Action::XhairStepThick(d) => {
                if let Ok(mut eng) = self.engine.lock() {
                    eng.update_crosshair(|c| c.thickness = ((c.thickness as i32) + d).clamp(1, 8) as u8);
                }
                self.notify_overlay_sync();
                self.repaint();
            }
            Action::XhairStepGap(d) => {
                if let Ok(mut eng) = self.engine.lock() {
                    eng.update_crosshair(|c| c.gap = ((c.gap as i32) + d).clamp(0, 24) as u8);
                }
                self.notify_overlay_sync();
                self.repaint();
            }
            Action::XhairStepDotR(d) => {
                if let Ok(mut eng) = self.engine.lock() {
                    eng.update_crosshair(|c| c.dot_radius = ((c.dot_radius as i32) + d).clamp(1, 6) as u8);
                }
                self.notify_overlay_sync();
                self.repaint();
            }
            Action::XhairStepCircleR(d) => {
                if let Ok(mut eng) = self.engine.lock() {
                    eng.update_crosshair(|c| c.circle_radius = ((c.circle_radius as i32) + d).clamp(4, 32) as u8);
                }
                self.notify_overlay_sync();
                self.repaint();
            }
            Action::XhairStepOutlineT(d) => {
                if let Ok(mut eng) = self.engine.lock() {
                    eng.update_crosshair(|c| c.outline_thickness = ((c.outline_thickness as i32) + d).clamp(1, 3) as u8);
                }
                self.notify_overlay_sync();
                self.repaint();
            }
            Action::XhairStepOpacity(d) => {
                if let Ok(mut eng) = self.engine.lock() {
                    eng.update_crosshair(|c| c.opacity = ((c.opacity as i32) + d).clamp(10, 100) as u8);
                }
                self.notify_overlay_sync();
                self.repaint();
            }
            Action::XhairStepOffsetX(d) => {
                if let Ok(mut eng) = self.engine.lock() {
                    eng.update_crosshair(|c| c.offset_x = (c.offset_x + d).clamp(-50, 50));
                }
                self.notify_overlay_sync();
                self.repaint();
            }
            Action::XhairStepOffsetY(d) => {
                if let Ok(mut eng) = self.engine.lock() {
                    eng.update_crosshair(|c| c.offset_y = (c.offset_y + d).clamp(-50, 50));
                }
                self.notify_overlay_sync();
                self.repaint();
            }
            Action::XhairToggleDot => {
                if let Ok(mut eng) = self.engine.lock() {
                    eng.update_crosshair(|c| c.center_dot = !c.center_dot);
                }
                self.notify_overlay_sync();
                self.repaint();
            }
            Action::XhairToggleOutline => {
                if let Ok(mut eng) = self.engine.lock() {
                    eng.update_crosshair(|c| c.outline = !c.outline);
                }
                self.notify_overlay_sync();
                self.repaint();
            }
            Action::XhairSetColor(hex) => {
                if let Ok(mut eng) = self.engine.lock() {
                    eng.update_crosshair(|c| c.color_hex = hex.to_string());
                }
                self.notify_overlay_sync();
                self.repaint();
            }
            Action::XhairBrowsePng => {
                if let Some(path) = crosshair::browse_png_file(self.hwnd) {
                    if let Ok(mut eng) = self.engine.lock() {
                        eng.update_crosshair(|c| {
                            c.png_path = path.clone();
                            c.mode = CrosshairMode::Png;
                        });
                        eng.log("ok", format!("Loaded PNG crosshair: {path}"));
                    }
                    self.preview_png = None;
                    self.notify_overlay_sync();
                    self.repaint();
                }
            }
            Action::XhairClearPng => {
                if let Ok(mut eng) = self.engine.lock() {
                    eng.update_crosshair(|c| c.png_path.clear());
                }
                self.preview_png = None;
                self.notify_overlay_sync();
                self.repaint();
            }
            Action::XhairStepPngSize(d) => {
                if let Ok(mut eng) = self.engine.lock() {
                    eng.update_crosshair(|c| c.png_size = ((c.png_size as i32) + d).clamp(16, 128) as u16);
                }
                self.preview_png = None;
                self.notify_overlay_sync();
                self.repaint();
            }
            Action::XhairToggleHideOnAds => {
                if let Ok(mut eng) = self.engine.lock() {
                    eng.update_crosshair(|c| c.hide_on_ads = !c.hide_on_ads);
                }
                self.notify_overlay_sync();
                self.repaint();
            }
            Action::XhairToggleHideOnCursor => {
                if let Ok(mut eng) = self.engine.lock() {
                    eng.update_crosshair(|c| c.hide_on_cursor = !c.hide_on_cursor);
                }
                self.notify_overlay_sync();
                self.repaint();
            }
            Action::XhairCycleMonitor => {
                let cnt = crosshair::monitor_count().max(1) as u8;
                if let Ok(mut eng) = self.engine.lock() {
                    eng.update_crosshair(|c| c.monitor_index = (c.monitor_index + 1) % cnt);
                }
                self.notify_overlay_sync();
                self.repaint();
            }
            Action::StartHotkeyCapture(target) => {
                self.capturing_hotkey = if self.capturing_hotkey == Some(target) {
                    None
                } else {
                    Some(target)
                };
                unsafe {
                    SetFocus(self.hwnd);
                }
                self.repaint();
            }
            Action::SessionPickA(idx) => {
                self.compare_a_idx = Some(idx);
                self.repaint();
            }
            Action::SessionPickB(idx) => {
                self.compare_b_idx = Some(idx);
                self.repaint();
            }
            Action::SessionSaveSnapshot => {
                if let Ok(mut eng) = self.engine.lock() {
                    let _ = eng.save_current_session_snapshot();
                }
                self.repaint();
            }
            Action::SessionClearAll => {
                if let Ok(mut eng) = self.engine.lock() {
                    eng.clear_sessions();
                }
                self.compare_a_idx = None;
                self.compare_b_idx = None;
                self.scroll_sessions = 0;
                self.repaint();
            }
            Action::HealthToggle(id) => {
                if let Ok(mut eng) = self.engine.lock() {
                    eng.toggle_health_item(id);
                }
                self.repaint();
            }
            Action::HealthRefresh => {
                if let Ok(mut eng) = self.engine.lock() {
                    eng.refresh_health_audit();
                }
                self.repaint();
            }
        }
    }

    fn dispatch_toast(&self, payload: ToastPayload) {
        if let Ok(mut q) = self.pending_toast.lock() {
            *q = Some(payload);
        }
        unsafe {
            PostMessageW(self.host_hwnd, WM_UI_SHOW_TOAST, 0, 0);
        }
    }

    fn notify_overlay_sync(&self) {
        unsafe {
            PostMessageW(self.host_hwnd, WM_UI_SYNC_OVERLAY, 0, 0);
        }
    }

    fn handle_mouse_move(&mut self, x: i32, y: i32) {
        if let Some(rect) = self.dragging_slider {
            let (min_m, max_m) = self
                .engine
                .lock()
                .map(|e| {
                    let s = e.cpu_scale();
                    (s.min_mhz, s.max_slider_mhz)
                })
                .unwrap_or((2400, 3800));
            let mhz = slider_x_to_mhz(rect, x, min_m, max_m);
            if self.slider_preview_mhz != Some(mhz) {
                self.slider_preview_mhz = Some(mhz);
                self.repaint();
            }
            return;
        }
        let found = self.hits.iter().rposition(|h| h.rect.contains(x, y));
        let hand = found.and_then(|i| self.hits.get(i)).map(|h| h.hand_cursor).unwrap_or(false);
        unsafe {
            let cur = LoadCursorW(std::ptr::null_mut(), if hand { IDC_HAND } else { IDC_ARROW });
            SetCursor(cur);
        }
        if found != self.hovered_idx {
            self.hovered_idx = found;
            self.repaint();
        }
    }

    fn handle_mouse_up(&mut self, x: i32) {
        if let Some(rect) = self.dragging_slider.take() {
            unsafe {
                ReleaseCapture();
            }
            let (min_m, max_m) = self
                .engine
                .lock()
                .map(|e| {
                    let s = e.cpu_scale();
                    (s.min_mhz, s.max_slider_mhz)
                })
                .unwrap_or((2400, 3800));
            let mhz = slider_x_to_mhz(rect, x, min_m, max_m);
            self.slider_preview_mhz = None;
            if let Ok(mut eng) = self.engine.lock() {
                eng.set_target_mhz(mhz);
            }
            self.notify_overlay_sync();
            self.repaint();
        }
    }

    fn handle_wheel(&mut self, delta: i32) {
        let step = if delta > 0 { -36 } else { 36 };
        if self.modal == ModalMode::Picker {
            let max_s = (self.picker_procs.len() as i32 * 48 - 220).max(0);
            self.scroll_picker = (self.scroll_picker + step).clamp(0, max_s);
            self.repaint();
            return;
        }
        match self.active_tab {
            Tab::Overview => {
                self.scroll_logs = (self.scroll_logs + step).clamp(0, 800);
                self.repaint();
            }
            Tab::Sessions => {
                let cnt = self
                    .engine
                    .lock()
                    .map(|e| e.sessions.records.len() as i32)
                    .unwrap_or(0);
                let max_s = (cnt * 56 - 300).max(0);
                self.scroll_sessions = (self.scroll_sessions + step).clamp(0, max_s);
                self.repaint();
            }
            Tab::Games => {
                let cnt = self.engine.lock().map(|e| e.config.games.len() as i32).unwrap_or(0);
                let max_s = (cnt * 62 - 420).max(0);
                self.scroll_games = (self.scroll_games + step).clamp(0, max_s);
                self.repaint();
            }
            Tab::Overlay => {
                if self.overlay_sub == OverlaySubTab::Hud {
                    self.scroll_overlay = (self.scroll_overlay + step).clamp(0, 520);
                    self.repaint();
                }
            }
            Tab::Automation => {
                self.scroll_automation = (self.scroll_automation + step).clamp(0, 600);
                self.repaint();
            }
            Tab::Settings => {
                self.scroll_settings = (self.scroll_settings + step).clamp(0, 160);
                self.repaint();
            }
            _ => {}
        }
    }
}

impl Clone for HitRegion {
    fn clone(&self) -> Self {
        Self {
            rect: self.rect,
            action: self.action.clone(),
            hand_cursor: self.hand_cursor,
        }
    }
}

impl Drop for DashboardWindow {
    fn drop(&mut self) {
        unsafe {
            if !self.edit_bg_brush.is_null() {
                DeleteObject(self.edit_bg_brush as HGDIOBJ);
            }
        }
    }
}

fn ensure_registered() {
    REGISTER_ONCE.call_once(|| {
        let class_w = to_wide(DASH_CLASS);
        unsafe {
            let hinst = GetModuleHandleW(std::ptr::null());
            let wc = WNDCLASSW {
                style: CS_DBLCLKS,
                lpfnWndProc: Some(dash_wnd_proc),
                cbClsExtra: 0,
                cbWndExtra: 0,
                hInstance: hinst,
                hIcon: std::ptr::null_mut(),
                hCursor: LoadCursorW(std::ptr::null_mut(), IDC_ARROW),
                hbrBackground: std::ptr::null_mut(),
                lpszMenuName: std::ptr::null(),
                lpszClassName: class_w.as_ptr(),
            };
            RegisterClassW(&wc);
        }
    });
}

unsafe extern "system" fn dash_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if msg == WM_CREATE {
        let cs = unsafe { &*(lparam as *const CREATESTRUCTW) };
        let ptr = cs.lpCreateParams as *mut DashboardWindow;
        unsafe {
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, ptr as isize);
            (*ptr).hwnd = hwnd;
            (*ptr).init_child_edits();
        }
        return 0;
    }

    let ptr = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut DashboardWindow };
    if ptr.is_null() {
        return unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) };
    }
    let win = unsafe { &mut *ptr };

    match msg {
        WM_ERASEBKGND => 1,
        WM_PAINT => {
            let mut ps: PAINTSTRUCT = unsafe { std::mem::zeroed() };
            let hdc = unsafe { BeginPaint(hwnd, &mut ps) };
            win.paint(hdc);
            unsafe { EndPaint(hwnd, &ps) };
            0
        }
        WM_SIZE => {
            let mut rc: RECT = unsafe { std::mem::zeroed() };
            unsafe { GetClientRect(hwnd, &mut rc) };
            win.width = (rc.right - rc.left).max(1);
            win.height = (rc.bottom - rc.top).max(1);
            win.sync_edit_positions();
            win.repaint();
            0
        }
        WM_GETMINMAXINFO => {
            let mmi = unsafe {
                &mut *(lparam as *mut windows_sys::Win32::UI::WindowsAndMessaging::MINMAXINFO)
            };
            mmi.ptMinTrackSize.x = 880;
            mmi.ptMinTrackSize.y = 620;
            0
        }
        WM_MOUSEMOVE => {
            let x = (lparam & 0xFFFF) as i16 as i32;
            let y = ((lparam >> 16) & 0xFFFF) as i16 as i32;
            win.handle_mouse_move(x, y);
            0
        }
        WM_LBUTTONDOWN => {
            let x = (lparam & 0xFFFF) as i16 as i32;
            let y = ((lparam >> 16) & 0xFFFF) as i16 as i32;
            win.handle_click(x, y);
            0
        }
        WM_LBUTTONUP => {
            let x = (lparam & 0xFFFF) as i16 as i32;
            win.handle_mouse_up(x);
            0
        }
        WM_KEYDOWN | WM_SYSKEYDOWN => {
            if let Some(target) = win.capturing_hotkey {
                let vk = (wparam & 0xFFFF) as u32;
                if vk == VK_ESCAPE as u32 {
                    win.capturing_hotkey = None;
                    win.repaint();
                    return 0;
                }
                // Ignore standalone modifier key presses while user holds Ctrl/Alt/Shift
                if vk == VK_CONTROL as u32
                    || vk == VK_MENU as u32
                    || vk == VK_SHIFT as u32
                    || vk == 0xA0
                    || vk == 0xA1
                    || vk == 0xA2
                    || vk == 0xA3
                    || vk == 0xA4
                    || vk == 0xA5
                {
                    return 0;
                }
                let mut mods = 0u32;
                unsafe {
                    if (GetKeyState(VK_CONTROL as i32) as u16 & 0x8000) != 0 {
                        mods |= 0x0002;
                    }
                    if (GetKeyState(VK_MENU as i32) as u16 & 0x8000) != 0 {
                        mods |= 0x0001;
                    }
                    if (GetKeyState(VK_SHIFT as i32) as u16 & 0x8000) != 0 {
                        mods |= 0x0004;
                    }
                }
                if let Some(spec) = format_hotkey(mods, vk) {
                    if let Ok(mut eng) = win.engine.lock() {
                        match target {
                            HotkeyCaptureTarget::Overlay => {
                                eng.update_overlay(|o| o.hotkey = spec.clone());
                                eng.log("ok", format!("Performance Overlay hotkey → {spec}"));
                            }
                            HotkeyCaptureTarget::Crosshair => {
                                eng.update_crosshair(|c| c.hotkey = spec.clone());
                                eng.log("ok", format!("Crosshair Overlay hotkey → {spec}"));
                            }
                        }
                    }
                    win.capturing_hotkey = None;
                    win.notify_overlay_sync();
                    win.repaint();
                }
                return 0;
            }
            unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
        }
        WM_MOUSEWHEEL => {
            let delta = ((wparam >> 16) & 0xFFFF) as i16 as i32;
            win.handle_wheel(delta);
            0
        }
        WM_COMMAND => {
            let id = (wparam & 0xFFFF) as usize;
            let code = ((wparam >> 16) & 0xFFFF) as u16;
            if id == ID_EDIT_SEARCH && code == EN_CHANGE {
                win.search_filter = read_edit_text(win.edit_search);
                win.scroll_games = 0;
                win.repaint();
            }
            0
        }
        WM_CTLCOLOREDIT => {
            let hdc = wparam as HDC;
            unsafe {
                SetTextColor(hdc, theme::TEXT_PRIMARY.colorref() as COLORREF);
                SetBkColor(hdc, theme::BG_INSET.colorref() as COLORREF);
            }
            win.edit_bg_brush as LRESULT
        }
        WM_CLOSE => {
            unsafe { DestroyWindow(hwnd) };
            0
        }
        WM_DESTROY => {
            let host = win.host_hwnd;
            unsafe {
                SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
                drop(Box::from_raw(ptr));
                PostMessageW(host, WM_UI_CLOSED, 0, 0);
            }
            0
        }
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}

// --- Shared Drawing Helpers ---

#[allow(clippy::too_many_arguments)]
fn paint_gauge_card(
    surf: &mut Surface,
    fonts: &FontSet,
    card: Rect,
    heading: &str,
    model: &str,
    status: (&str, Color),
    big_val: &str,
    unit: &str,
    arc_frac: f32,
    arc_col: Color,
    meter_lbl: &str,
    meter_pct: i32,
    meter_col: Color,
) {
    surf.fill_rounded_rect(card, theme::RADIUS_CARD, theme::BG_CARD, Some(theme::BORDER));
    let info_w = card.w - 114;
    surf.draw_text(heading, Rect::new(card.x + 15, card.y + 13, info_w, 18), fonts.sans_13_semi, theme::TEXT_PRIMARY, Align::Left);
    surf.draw_text(model, Rect::new(card.x + 15, card.y + 32, info_w, 16), fonts.sans_11, theme::TEXT_SECONDARY, Align::Left);
    surf.fill_circle((card.x + 19) as f32, (card.y + 59) as f32, 3.0, status.1);
    surf.draw_text(status.0, Rect::new(card.x + 28, card.y + 51, info_w - 14, 16), fonts.sans_11, theme::TEXT_SECONDARY, Align::Left);

    // 270-degree Circular Arc Gauge
    let gcx = (card.right() - 50) as f32;
    let gcy = (card.y + 49) as f32;
    surf.draw_arc_gauge(gcx, gcy, 33.0, 6.0, arc_frac, theme::BG_TRACK, arc_col);
    surf.draw_text(
        big_val,
        Rect::new(gcx as i32 - 30, gcy as i32 - 14, 60, 20),
        fonts.sans_14_bold,
        theme::TEXT_PRIMARY,
        Align::Center,
    );
    surf.draw_text(
        unit,
        Rect::new(gcx as i32 - 28, gcy as i32 + 5, 56, 14),
        fonts.sans_11,
        theme::TEXT_MUTED,
        Align::Center,
    );

    paint_meter_bar(
        surf,
        fonts,
        Rect::new(card.x + 15, card.bottom() - 34, card.w - 30, 22),
        meter_lbl,
        meter_pct,
        meter_col,
    );
}

fn paint_meter_bar(
    surf: &mut Surface,
    fonts: &FontSet,
    r: Rect,
    label: &str,
    pct: i32,
    fill_col: Color,
) {
    let pct = pct.clamp(0, 100);
    surf.draw_text(label, Rect::new(r.x, r.y, r.w - 42, 14), fonts.sans_11, theme::TEXT_SECONDARY, Align::Left);
    surf.draw_text(&format!("{pct}%"), Rect::new(r.right() - 40, r.y, 40, 14), fonts.mono_11, theme::TEXT_PRIMARY, Align::Right);
    let tr = Rect::new(r.x, r.y + 17, r.w, 5);
    surf.fill_rounded_rect(tr, 2.5, theme::BG_TRACK, None);
    let fw = (tr.w * pct) / 100;
    if fw > 3 {
        surf.fill_rounded_rect(Rect::new(tr.x, tr.y, fw, tr.h), 2.5, fill_col, None);
    }
}

fn draw_button(
    surf: &mut Surface,
    fonts: &FontSet,
    r: Rect,
    label: &str,
    primary: bool,
    hovered: bool,
) {
    if primary {
        surf.fill_rounded_rect(
            r,
            theme::RADIUS_SM,
            if hovered { theme::EMERALD_HOVER } else { theme::EMERALD_BRIGHT },
            Some(theme::EMERALD_BRIGHT),
        );
        surf.draw_text(label, r, fonts.sans_12_semi, theme::TEXT_EMERALD_INK, Align::Center);
    } else {
        surf.fill_rounded_rect(
            r,
            theme::RADIUS_SM,
            if hovered { theme::BG_PILL_HOVER } else { theme::BG_PILL },
            Some(theme::BORDER_STRONG),
        );
        surf.draw_text(label, r, fonts.sans_12_semi, theme::TEXT_PRIMARY, Align::Center);
    }
}

fn draw_seg_pill(
    surf: &mut Surface,
    fonts: &FontSet,
    r: Rect,
    label: &str,
    selected: bool,
    hovered: bool,
) {
    surf.fill_rounded_rect(
        r,
        8.0,
        if selected {
            theme::EMERALD.with_alpha(38)
        } else if hovered {
            theme::BG_PILL_HOVER
        } else {
            theme::BG_INSET
        },
        Some(if selected { theme::EMERALD_BRIGHT } else { theme::BORDER_STRONG }),
    );
    surf.draw_text(
        label,
        r,
        fonts.sans_11_bold,
        if selected { theme::EMERALD_BRIGHT } else { theme::TEXT_SECONDARY },
        Align::Center,
    );
}

fn draw_switch(surf: &mut Surface, r: Rect, on: bool) {
    let rad = r.h as f32 * 0.5;
    surf.fill_rounded_rect(
        r,
        rad,
        if on { theme::EMERALD_BRIGHT } else { theme::BG_TRACK },
        Some(if on { theme::EMERALD_BRIGHT } else { theme::BORDER_STRONG }),
    );
    let kx = if on { r.right() as f32 - rad } else { r.x as f32 + rad };
    let ky = r.y as f32 + rad;
    surf.fill_circle(kx, ky, rad - 3.0, if on { theme::TEXT_EMERALD_INK } else { theme::TEXT_SECONDARY });
}

fn draw_nav_icon(surf: &mut Surface, tab: Tab, x: i32, y: i32, col: Color) {
    match tab {
        Tab::Overview => {
            surf.fill_rounded_rect(Rect::new(x, y, 6, 6), 1.5, Color::rgba(0, 0, 0, 0), Some(col));
            surf.fill_rounded_rect(Rect::new(x + 8, y, 6, 6), 1.5, Color::rgba(0, 0, 0, 0), Some(col));
            surf.fill_rounded_rect(Rect::new(x, y + 8, 6, 6), 1.5, Color::rgba(0, 0, 0, 0), Some(col));
            surf.fill_rounded_rect(Rect::new(x + 8, y + 8, 6, 6), 1.5, Color::rgba(0, 0, 0, 0), Some(col));
        }
        Tab::Games => {
            let fx = x as f32;
            let fy = y as f32;
            surf.fill_rounded_rect(Rect::new(x, y + 3, 15, 9), 3.0, Color::rgba(0, 0, 0, 0), Some(col));
            surf.draw_line_aa(fx + 4.0, fy + 5.5, fx + 4.0, fy + 9.5, 1.3, col);
            surf.draw_line_aa(fx + 2.5, fy + 7.5, fx + 5.5, fy + 7.5, 1.3, col);
            surf.fill_circle(fx + 11.0, fy + 6.5, 1.1, col);
            surf.fill_circle(fx + 12.5, fy + 8.5, 1.1, col);
        }
        Tab::Hogs => {
            surf.fill_rounded_rect(Rect::new(x + 3, y + 3, 9, 9), 2.0, Color::rgba(0, 0, 0, 0), Some(col));
            surf.draw_line_aa((x + 6) as f32, (y + 1) as f32, (x + 6) as f32, (y + 3) as f32, 1.3, col);
            surf.draw_line_aa((x + 9) as f32, (y + 1) as f32, (x + 9) as f32, (y + 3) as f32, 1.3, col);
            surf.draw_line_aa((x + 6) as f32, (y + 12) as f32, (x + 6) as f32, (y + 14) as f32, 1.3, col);
            surf.draw_line_aa((x + 9) as f32, (y + 12) as f32, (x + 9) as f32, (y + 14) as f32, 1.3, col);
        }
        Tab::Sessions => {
            // Crisp bar-chart icon
            surf.fill_rect(Rect::new(x + 2, y + 9, 3, 5), col);
            surf.fill_rect(Rect::new(x + 6, y + 5, 3, 9), col);
            surf.fill_rect(Rect::new(x + 10, y + 2, 3, 12), col);
        }
        Tab::Overlay => {
            surf.fill_rounded_rect(Rect::new(x, y + 2, 15, 11), 2.5, Color::rgba(0, 0, 0, 0), Some(col));
            surf.fill_rect(Rect::new(x + 3, y + 5, 5, 2), col);
            surf.fill_rect(Rect::new(x + 10, y + 5, 2, 5), col);
        }
        Tab::Automation => {
            surf.draw_line_aa((x + 1) as f32, (y + 4) as f32, (x + 14) as f32, (y + 4) as f32, 1.3, col);
            surf.draw_line_aa((x + 1) as f32, (y + 8) as f32, (x + 14) as f32, (y + 8) as f32, 1.3, col);
            surf.draw_line_aa((x + 1) as f32, (y + 12) as f32, (x + 14) as f32, (y + 12) as f32, 1.3, col);
            surf.fill_circle((x + 5) as f32, (y + 4) as f32, 2.0, col);
            surf.fill_circle((x + 10) as f32, (y + 8) as f32, 2.0, col);
            surf.fill_circle((x + 6) as f32, (y + 12) as f32, 2.0, col);
        }
        Tab::Settings => {
            // Crisp gear icon
            let cx = (x + 7) as f32 + 0.5;
            let cy = (y + 7) as f32 + 0.5;
            surf.stroke_circle(cx, cy, 4.4, 1.5, col);
            surf.fill_circle(cx, cy, 1.6, col);
            for k in 0..8 {
                let ang = (k as f32) * std::f32::consts::FRAC_PI_4;
                let (s, c) = ang.sin_cos();
                surf.draw_line_aa(
                    cx + c * 4.8,
                    cy + s * 4.8,
                    cx + c * 6.7,
                    cy + s * 6.7,
                    1.5,
                    col,
                );
            }
        }
    }
}

fn hover_match(hover: Option<Rect>, r: Rect) -> bool {
    hover
        .map(|h| h.x == r.x && h.y == r.y && h.w == r.w && h.h == r.h)
        .unwrap_or(false)
}

fn slider_x_to_mhz(track: Rect, x: i32, min_mhz: u32, max_mhz: u32) -> u32 {
    let frac = ((x - track.x) as f32 / track.w.max(1) as f32).clamp(0.0, 1.0);
    let span = (max_mhz.saturating_sub(min_mhz)).max(400) as f32;
    let raw = min_mhz as f32 + frac * span;
    let snapped = ((raw / 100.0).round() as u32) * 100;
    let v = snapped.clamp(min_mhz, max_mhz);
    if v >= max_mhz { 0 } else { v }
}

fn clean_cpu_name(raw: &str) -> String {
    raw.replace("(R)", "")
        .replace("(TM)", "")
        .replace("Intel Core ", "")
        .split('@')
        .next()
        .unwrap_or(raw)
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

fn fmt_duration(secs: u64) -> String {
    let h = secs / 3600;
    let m = (secs % 3600) / 60;
    let s = secs % 60;
    if h > 0 {
        format!("{h}h {m:02}m")
    } else if m > 0 {
        format!("{m}m {s:02}s")
    } else {
        format!("{s}s")
    }
}

fn create_dark_edit(
    parent: HWND,
    id: usize,
    font: windows_sys::Win32::Graphics::Gdi::HFONT,
    numeric: bool,
) -> HWND {
    let cls = to_wide("EDIT");
    let mut style = WS_CHILD | WS_TABSTOP | ES_AUTOHSCROLL as u32;
    if numeric {
        style |= ES_NUMBER as u32;
    }
    unsafe {
        let hinst = GetModuleHandleW(std::ptr::null());
        let h = CreateWindowExW(
            0,
            cls.as_ptr(),
            std::ptr::null(),
            style,
            0,
            0,
            100,
            22,
            parent,
            id as _,
            hinst,
            std::ptr::null(),
        );
        if !h.is_null() {
            SendMessageW(h, WM_SETFONT, font as WPARAM, 1);
        }
        h
    }
}

fn read_edit_text(hwnd: HWND) -> String {
    if hwnd.is_null() {
        return String::new();
    }
    unsafe {
        let len = GetWindowTextLengthW(hwnd);
        if len <= 0 {
            return String::new();
        }
        let mut buf = vec![0u16; (len + 1) as usize];
        let got = GetWindowTextW(hwnd, buf.as_mut_ptr(), buf.len() as i32);
        String::from_utf16_lossy(&buf[..got as usize])
    }
}

fn set_edit_text(hwnd: HWND, text: &str) {
    if hwnd.is_null() {
        return;
    }
    let w = to_wide(text);
    unsafe {
        SetWindowTextW(hwnd, w.as_ptr());
    }
}

fn to_wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}
