#![windows_subsystem = "windows"]

#[allow(dead_code)]
#[path = "../theme.rs"]
mod theme;
#[allow(dead_code)]
#[path = "../canvas.rs"]
mod canvas;

use canvas::{Align, FontSet, Rect, Surface};
use std::ffi::c_void;
use std::fs;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Arc, Mutex, Once};
use theme::Color;
use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows_sys::Win32::Graphics::Dwm::DwmSetWindowAttribute;
use windows_sys::Win32::Graphics::Gdi::{BeginPaint, EndPaint, InvalidateRect, HDC, PAINTSTRUCT};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::System::Registry::{
    RegCloseKey, RegCreateKeyExW, RegDeleteTreeW, RegDeleteValueW, RegOpenKeyExW, RegSetValueExW,
    HKEY, HKEY_LOCAL_MACHINE, KEY_SET_VALUE, KEY_WRITE, REG_DWORD, REG_OPTION_NON_VOLATILE, REG_SZ,
};
use windows_sys::Win32::System::Threading::CREATE_NO_WINDOW;
use windows_sys::Win32::UI::HiDpi::{
    SetProcessDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::ReleaseCapture;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DispatchMessageW, GetMessageW, GetSystemMetrics,
    GetWindowLongPtrW, LoadCursorW, LoadImageW, PostMessageW, PostQuitMessage, RegisterClassW,
    SendMessageW, SetCursor, SetForegroundWindow, SetWindowLongPtrW, ShowWindow, TranslateMessage,
    CREATESTRUCTW, GWLP_USERDATA, HICON, HTCAPTION, ICON_BIG, ICON_SMALL, IDC_ARROW, IDC_HAND,
    IMAGE_ICON, LR_DEFAULTCOLOR, MSG, SM_CXSCREEN, SM_CYSCREEN, SW_SHOW, WM_APP, WM_CLOSE,
    WM_CREATE, WM_DESTROY, WM_ERASEBKGND, WM_LBUTTONDOWN, WM_MOUSEMOVE, WM_NCLBUTTONDOWN, WM_PAINT,
    WM_SETICON, WNDCLASSW, WS_POPUP, WS_VISIBLE,
};

const APP_VERSION: &str = "v0.3.0 (Beta)";
const DISPLAY_NAME: &str = "FrameGuardia 0.3.0 (Beta)";
const DISPLAY_VERSION: &str = "0.3.0-beta";
const INSTALL_DIR: &str = r"C:\Program Files\FrameGuardia";
const TASK_NAME: &str = "FrameGuardia_AutoStart";
const LEGACY_TASK_NAME: &str = "FrameGuard_AutoStart";
const UNINSTALL_REG_KEY: &str =
    r"SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall\FrameGuardia";

const EMBEDDED_APP: &[u8] = include_bytes!("../../dist/frameguardia.exe");
const EMBEDDED_LICENSE: &[u8] = include_bytes!("../../LICENSE");
const EMBEDDED_NOTICES: &[u8] = include_bytes!("../../THIRD_PARTY_LICENSES.txt");
const SCHEME_BALANCED_GUID: &str = "381b4222-f694-41f0-9685-ff5bb260df2e";

const SETUP_CLASS: &str = "FrameGuardia_Setup_v030";
const WM_PROGRESS: u32 = WM_APP + 1;
const WIN_W: i32 = 560;
const WIN_H: i32 = 468;

static REGISTER_ONCE: Once = Once::new();

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Stage {
    InstallReady,
    Installing,
    InstallDone,
    UninstallReady,
    Uninstalling,
    UninstallDone,
    Error,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum BtnAction {
    Drag,
    Close,
    TogglePowerPlan,
    ToggleAutoStart,
    ToggleShortcuts,
    ToggleLaunchAfter,
    ToggleRemoveConfig,
    StartInstall,
    StartUninstall,
    Finish,
}

struct Hit {
    rect: Rect,
    action: BtnAction,
    hand: bool,
}

#[derive(Clone)]
struct ProgressState {
    pct: i32,
    status: String,
    done: bool,
    error: Option<String>,
    summary: Vec<String>,
}

struct SetupWindow {
    hwnd: HWND,
    fonts: FontSet,
    stage: Stage,
    is_update: bool,
    opt_power_plan: bool,
    opt_autostart: bool,
    opt_shortcuts: bool,
    opt_launch_after: bool,
    opt_remove_config: bool,
    progress: Arc<Mutex<ProgressState>>,
    hits: Vec<Hit>,
    hovered: Option<usize>,
}

impl SetupWindow {
    fn open(uninstall_mode: bool, update_mode: bool) -> Option<HWND> {
        ensure_registered();

        let sw = unsafe { GetSystemMetrics(SM_CXSCREEN) }.max(800);
        let sh = unsafe { GetSystemMetrics(SM_CYSCREEN) }.max(600);
        let x = (sw - WIN_W) / 2;
        let y = (sh - WIN_H) / 2;

        let initial_stage = if uninstall_mode {
            Stage::UninstallReady
        } else {
            Stage::InstallReady
        };

        let st = Box::new(Self {
            hwnd: std::ptr::null_mut(),
            fonts: FontSet::new(96),
            stage: initial_stage,
            is_update: !uninstall_mode && update_mode,
            opt_power_plan: true,
            opt_autostart: true,
            opt_shortcuts: true,
            opt_launch_after: true,
            opt_remove_config: false,
            progress: Arc::new(Mutex::new(ProgressState {
                pct: 0,
                status: String::new(),
                done: false,
                error: None,
                summary: Vec::new(),
            })),
            hits: Vec::with_capacity(24),
            hovered: None,
        });
        let ptr = Box::into_raw(st);
        let cls = to_wide(SETUP_CLASS);
        let title = to_wide(if uninstall_mode {
            "Uninstall FrameGuardia v0.3.0 (Beta)"
        } else if update_mode {
            "Update FrameGuardia v0.3.0 (Beta)"
        } else {
            "FrameGuardia v0.3.0 (Beta) Setup"
        });

        let hwnd = unsafe {
            let hinst = GetModuleHandleW(std::ptr::null());
            CreateWindowExW(
                0,
                cls.as_ptr(),
                title.as_ptr(),
                WS_POPUP | WS_VISIBLE,
                x,
                y,
                WIN_W,
                WIN_H,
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

        unsafe {
            let hinst = GetModuleHandleW(std::ptr::null());
            let icon_big = LoadImageW(
                hinst,
                1usize as *const u16,
                IMAGE_ICON,
                32,
                32,
                LR_DEFAULTCOLOR,
            ) as HICON;
            if !icon_big.is_null() {
                SendMessageW(hwnd, WM_SETICON, ICON_BIG as WPARAM, icon_big as LPARAM);
            }
            let icon_sm = LoadImageW(
                hinst,
                1usize as *const u16,
                IMAGE_ICON,
                16,
                16,
                LR_DEFAULTCOLOR,
            ) as HICON;
            if !icon_sm.is_null() {
                SendMessageW(hwnd, WM_SETICON, ICON_SMALL as WPARAM, icon_sm as LPARAM);
            }
            let dark: u32 = 1;
            let _ = DwmSetWindowAttribute(hwnd, 20, &dark as *const u32 as *const c_void, 4);
            let corner: u32 = 2;
            let _ = DwmSetWindowAttribute(hwnd, 33, &corner as *const u32 as *const c_void, 4);
            ShowWindow(hwnd, SW_SHOW);
            SetForegroundWindow(hwnd);
        }
        Some(hwnd)
    }

    fn repaint(&self) {
        if !self.hwnd.is_null() {
            unsafe {
                InvalidateRect(self.hwnd, std::ptr::null(), 0);
            }
        }
    }

    fn paint(&mut self, hdc: HDC) {
        let Some(mut surf) = Surface::new_opaque(WIN_W, WIN_H, theme::BG_WINDOW) else {
            return;
        };

        let prev_hover = self.hovered.and_then(|i| self.hits.get(i)).map(|h| h.rect);
        self.hits.clear();

        // Header bar (draggable)
        let hdr = Rect::new(0, 0, WIN_W, 74);
        surf.fill_rect(hdr, theme::BG_SIDEBAR);
        surf.fill_rect(Rect::new(0, 73, WIN_W, 1), theme::BORDER);
        self.hits.push(Hit {
            rect: Rect::new(0, 0, WIN_W - 46, 74),
            action: BtnAction::Drag,
            hand: false,
        });

        // Concept 2 Silicon Frame-Lock Monogram brand icon
        surf.draw_brand_logo(Rect::new(16, 19, 36, 36), theme::EMERALD_BRIGHT, true);

        surf.draw_text(
            "FRAMEGUARDIA",
            Rect::new(62, 17, 166, 22),
            self.fonts.sans_17_bold,
            theme::TEXT_PRIMARY,
            Align::Left,
        );
        // Version badge
        let badge = Rect::new(224, 18, 98, 20);
        surf.fill_rounded_rect(
            badge,
            10.0,
            theme::EMERALD.with_alpha(34),
            Some(theme::BORDER_EMERALD),
        );
        surf.draw_text(
            APP_VERSION,
            badge,
            self.fonts.sans_11_bold,
            theme::EMERALD_BRIGHT,
            Align::Center,
        );
        let subtitle = match self.stage {
            Stage::UninstallReady | Stage::Uninstalling | Stage::UninstallDone => {
                "Uninstall Wizard · Restores Windows Defaults"
            }
            _ if self.is_update => {
                "Update Wizard · Upgrades Installed FrameGuardia (Keeps Config)"
            }
            _ => "Universal Zero-Injection Gaming Optimizer Setup",
        };
        surf.draw_text(
            subtitle,
            Rect::new(62, 42, 420, 18),
            self.fonts.sans_12,
            theme::TEXT_SECONDARY,
            Align::Left,
        );

        // Close button
        let btn_x = Rect::new(WIN_W - 40, 20, 28, 28);
        let hov_x = hover_eq(prev_hover, btn_x);
        if hov_x {
            surf.fill_rounded_rect(btn_x, 7.0, theme::RED.with_alpha(64), None);
        }
        surf.draw_text(
            "×",
            btn_x,
            self.fonts.sans_17_bold,
            if hov_x { theme::WHITE } else { theme::TEXT_SECONDARY },
            Align::Center,
        );
        if self.stage != Stage::Installing && self.stage != Stage::Uninstalling {
            self.hits.push(Hit {
                rect: btn_x,
                action: BtnAction::Close,
                hand: true,
            });
        }

        // Body card
        let body = Rect::new(22, 92, WIN_W - 44, WIN_H - 170);
        surf.fill_rounded_rect(body, 14.0, theme::BG_CARD, Some(theme::BORDER));

        let prog_snap = self.progress.lock().map(|g| g.clone()).ok();

        match self.stage {
            Stage::InstallReady => {
                surf.draw_text(
                    if self.is_update { "UPDATE DESTINATION" } else { "INSTALL DESTINATION" },
                    Rect::new(body.x + 16, body.y + 14, 200, 14),
                    self.fonts.sans_11_bold,
                    theme::TEXT_MUTED,
                    Align::Left,
                );
                let path_r = Rect::new(body.x + 16, body.y + 32, body.w - 32, 32);
                surf.fill_rounded_rect(path_r, 8.0, theme::BG_INSET, Some(theme::BORDER_STRONG));
                surf.draw_text(
                    INSTALL_DIR,
                    Rect::new(path_r.x + 10, path_r.y, path_r.w - 110, path_r.h),
                    self.fonts.mono_12,
                    theme::TEXT_PRIMARY,
                    Align::Left,
                );
                let kb = EMBEDDED_APP.len() / 1024;
                surf.draw_text(
                    &format!("{kb} KB native"),
                    Rect::new(path_r.right() - 102, path_r.y, 92, path_r.h),
                    self.fonts.mono_11,
                    theme::EMERALD_BRIGHT,
                    Align::Right,
                );

                surf.draw_text(
                    if self.is_update { "UPDATE OPTIONS" } else { "SETUP OPTIONS" },
                    Rect::new(body.x + 16, body.y + 78, 200, 14),
                    self.fonts.sans_11_bold,
                    theme::TEXT_MUTED,
                    Align::Left,
                );

                let opts: [(&str, &str, bool, BtnAction); 4] = [
                    (
                        "Install 'FrameGuardia Cool & Steady' Power Plan",
                        "Unparks all cores + hybrid P-core scheduling (used only during games)",
                        self.opt_power_plan,
                        BtnAction::TogglePowerPlan,
                    ),
                    (
                        "Start with Windows (Silent Tray Mode, Admin)",
                        "Zero-UAC logon task (<1 MB RAM, <0.1% CPU in tray)",
                        self.opt_autostart,
                        BtnAction::ToggleAutoStart,
                    ),
                    (
                        "Create Start Menu & Desktop Shortcuts",
                        "Adds FrameGuardia to Windows Start Menu and Desktop",
                        self.opt_shortcuts,
                        BtnAction::ToggleShortcuts,
                    ),
                    (
                        if self.is_update {
                            "Launch FrameGuardia after update"
                        } else {
                            "Launch FrameGuardia after installation"
                        },
                        if self.is_update {
                            "Opens the FrameGuardia dashboard immediately when update completes"
                        } else {
                            "Opens the FrameGuardia dashboard immediately when setup completes"
                        },
                        self.opt_launch_after,
                        BtnAction::ToggleLaunchAfter,
                    ),
                ];

                let mut ry = body.y + 98;
                for (i, (title, sub, val, act)) in opts.into_iter().enumerate() {
                    if i > 0 {
                        surf.fill_rect(Rect::new(body.x + 16, ry, body.w - 32, 1), theme::BORDER);
                    }
                    surf.draw_text(title, Rect::new(body.x + 16, ry + 7, body.w - 86, 17), self.fonts.sans_12_semi, theme::TEXT_PRIMARY, Align::Left);
                    surf.draw_text(sub, Rect::new(body.x + 16, ry + 25, body.w - 86, 15), self.fonts.sans_11, theme::TEXT_SECONDARY, Align::Left);
                    let sw = Rect::new(body.right() - 54, ry + 14, 38, 20);
                    draw_switch(&mut surf, sw, val);
                    self.hits.push(Hit {
                        rect: Rect::new(body.x + 10, ry + 2, body.w - 20, 44),
                        action: act,
                        hand: true,
                    });
                    ry += 48;
                }

                // Footer buttons
                let btn_go = Rect::new(WIN_W - 186, WIN_H - 58, 164, 36);
                let btn_cancel = Rect::new(btn_go.x - 102, WIN_H - 58, 92, 36);
                let go_lbl = if self.is_update {
                    "Update FrameGuardia"
                } else {
                    "Install FrameGuardia"
                };
                draw_btn(&mut surf, &self.fonts, btn_cancel, "Cancel", false, hover_eq(prev_hover, btn_cancel));
                draw_btn(&mut surf, &self.fonts, btn_go, go_lbl, true, hover_eq(prev_hover, btn_go));
                self.hits.push(Hit { rect: btn_cancel, action: BtnAction::Close, hand: true });
                self.hits.push(Hit { rect: btn_go, action: BtnAction::StartInstall, hand: true });
            }

            Stage::Installing | Stage::Uninstalling => {
                let heading = if self.stage == Stage::Installing {
                    if self.is_update {
                        "Updating FrameGuardia v0.3.0 (Beta)..."
                    } else {
                        "Installing FrameGuardia v0.3.0 (Beta)..."
                    }
                } else {
                    "Uninstalling FrameGuardia..."
                };
                surf.draw_text(
                    heading,
                    Rect::new(body.x + 20, body.y + 64, body.w - 40, 26),
                    self.fonts.sans_17_bold,
                    theme::TEXT_PRIMARY,
                    Align::Center,
                );
                let (pct, st_txt) = prog_snap
                    .map(|p| (p.pct, p.status))
                    .unwrap_or((15, "Working...".into()));
                surf.draw_text(
                    &st_txt,
                    Rect::new(body.x + 20, body.y + 102, body.w - 40, 20),
                    self.fonts.sans_12,
                    theme::TEXT_SECONDARY,
                    Align::Center,
                );

                // Progress bar
                let bar = Rect::new(body.x + 44, body.y + 144, body.w - 88, 10);
                surf.fill_rounded_rect(bar, 5.0, theme::BG_TRACK, None);
                let fw = (bar.w * pct.clamp(0, 100)) / 100;
                if fw > 4 {
                    surf.fill_rounded_rect(
                        Rect::new(bar.x, bar.y, fw, bar.h),
                        5.0,
                        theme::EMERALD_BRIGHT,
                        None,
                    );
                }
                surf.draw_text(
                    &format!("{pct}%"),
                    Rect::new(body.x + 20, body.y + 164, body.w - 40, 20),
                    self.fonts.mono_12,
                    theme::EMERALD_BRIGHT,
                    Align::Center,
                );
            }

            Stage::InstallDone => {
                surf.fill_circle(WIN_W as f32 * 0.5, (body.y + 48) as f32, 22.0, theme::EMERALD.with_alpha(38));
                surf.stroke_circle(WIN_W as f32 * 0.5, (body.y + 48) as f32, 21.0, 2.0, theme::EMERALD_BRIGHT);
                surf.draw_line_aa(WIN_W as f32 * 0.5 - 8.0, (body.y + 48) as f32, WIN_W as f32 * 0.5 - 2.0, (body.y + 54) as f32, 2.4, theme::EMERALD_BRIGHT);
                surf.draw_line_aa(WIN_W as f32 * 0.5 - 2.0, (body.y + 54) as f32, WIN_W as f32 * 0.5 + 9.0, (body.y + 41) as f32, 2.4, theme::EMERALD_BRIGHT);

                surf.draw_text(
                    if self.is_update {
                        "FrameGuardia v0.3.0 (Beta) Updated!"
                    } else {
                        "FrameGuardia v0.3.0 (Beta) Installed!"
                    },
                    Rect::new(body.x + 20, body.y + 82, body.w - 40, 24),
                    self.fonts.sans_17_bold,
                    theme::TEXT_PRIMARY,
                    Align::Center,
                );

                if let Some(p) = prog_snap {
                    let mut sy = body.y + 122;
                    for line in p.summary.iter().take(6) {
                        surf.fill_circle((body.x + 34) as f32, (sy + 10) as f32, 3.0, theme::EMERALD_BRIGHT);
                        surf.draw_text(
                            line,
                            Rect::new(body.x + 46, sy, body.w - 66, 20),
                            self.fonts.sans_12,
                            theme::TEXT_SECONDARY,
                            Align::Left,
                        );
                        sy += 24;
                    }
                }

                let btn_done = Rect::new(WIN_W - 186, WIN_H - 58, 164, 36);
                let lbl = if self.opt_launch_after { "Finish & Launch" } else { "Finish" };
                draw_btn(&mut surf, &self.fonts, btn_done, lbl, true, hover_eq(prev_hover, btn_done));
                self.hits.push(Hit { rect: btn_done, action: BtnAction::Finish, hand: true });
            }

            Stage::UninstallReady => {
                surf.draw_text(
                    "Uninstall FrameGuardia v0.3.0 (Beta)?",
                    Rect::new(body.x + 20, body.y + 28, body.w - 40, 26),
                    self.fonts.sans_17_bold,
                    theme::TEXT_PRIMARY,
                    Align::Left,
                );
                surf.draw_text(
                    "This will stop FrameGuardia, remove auto-start, shortcuts, and program files from:",
                    Rect::new(body.x + 20, body.y + 60, body.w - 40, 20),
                    self.fonts.sans_12,
                    theme::TEXT_SECONDARY,
                    Align::Left,
                );
                let path_r = Rect::new(body.x + 20, body.y + 88, body.w - 40, 32);
                surf.fill_rounded_rect(path_r, 8.0, theme::BG_INSET, Some(theme::BORDER_STRONG));
                surf.draw_text(INSTALL_DIR, path_r.inset(8), self.fonts.mono_12, theme::TEXT_PRIMARY, Align::Left);

                let ry = body.y + 144;
                surf.draw_text("Also delete saved config & custom game profiles", Rect::new(body.x + 20, ry + 6, body.w - 90, 18), self.fonts.sans_12_semi, theme::TEXT_PRIMARY, Align::Left);
                surf.draw_text("Removes %LOCALAPPDATA%\\FrameGuardia (leave OFF to keep your settings)", Rect::new(body.x + 20, ry + 26, body.w - 90, 16), self.fonts.sans_11, theme::TEXT_SECONDARY, Align::Left);
                let sw = Rect::new(body.right() - 56, ry + 14, 38, 20);
                draw_switch(&mut surf, sw, self.opt_remove_config);
                self.hits.push(Hit {
                    rect: Rect::new(body.x + 14, ry, body.w - 28, 48),
                    action: BtnAction::ToggleRemoveConfig,
                    hand: true,
                });

                let btn_un = Rect::new(WIN_W - 186, WIN_H - 58, 164, 36);
                let btn_cancel = Rect::new(btn_un.x - 102, WIN_H - 58, 92, 36);
                draw_btn(&mut surf, &self.fonts, btn_cancel, "Cancel", false, hover_eq(prev_hover, btn_cancel));
                surf.fill_rounded_rect(
                    btn_un,
                    9.0,
                    if hover_eq(prev_hover, btn_un) { Color::rgb(0xDC, 0x26, 0x26) } else { theme::RED },
                    Some(theme::RED),
                );
                surf.draw_text("Uninstall", btn_un, self.fonts.sans_12_semi, theme::WHITE, Align::Center);
                self.hits.push(Hit { rect: btn_cancel, action: BtnAction::Close, hand: true });
                self.hits.push(Hit { rect: btn_un, action: BtnAction::StartUninstall, hand: true });
            }

            Stage::UninstallDone => {
                surf.draw_text(
                    "FrameGuardia Uninstalled",
                    Rect::new(body.x + 20, body.y + 84, body.w - 40, 26),
                    self.fonts.sans_17_bold,
                    theme::TEXT_PRIMARY,
                    Align::Center,
                );
                surf.draw_text(
                    "All shortcuts, auto-start tasks, power plan, IFEO profiles, and files were removed.",
                    Rect::new(body.x + 20, body.y + 120, body.w - 40, 20),
                    self.fonts.sans_12,
                    theme::TEXT_SECONDARY,
                    Align::Center,
                );
                let btn_close = Rect::new(WIN_W - 150, WIN_H - 58, 128, 36);
                draw_btn(&mut surf, &self.fonts, btn_close, "Close", true, hover_eq(prev_hover, btn_close));
                self.hits.push(Hit { rect: btn_close, action: BtnAction::Close, hand: true });
            }

            Stage::Error => {
                surf.draw_text(
                    "Setup Encountered an Error",
                    Rect::new(body.x + 20, body.y + 64, body.w - 40, 26),
                    self.fonts.sans_17_bold,
                    theme::RED,
                    Align::Center,
                );
                let err = prog_snap
                    .and_then(|p| p.error)
                    .unwrap_or_else(|| "Unknown error (please run Setup as Administrator)".into());
                surf.draw_text(
                    &err,
                    Rect::new(body.x + 24, body.y + 110, body.w - 48, 40),
                    self.fonts.sans_12,
                    theme::TEXT_SECONDARY,
                    Align::Center,
                );
                let btn_close = Rect::new(WIN_W - 150, WIN_H - 58, 128, 36);
                draw_btn(&mut surf, &self.fonts, btn_close, "Close", false, hover_eq(prev_hover, btn_close));
                self.hits.push(Hit { rect: btn_close, action: BtnAction::Close, hand: true });
            }
        }

        // Crisp 1px window border
        surf.fill_rect(Rect::new(0, 0, WIN_W, 1), theme::BORDER_WINDOW);
        surf.fill_rect(Rect::new(0, WIN_H - 1, WIN_W, 1), theme::BORDER_WINDOW);
        surf.fill_rect(Rect::new(0, 0, 1, WIN_H), theme::BORDER_WINDOW);
        surf.fill_rect(Rect::new(WIN_W - 1, 0, 1, WIN_H), theme::BORDER_WINDOW);

        surf.blit_to(hdc, 0, 0);
    }

    fn handle_click(&mut self, x: i32, y: i32) {
        let act = self.hits.iter().rev().find(|h| h.rect.contains(x, y)).map(|h| h.action.clone());
        let Some(act) = act else {
            return;
        };
        match act {
            BtnAction::Drag => unsafe {
                ReleaseCapture();
                SendMessageW(self.hwnd, WM_NCLBUTTONDOWN, HTCAPTION as WPARAM, 0);
            },
            BtnAction::Close => unsafe {
                PostQuitMessage(0);
            },
            BtnAction::TogglePowerPlan => {
                self.opt_power_plan = !self.opt_power_plan;
                self.repaint();
            }
            BtnAction::ToggleAutoStart => {
                self.opt_autostart = !self.opt_autostart;
                self.repaint();
            }
            BtnAction::ToggleShortcuts => {
                self.opt_shortcuts = !self.opt_shortcuts;
                self.repaint();
            }
            BtnAction::ToggleLaunchAfter => {
                self.opt_launch_after = !self.opt_launch_after;
                self.repaint();
            }
            BtnAction::ToggleRemoveConfig => {
                self.opt_remove_config = !self.opt_remove_config;
                self.repaint();
            }
            BtnAction::StartInstall => {
                self.stage = Stage::Installing;
                self.repaint();
                let prog = Arc::clone(&self.progress);
                let hwnd_val = self.hwnd as usize;
                let opts = InstallOpts {
                    is_update: self.is_update,
                    power_plan: self.opt_power_plan,
                    autostart: self.opt_autostart,
                    shortcuts: self.opt_shortcuts,
                };
                let _ = std::thread::spawn(move || {
                    run_install(opts, prog, hwnd_val);
                });
            }
            BtnAction::StartUninstall => {
                self.stage = Stage::Uninstalling;
                self.repaint();
                let prog = Arc::clone(&self.progress);
                let hwnd_val = self.hwnd as usize;
                let rm_cfg = self.opt_remove_config;
                let _ = std::thread::spawn(move || {
                    run_uninstall(rm_cfg, prog, hwnd_val);
                });
            }
            BtnAction::Finish => {
                if self.opt_launch_after {
                    let exe = Path::new(INSTALL_DIR).join("frameguardia.exe");
                    let _ = Command::new(exe).spawn();
                }
                unsafe {
                    PostQuitMessage(0);
                }
            }
        }
    }

    fn handle_mouse_move(&mut self, x: i32, y: i32) {
        let found = self.hits.iter().rposition(|h| h.rect.contains(x, y));
        let hand = found.and_then(|i| self.hits.get(i)).map(|h| h.hand).unwrap_or(false);
        unsafe {
            SetCursor(LoadCursorW(std::ptr::null_mut(), if hand { IDC_HAND } else { IDC_ARROW }));
        }
        if found != self.hovered {
            self.hovered = found;
            self.repaint();
        }
    }

    fn sync_progress(&mut self) {
        if let Ok(p) = self.progress.lock() {
            if p.error.is_some() {
                self.stage = Stage::Error;
            } else if p.done {
                if self.stage == Stage::Installing {
                    self.stage = Stage::InstallDone;
                } else if self.stage == Stage::Uninstalling {
                    self.stage = Stage::UninstallDone;
                }
            }
        }
        self.repaint();
    }
}

struct InstallOpts {
    is_update: bool,
    power_plan: bool,
    autostart: bool,
    shortcuts: bool,
}

fn set_prog(prog: &Arc<Mutex<ProgressState>>, hwnd: usize, pct: i32, status: &str) {
    if let Ok(mut g) = prog.lock() {
        g.pct = pct;
        g.status = status.to_string();
    }
    if hwnd != 0 {
        unsafe {
            PostMessageW(hwnd as HWND, WM_PROGRESS, 0, 0);
        }
    }
}

fn run_install(opts: InstallOpts, prog: Arc<Mutex<ProgressState>>, hwnd: usize) {
    let mut summary = Vec::new();

    // 1. Stop any running instance (including legacy frameguard.exe)
    set_prog(&prog, hwnd, 12, "Stopping any running FrameGuardia instance...");
    let _ = Command::new("taskkill")
        .args(["/F", "/IM", "frameguardia.exe"])
        .creation_flags(CREATE_NO_WINDOW)
        .output();
    let _ = Command::new("taskkill")
        .args(["/F", "/IM", "frameguard.exe"])
        .creation_flags(CREATE_NO_WINDOW)
        .output();
    std::thread::sleep(std::time::Duration::from_millis(350));

    // 2. Write program files
    set_prog(
        &prog,
        hwnd,
        30,
        if opts.is_update {
            "Updating FrameGuardia v0.3.0 (Beta) binaries..."
        } else {
            "Installing FrameGuardia v0.3.0 (Beta) binaries..."
        },
    );
    let dir = PathBuf::from(INSTALL_DIR);
    if let Err(e) = fs::create_dir_all(&dir) {
        fail(&prog, hwnd, format!("Failed to create {INSTALL_DIR}: {e}"));
        return;
    }
    let app_path = dir.join("frameguardia.exe");
    if let Err(e) = fs::write(&app_path, EMBEDDED_APP) {
        fail(&prog, hwnd, format!("Failed to write frameguardia.exe: {e}"));
        return;
    }
    let _ = fs::write(dir.join("LICENSE"), EMBEDDED_LICENSE);
    let _ = fs::write(dir.join("THIRD_PARTY_LICENSES.txt"), EMBEDDED_NOTICES);
    let uninst_path = dir.join("uninstall.exe");
    if let Ok(cur_exe) = std::env::current_exe() {
        if !cur_exe.eq(&uninst_path) {
            let _ = fs::copy(&cur_exe, &uninst_path);
        }
    }
    summary.push(if opts.is_update {
        format!("Updated FrameGuardia at {INSTALL_DIR}")
    } else {
        format!("Installed to {INSTALL_DIR}")
    });

    // 3. Install 'FrameGuardia Cool & Steady' power plan
    if opts.power_plan {
        set_prog(&prog, hwnd, 52, "Installing 'FrameGuardia Cool & Steady' Windows Power Plan...");
        if ensure_power_plan() {
            summary.push("Installed 'FrameGuardia Cool & Steady' Power Plan (unparked + P-core)".into());
        } else {
            summary.push("Power Plan will be configured on first run".into());
        }
    }

    // 4. Register Windows Uninstall entry (Apps & Features)
    set_prog(&prog, hwnd, 70, "Registering in Windows Apps & Features...");
    register_uninstall_entry(&app_path, &uninst_path);
    summary.push("Registered in Windows Apps & Features (clean uninstaller included)".into());

    // 5. Shortcuts
    if opts.shortcuts {
        set_prog(&prog, hwnd, 84, "Creating Start Menu & Desktop shortcuts...");
        create_shortcuts(&app_path);
        summary.push("Created Start Menu & Desktop shortcuts".into());
    }

    // 6. Auto-start scheduled task (also cleans up legacy FrameGuard_AutoStart task)
    let _ = Command::new("schtasks")
        .args(["/Delete", "/TN", LEGACY_TASK_NAME, "/F"])
        .creation_flags(CREATE_NO_WINDOW)
        .output();
    if opts.autostart {
        set_prog(&prog, hwnd, 94, "Configuring silent Admin auto-start task...");
        let exe_s = app_path.to_string_lossy().to_string();
        let ok = Command::new("schtasks")
            .args([
                "/Create",
                "/TN",
                TASK_NAME,
                "/TR",
                &format!("\"{exe_s}\" --minimized"),
                "/SC",
                "ONLOGON",
                "/RL",
                "HIGHEST",
                "/F",
            ])
            .creation_flags(CREATE_NO_WINDOW)
            .output()
            .map(|o| o.status.success())
            .unwrap_or(false);
        if ok {
            summary.push("Enabled silent Tray auto-start (Admin, zero UAC prompt)".into());
        }
    }

    if let Ok(mut g) = prog.lock() {
        g.pct = 100;
        g.status = "Installation complete!".into();
        g.summary = summary;
        g.done = true;
    }
    if hwnd != 0 {
        unsafe {
            PostMessageW(hwnd as HWND, WM_PROGRESS, 0, 0);
        }
    }
}

fn run_uninstall(remove_config: bool, prog: Arc<Mutex<ProgressState>>, hwnd: usize) {
    set_prog(&prog, hwnd, 20, "Stopping FrameGuardia...");
    let _ = Command::new("taskkill")
        .args(["/F", "/IM", "frameguardia.exe"])
        .creation_flags(CREATE_NO_WINDOW)
        .output();
    std::thread::sleep(std::time::Duration::from_millis(350));

    set_prog(&prog, hwnd, 40, "Removing auto-start task...");
    let _ = Command::new("schtasks")
        .args(["/Delete", "/TN", TASK_NAME, "/F"])
        .creation_flags(CREATE_NO_WINDOW)
        .output();
    let _ = Command::new("schtasks")
        .args(["/Delete", "/TN", LEGACY_TASK_NAME, "/F"])
        .creation_flags(CREATE_NO_WINDOW)
        .output();

    set_prog(&prog, hwnd, 50, "Restoring power plan & cleaning IFEO profiles...");
    remove_power_plan();
    cleanup_ifeo_profiles();

    set_prog(&prog, hwnd, 68, "Removing shortcuts & registry entries...");
    remove_shortcuts();
    unregister_uninstall_entry();

    if remove_config {
        if let Ok(local) = std::env::var("LOCALAPPDATA") {
            let _ = fs::remove_dir_all(PathBuf::from(&local).join("FrameGuardia"));
        }
    }

    set_prog(&prog, hwnd, 85, "Removing program files...");
    let dir = PathBuf::from(INSTALL_DIR);
    let _ = fs::remove_file(dir.join("frameguardia.exe"));
    let _ = fs::remove_file(dir.join("LICENSE"));
    let _ = fs::remove_file(dir.join("THIRD_PARTY_LICENSES.txt"));

    // Schedule self-cleanup of uninstall.exe + C:\Program Files\FrameGuardia after process exits
    let _ = Command::new("cmd")
        .args([
            "/C",
            &format!("ping 127.0.0.1 -n 3 >nul & rmdir /s /q \"{INSTALL_DIR}\""),
        ])
        .creation_flags(CREATE_NO_WINDOW)
        .spawn();

    if let Ok(mut g) = prog.lock() {
        g.pct = 100;
        g.status = "Uninstallation complete!".into();
        g.done = true;
    }
    if hwnd != 0 {
        unsafe {
            PostMessageW(hwnd as HWND, WM_PROGRESS, 0, 0);
        }
    }
}

fn fail(prog: &Arc<Mutex<ProgressState>>, hwnd: usize, msg: String) {
    if let Ok(mut g) = prog.lock() {
        g.error = Some(msg);
    }
    if hwnd != 0 {
        unsafe {
            PostMessageW(hwnd as HWND, WM_PROGRESS, 0, 0);
        }
    }
}

fn ensure_power_plan() -> bool {
    let list_out = Command::new("powercfg")
        .arg("/list")
        .creation_flags(CREATE_NO_WINDOW)
        .output();
    let Ok(out) = list_out else {
        return false;
    };
    let text = String::from_utf8_lossy(&out.stdout);
    if text.to_ascii_lowercase().contains("frameguardia cool & steady") {
        return true;
    }

    // Duplicate Balanced scheme (381b4222-f694-41f0-9685-ff5bb260df2e) or currently active scheme
    let base = Command::new("powercfg")
        .arg("/getactivescheme")
        .creation_flags(CREATE_NO_WINDOW)
        .output()
        .ok()
        .and_then(|o| extract_guid(&String::from_utf8_lossy(&o.stdout)))
        .unwrap_or_else(|| "381b4222-f694-41f0-9685-ff5bb260df2e".into());

    let Ok(dup) = Command::new("powercfg")
        .args(["/duplicatescheme", &base])
        .creation_flags(CREATE_NO_WINDOW)
        .output()
    else {
        return false;
    };
    let Some(new_guid) = extract_guid(&String::from_utf8_lossy(&dup.stdout)) else {
        return false;
    };

    let _ = Command::new("powercfg")
        .args([
            "/changename",
            &new_guid,
            "FrameGuardia Cool & Steady",
            "Unparked cores, hybrid P-core scheduling, active cooling & tunable MHz ceiling",
        ])
        .creation_flags(CREATE_NO_WINDOW)
        .output();

    let tweaks: &[(&str, &str, &str)] = &[
        ("SUB_PROCESSOR", "0cc5b647-c1df-4637-891a-dec35c318583", "100"), // Unpark P-cores
        ("SUB_PROCESSOR", "0cc5b647-c1df-4637-891a-dec35c318584", "100"), // Unpark E-cores
        ("SUB_PROCESSOR", "ea062031-0e34-4ff1-9b6d-eb1059334028", "100"), // Max cores 100%
        ("SUB_PROCESSOR", "7f2f5cfa-f10c-4823-b5e1-e93ae85f46b5", "4"),   // Prefer performant
        ("SUB_PROCESSOR", "93b8b6dc-0698-4d1c-9ee4-0644e900c85d", "2"),   // Prefer P-cores for gaming threads
        ("SUB_PROCESSOR", "bae08b81-2d5e-4688-ad6a-132433566544", "2"),   // Short threads -> P-core
        ("SUB_PROCESSOR", "893dee8e-2bef-41e0-89c6-b55d0929964c", "5"),   // Min state 5%
        ("SUB_PROCESSOR", "bc5038f7-23e0-4960-96da-33abaf5935ec", "100"), // Max state 100%
        ("SUB_PROCESSOR", "75b0ae3f-bce0-45a7-8c89-c9611c25e100", "3100"),// 3100 MHz cap
        ("SUB_PROCESSOR", "be337238-0d82-4146-a960-4f3749d470c7", "4"),   // Efficient Aggressive
        ("SUB_PROCESSOR", "36687f9e-e3a5-4dbf-b1dc-15eb381c6863", "10"),  // Low EPP
        ("SUB_PROCESSOR", "94d3a615-a899-4ac5-ae2b-e4d8f634367f", "1"),   // Active cooling
        ("SUB_PCIEXPRESS", "EE12F906-D277-404B-B6DA-E5FA1A576DF5", "0"),  // PCIe PM Off
    ];
    for (sub, set, val) in tweaks {
        let _ = Command::new("powercfg")
            .args(["/setacvalueindex", &new_guid, sub, set, val])
            .creation_flags(CREATE_NO_WINDOW)
            .output();
        let _ = Command::new("powercfg")
            .args(["/setdcvalueindex", &new_guid, sub, set, val])
            .creation_flags(CREATE_NO_WINDOW)
            .output();
    }
    true
}

fn remove_power_plan() {
    let Ok(list_out) = Command::new("powercfg")
        .arg("/list")
        .creation_flags(CREATE_NO_WINDOW)
        .output()
    else {
        return;
    };
    let text = String::from_utf8_lossy(&list_out.stdout);
    let mut fg_guids: Vec<String> = Vec::new();
    let mut was_active = false;
    for line in text.lines() {
        if line.to_ascii_lowercase().contains("frameguardia cool & steady")
            || line.to_ascii_lowercase().contains("frameguard cool & steady")
        {
            if let Some(g) = extract_guid(line) {
                if line.contains('*') {
                    was_active = true;
                }
                fg_guids.push(g);
            }
        }
    }
    if fg_guids.is_empty() {
        return;
    }
    if was_active {
        let _ = Command::new("powercfg")
            .args(["/setactive", SCHEME_BALANCED_GUID])
            .creation_flags(CREATE_NO_WINDOW)
            .output();
    }
    for guid in fg_guids {
        let _ = Command::new("powercfg")
            .args(["/delete", &guid])
            .creation_flags(CREATE_NO_WINDOW)
            .output();
    }
}

fn cleanup_ifeo_profiles() {
    let mut exes: Vec<String> = vec![
        "VALORANT-Win64-Shipping.exe",
        "r5apex.exe",
        "r5apex_dx12.exe",
        "GTA5.exe",
        "GTA5_Enhanced.exe",
        "FiveM_GTAProcess.exe",
        "cs2.exe",
        "FortniteClient-Win64-Shipping.exe",
        "League of Legends.exe",
        "Overwatch.exe",
        "dota2.exe",
        "TslGame.exe",
        "RainbowSix.exe",
        "RainbowSix_Vulkan.exe",
        "RainbowSix_BE.exe",
        "cod.exe",
        "ModernWarfare.exe",
        "RocketLeague.exe",
        "Marvel-Win64-Shipping.exe",
        "project8.exe",
        "eldenring.exe",
        "Cyberpunk2077.exe",
        "helldivers2.exe",
        "RustClient.exe",
        "EscapeFromTarkov.exe",
        "destiny2.exe",
        "GenshinImpact.exe",
        "RobloxPlayerBeta.exe",
        "Minecraft.Windows.exe",
    ]
    .into_iter()
    .map(String::from)
    .collect();

    // Also inspect saved config.json for any user-added custom game executables
    if let Ok(local) = std::env::var("LOCALAPPDATA") {
        for folder in ["FrameGuardia", "FrameGuard"] {
            let cfg_path = PathBuf::from(&local).join(folder).join("config.json");
            if let Ok(raw) = fs::read_to_string(&cfg_path) {
                if let Ok(v) = serde_json::from_str::<serde_json::Value>(&raw) {
                    if let Some(games) = v.get("games").and_then(|g| g.as_array()) {
                        for g in games {
                            if let Some(arr) = g.get("executables").and_then(|e| e.as_array()) {
                                for item in arr {
                                    if let Some(s) = item.as_str() {
                                        if !s.contains('*') && s.to_ascii_lowercase().ends_with(".exe") {
                                            exes.push(s.to_string());
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
    }

    let val_w = to_wide("CpuPriorityClass");
    for exe in exes {
        let subkey = format!(
            "SOFTWARE\\Microsoft\\Windows NT\\CurrentVersion\\Image File Execution Options\\{exe}\\PerfOptions"
        );
        let sub_w = to_wide(&subkey);
        unsafe {
            let mut hkey: HKEY = std::ptr::null_mut();
            if RegOpenKeyExW(HKEY_LOCAL_MACHINE, sub_w.as_ptr(), 0, KEY_SET_VALUE, &mut hkey) == 0 {
                let _ = RegDeleteValueW(hkey, val_w.as_ptr());
                RegCloseKey(hkey);
            }
        }
    }
}

fn extract_guid(text: &str) -> Option<String> {
    for tok in text.split_whitespace() {
        let t = tok.trim_matches(|c: char| !c.is_ascii_hexdigit() && c != '-');
        if t.len() == 36
            && t.as_bytes()[8] == b'-'
            && t.as_bytes()[13] == b'-'
            && t.as_bytes()[18] == b'-'
            && t.as_bytes()[23] == b'-'
        {
            return Some(t.to_string());
        }
    }
    None
}

fn create_shortcuts(app_path: &Path) {
    let target = app_path.to_string_lossy().replace('\'', "''");
    let workdir = INSTALL_DIR.replace('\'', "''");
    let ps = format!(
        "$ws = New-Object -ComObject WScript.Shell; \
         $smDir = Join-Path $env:ProgramData 'Microsoft\\Windows\\Start Menu\\Programs\\FrameGuardia'; \
         New-Item -ItemType Directory -Force -Path $smDir | Out-Null; \
         $s1 = $ws.CreateShortcut((Join-Path $smDir 'FrameGuardia.lnk')); \
         $s1.TargetPath = '{target}'; $s1.WorkingDirectory = '{workdir}'; $s1.IconLocation = '{target},0'; $s1.Description = 'FrameGuardia v0.3.0 (Beta)'; $s1.Save(); \
         $desk = Join-Path $env:PUBLIC 'Desktop\\FrameGuardia.lnk'; \
         $s2 = $ws.CreateShortcut($desk); \
         $s2.TargetPath = '{target}'; $s2.WorkingDirectory = '{workdir}'; $s2.IconLocation = '{target},0'; $s2.Description = 'FrameGuardia v0.3.0 (Beta)'; $s2.Save();"
    );
    let _ = Command::new("powershell")
        .args(["-NoProfile", "-WindowStyle", "Hidden", "-Command", &ps])
        .creation_flags(CREATE_NO_WINDOW)
        .output();
}

fn remove_shortcuts() {
    if let Ok(pd) = std::env::var("ProgramData") {
        let _ = fs::remove_dir_all(
            PathBuf::from(pd)
                .join("Microsoft")
                .join("Windows")
                .join("Start Menu")
                .join("Programs")
                .join("FrameGuardia"),
        );
    }
    if let Ok(pub_dir) = std::env::var("PUBLIC") {
        let _ = fs::remove_file(PathBuf::from(pub_dir).join("Desktop").join("FrameGuardia.lnk"));
    }
}

fn register_uninstall_entry(app_path: &Path, uninst_path: &Path) {
    let key_w = to_wide(UNINSTALL_REG_KEY);
    let mut hkey: HKEY = std::ptr::null_mut();
    let mut disp = 0u32;
    unsafe {
        if RegCreateKeyExW(
            HKEY_LOCAL_MACHINE,
            key_w.as_ptr(),
            0,
            std::ptr::null(),
            REG_OPTION_NON_VOLATILE,
            KEY_WRITE,
            std::ptr::null(),
            &mut hkey,
            &mut disp,
        ) != 0
        {
            return;
        }
        reg_set_sz(hkey, "DisplayName", DISPLAY_NAME);
        reg_set_sz(hkey, "DisplayVersion", DISPLAY_VERSION);
        reg_set_sz(hkey, "Publisher", "FrameGuardia");
        reg_set_sz(hkey, "InstallLocation", INSTALL_DIR);
        reg_set_sz(hkey, "DisplayIcon", &format!("{},0", app_path.display()));
        reg_set_sz(
            hkey,
            "UninstallString",
            &format!("\"{}\" --uninstall", uninst_path.display()),
        );
        let est_kb = ((EMBEDDED_APP.len() * 2) / 1024).max(1024) as u32;
        reg_set_dword(hkey, "EstimatedSize", est_kb);
        reg_set_dword(hkey, "NoModify", 1);
        reg_set_dword(hkey, "NoRepair", 1);
        RegCloseKey(hkey);
    }
}

fn unregister_uninstall_entry() {
    let key_w = to_wide(UNINSTALL_REG_KEY);
    unsafe {
        let _ = RegDeleteTreeW(HKEY_LOCAL_MACHINE, key_w.as_ptr());
    }
}

unsafe fn reg_set_sz(hkey: HKEY, name: &str, val: &str) {
    let n = to_wide(name);
    let v = to_wide(val);
    unsafe {
        let _ = RegSetValueExW(
            hkey,
            n.as_ptr(),
            0,
            REG_SZ,
            v.as_ptr() as *const u8,
            (v.len() * 2) as u32,
        );
    }
}

unsafe fn reg_set_dword(hkey: HKEY, name: &str, val: u32) {
    let n = to_wide(name);
    unsafe {
        let _ = RegSetValueExW(
            hkey,
            n.as_ptr(),
            0,
            REG_DWORD,
            &val as *const u32 as *const u8,
            4,
        );
    }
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
    surf.fill_circle(
        kx,
        ky,
        rad - 3.0,
        if on { theme::TEXT_EMERALD_INK } else { theme::TEXT_SECONDARY },
    );
}

fn draw_btn(surf: &mut Surface, fonts: &FontSet, r: Rect, label: &str, primary: bool, hov: bool) {
    if primary {
        surf.fill_rounded_rect(
            r,
            9.0,
            if hov { theme::EMERALD_HOVER } else { theme::EMERALD_BRIGHT },
            Some(theme::EMERALD_BRIGHT),
        );
        surf.draw_text(label, r, fonts.sans_12_semi, theme::TEXT_EMERALD_INK, Align::Center);
    } else {
        surf.fill_rounded_rect(
            r,
            9.0,
            if hov { theme::BG_PILL_HOVER } else { theme::BG_PILL },
            Some(theme::BORDER_STRONG),
        );
        surf.draw_text(label, r, fonts.sans_12_semi, theme::TEXT_PRIMARY, Align::Center);
    }
}

fn hover_eq(h: Option<Rect>, r: Rect) -> bool {
    h.map(|x| x == r).unwrap_or(false)
}

fn ensure_registered() {
    REGISTER_ONCE.call_once(|| {
        let cls = to_wide(SETUP_CLASS);
        unsafe {
            let hinst = GetModuleHandleW(std::ptr::null());
            let wc = WNDCLASSW {
                style: 0,
                lpfnWndProc: Some(setup_wnd_proc),
                cbClsExtra: 0,
                cbWndExtra: 0,
                hInstance: hinst,
                hIcon: std::ptr::null_mut(),
                hCursor: LoadCursorW(std::ptr::null_mut(), IDC_ARROW),
                hbrBackground: std::ptr::null_mut(),
                lpszMenuName: std::ptr::null(),
                lpszClassName: cls.as_ptr(),
            };
            RegisterClassW(&wc);
        }
    });
}

unsafe extern "system" fn setup_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if msg == WM_CREATE {
        let cs = unsafe { &*(lparam as *const CREATESTRUCTW) };
        let ptr = cs.lpCreateParams as *mut SetupWindow;
        unsafe {
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, ptr as isize);
            (*ptr).hwnd = hwnd;
        }
        return 0;
    }
    let ptr = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut SetupWindow };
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
        WM_PROGRESS => {
            win.sync_progress();
            0
        }
        WM_CLOSE => {
            unsafe { PostQuitMessage(0) };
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

fn to_wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

fn main() {
    unsafe {
        SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
    }

    let args: Vec<String> = std::env::args().collect();
    let is_uninstall_exe = std::env::current_exe()
        .ok()
        .and_then(|p| p.file_name().map(|n| n.to_string_lossy().to_ascii_lowercase()))
        .map(|n| n.contains("uninstall"))
        .unwrap_or(false);
    let uninstall_mode =
        is_uninstall_exe || args.iter().any(|a| a.eq_ignore_ascii_case("--uninstall"));
    let update_mode = !uninstall_mode
        && (args.iter().any(|a| a.eq_ignore_ascii_case("--update"))
            || Path::new(INSTALL_DIR).join("frameguardia.exe").is_file());
    let silent = args.iter().any(|a| a.eq_ignore_ascii_case("--silent"));

    if silent {
        let prog = Arc::new(Mutex::new(ProgressState {
            pct: 0,
            status: String::new(),
            done: false,
            error: None,
            summary: Vec::new(),
        }));
        if uninstall_mode {
            run_uninstall(false, prog, 0);
        } else {
            run_install(
                InstallOpts {
                    is_update: update_mode,
                    power_plan: true,
                    autostart: true,
                    shortcuts: true,
                },
                prog,
                0,
            );
        }
        return;
    }

    if SetupWindow::open(uninstall_mode, update_mode).is_none() {
        return;
    }

    unsafe {
        let mut msg: MSG = std::mem::zeroed();
        while GetMessageW(&mut msg, std::ptr::null_mut(), 0, 0) > 0 {
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
}
