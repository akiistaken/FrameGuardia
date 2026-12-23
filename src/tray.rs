//! Pure Native Win32 System Tray icon and context menu (zero tray-icon/muda crate overhead).

use crate::canvas::render_brand_logo_bgra;
use crate::engine::TrayVisualState;
use crate::theme;
use std::ffi::c_void;
use windows_sys::Win32::Foundation::{HWND, POINT};
use windows_sys::Win32::Graphics::Gdi::{
    CreateBitmap, CreateDIBSection, DeleteObject, BITMAPINFO, BITMAPINFOHEADER, BI_RGB,
    DIB_RGB_COLORS, HBITMAP, HGDIOBJ,
};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::Shell::{
    Shell_NotifyIconW, NIF_ICON, NIF_MESSAGE, NIF_TIP, NIM_ADD, NIM_DELETE, NIM_MODIFY,
    NOTIFYICONDATAW,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreateIconIndirect, CreatePopupMenu, DestroyIcon, DestroyMenu, GetCursorPos,
    LoadImageW, SetForegroundWindow, SetMenuDefaultItem, TrackPopupMenu, HICON, ICONINFO,
    IMAGE_ICON, LR_DEFAULTCOLOR, MF_POPUP, MF_SEPARATOR, MF_STRING, TPM_BOTTOMALIGN,
    TPM_LEFTALIGN, TPM_RETURNCMD, WM_APP,
};

pub const WM_TRAY_ICON: u32 = WM_APP + 10;

pub const MENU_OPEN: u32 = 1001;
pub const MENU_TOGGLE_GAMING: u32 = 1002;
pub const MENU_TOGGLE_OVERLAY: u32 = 1003;
pub const MENU_TOGGLE_CROSSHAIR: u32 = 1004;
pub const MENU_CAP_0: u32 = 1010;
pub const MENU_CAP_1: u32 = 1011;
pub const MENU_CAP_2: u32 = 1012;
pub const MENU_CAP_3: u32 = 1013;
pub const MENU_CAP_4: u32 = 1014;
pub const MENU_PURGE_RAM: u32 = 1020;
pub const MENU_CLEAN_TEMP: u32 = 1021;
pub const MENU_EXIT: u32 = 1099;

pub struct NativeTray {
    hwnd: HWND,
    icon_id: u32,
    current_icon: HICON,
    current_state: TrayVisualState,
    last_tooltip: String,
    added: bool,
}

impl NativeTray {
    pub fn new(hwnd: HWND) -> Self {
        let icon = create_badge_icon(TrayVisualState::Standby);
        let mut tray = Self {
            hwnd,
            icon_id: 1,
            current_icon: icon,
            current_state: TrayVisualState::Standby,
            last_tooltip: String::new(),
            added: false,
        };
        tray.add(&format!("FrameGuardia v{} — Standby", env!("CARGO_PKG_VERSION")));
        tray
    }

    fn add(&mut self, tooltip: &str) {
        let mut nid = self.base_nid();
        nid.uFlags = NIF_MESSAGE | NIF_ICON | NIF_TIP;
        nid.uCallbackMessage = WM_TRAY_ICON;
        nid.hIcon = self.current_icon;
        write_wide_slice(&mut nid.szTip, tooltip);
        unsafe {
            if Shell_NotifyIconW(NIM_ADD, &nid) != 0 {
                self.added = true;
                self.last_tooltip = tooltip.to_string();
            }
        }
    }

    pub fn update(&mut self, state: TrayVisualState, tooltip: &str) {
        if !self.added {
            return;
        }
        if state == self.current_state && self.last_tooltip == tooltip {
            return;
        }
        self.last_tooltip = tooltip.to_string();
        let mut nid = self.base_nid();
        nid.uFlags = NIF_TIP;
        write_wide_slice(&mut nid.szTip, tooltip);

        if state != self.current_state {
            let new_icon = create_badge_icon(state);
            if !new_icon.is_null() {
                let old = self.current_icon;
                self.current_icon = new_icon;
                self.current_state = state;
                nid.uFlags |= NIF_ICON;
                nid.hIcon = new_icon;
                unsafe {
                    Shell_NotifyIconW(NIM_MODIFY, &nid);
                    if !old.is_null() {
                        DestroyIcon(old);
                    }
                }
                return;
            }
        }
        unsafe {
            Shell_NotifyIconW(NIM_MODIFY, &nid);
        }
    }

    pub fn show_context_menu(
        &self,
        gaming_active: bool,
        overlay_active: bool,
        crosshair_active: bool,
        cap_presets: &[(u32, &'static str); 5],
    ) -> Option<u32> {
        unsafe {
            let menu = CreatePopupMenu();
            if menu.is_null() {
                return None;
            }

            append_item(menu, MENU_OPEN, "Open FrameGuardia Dashboard");
            SetMenuDefaultItem(menu, MENU_OPEN, 0);
            AppendMenuW(menu, MF_SEPARATOR, 0, std::ptr::null());

            let gaming_lbl = if gaming_active {
                "Restore Normal Mode"
            } else {
                "Activate Gaming Mode"
            };
            append_item(menu, MENU_TOGGLE_GAMING, gaming_lbl);

            let ov_lbl = if overlay_active {
                "Hide Performance Overlay"
            } else {
                "Show Performance Overlay"
            };
            append_item(menu, MENU_TOGGLE_OVERLAY, ov_lbl);

            let xh_lbl = if crosshair_active {
                "Hide Crosshair Overlay"
            } else {
                "Show Crosshair Overlay"
            };
            append_item(menu, MENU_TOGGLE_CROSSHAIR, xh_lbl);

            let sub = CreatePopupMenu();
            if !sub.is_null() {
                let ids = [MENU_CAP_0, MENU_CAP_1, MENU_CAP_2, MENU_CAP_3, MENU_CAP_4];
                for (id, &(mhz, lbl)) in ids.into_iter().zip(cap_presets.iter()) {
                    let txt = if mhz == 0 {
                        format!("{lbl} (Max Boost)")
                    } else {
                        format!("{mhz} MHz — {lbl}")
                    };
                    append_item(sub, id, &txt);
                }
                let sub_title = to_wide("CPU Thermal Ceiling");
                AppendMenuW(menu, MF_POPUP, sub as usize, sub_title.as_ptr());
            }

            AppendMenuW(menu, MF_SEPARATOR, 0, std::ptr::null());
            append_item(menu, MENU_PURGE_RAM, "Purge Standby RAM Now");
            append_item(menu, MENU_CLEAN_TEMP, "Clean Temp & %TEMP% Now");
            AppendMenuW(menu, MF_SEPARATOR, 0, std::ptr::null());
            append_item(menu, MENU_EXIT, "Exit FrameGuardia (Restore Normal)");

            let mut pt = POINT { x: 0, y: 0 };
            GetCursorPos(&mut pt);
            SetForegroundWindow(self.hwnd);
            let cmd = TrackPopupMenu(
                menu,
                TPM_LEFTALIGN | TPM_BOTTOMALIGN | TPM_RETURNCMD,
                pt.x,
                pt.y,
                0,
                self.hwnd,
                std::ptr::null(),
            ) as u32;
            DestroyMenu(menu);
            if cmd != 0 {
                Some(cmd)
            } else {
                None
            }
        }
    }

    fn base_nid(&self) -> NOTIFYICONDATAW {
        let mut nid: NOTIFYICONDATAW = unsafe { std::mem::zeroed() };
        nid.cbSize = std::mem::size_of::<NOTIFYICONDATAW>() as u32;
        nid.hWnd = self.hwnd;
        nid.uID = self.icon_id;
        nid
    }
}

impl Drop for NativeTray {
    fn drop(&mut self) {
        unsafe {
            if self.added {
                let nid = self.base_nid();
                Shell_NotifyIconW(NIM_DELETE, &nid);
                self.added = false;
            }
            if !self.current_icon.is_null() {
                DestroyIcon(self.current_icon);
                self.current_icon = std::ptr::null_mut();
            }
        }
    }
}

fn append_item(menu: windows_sys::Win32::UI::WindowsAndMessaging::HMENU, id: u32, text: &str) {
    let w = to_wide(text);
    unsafe {
        AppendMenuW(menu, MF_STRING, id as usize, w.as_ptr());
    }
}

fn to_wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

fn write_wide_slice(dst: &mut [u16], s: &str) {
    dst.fill(0);
    let max_len = dst.len().saturating_sub(1);
    for (i, ch) in s.encode_utf16().take(max_len).enumerate() {
        dst[i] = ch;
    }
}

/// Loads the embedded multi-resolution FrameGuardia app icon (resource ID 1),
/// falling back to the tiled software-rendered Silicon Frame-Lock HICON.
pub fn load_app_icon(size: i32) -> HICON {
    unsafe {
        let hinst = GetModuleHandleW(std::ptr::null());
        let icon = LoadImageW(
            hinst,
            1usize as *const u16,
            IMAGE_ICON,
            size,
            size,
            LR_DEFAULTCOLOR,
        ) as HICON;
        if !icon.is_null() {
            return icon;
        }
    }
    create_logo_hicon(size.max(16), theme::EMERALD_BRIGHT, true, size <= 24)
}

/// Renders a crisp 32x32 anti-aliased FrameGuardia Silicon Frame-Lock badge HICON
/// tinted to the live system state (Cyan Standby / Emerald Active Cool / Amber Thermal Guard).
pub fn create_badge_icon(state: TrayVisualState) -> HICON {
    let accent = match state {
        TrayVisualState::Standby => theme::CYAN,
        TrayVisualState::ActiveCool => theme::EMERALD_BRIGHT,
        TrayVisualState::ThermalGuard => theme::AMBER,
    };
    create_logo_hicon(32, accent, false, true)
}

fn create_logo_hicon(size: i32, accent: theme::Color, with_tile: bool, small_opt: bool) -> HICON {
    let n = size.max(16);
    let src = render_brand_logo_bgra(n, accent, with_tile, small_opt);

    unsafe {
        let bmi = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: n,
                biHeight: -n,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB,
                biSizeImage: 0,
                biXPelsPerMeter: 0,
                biYPelsPerMeter: 0,
                biClrUsed: 0,
                biClrImportant: 0,
            },
            bmiColors: [std::mem::zeroed(); 1],
        };
        let mut bits: *mut c_void = std::ptr::null_mut();
        let hbm_color: HBITMAP = CreateDIBSection(
            std::ptr::null_mut(),
            &bmi,
            DIB_RGB_COLORS,
            &mut bits,
            std::ptr::null_mut(),
            0,
        );
        if hbm_color.is_null() || bits.is_null() {
            return std::ptr::null_mut();
        }

        let px = std::slice::from_raw_parts_mut(bits as *mut u32, (n * n) as usize);
        px.copy_from_slice(&src);

        let hbm_mask: HBITMAP = CreateBitmap(n, n, 1, 1, std::ptr::null());
        let ii = ICONINFO {
            fIcon: 1,
            xHotspot: 0,
            yHotspot: 0,
            hbmMask: hbm_mask,
            hbmColor: hbm_color,
        };
        let icon = CreateIconIndirect(&ii);
        DeleteObject(hbm_color as HGDIOBJ);
        DeleteObject(hbm_mask as HGDIOBJ);
        icon
    }
}
