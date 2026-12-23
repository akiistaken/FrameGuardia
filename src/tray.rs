//! Pure Native Win32 System Tray icon and context menu (zero tray-icon/muda crate overhead).

use crate::engine::TrayVisualState;
use std::ffi::c_void;
use windows_sys::Win32::Foundation::{HWND, POINT};
use windows_sys::Win32::Graphics::Gdi::{
    CreateBitmap, CreateDIBSection, DeleteObject, BITMAPINFO, BITMAPINFOHEADER, BI_RGB,
    DIB_RGB_COLORS, HBITMAP, HGDIOBJ,
};
use windows_sys::Win32::UI::Shell::{
    Shell_NotifyIconW, NIF_ICON, NIF_MESSAGE, NIF_TIP, NIM_ADD, NIM_DELETE, NIM_MODIFY,
    NOTIFYICONDATAW,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreateIconIndirect, CreatePopupMenu, DestroyIcon, DestroyMenu, GetCursorPos,
    SetForegroundWindow, SetMenuDefaultItem, TrackPopupMenu, HICON, ICONINFO, MF_POPUP,
    MF_SEPARATOR, MF_STRING, TPM_BOTTOMALIGN, TPM_LEFTALIGN, TPM_RETURNCMD, WM_APP,
};

pub const WM_TRAY_ICON: u32 = WM_APP + 10;

pub const MENU_OPEN: u32 = 1001;
pub const MENU_TOGGLE_GAMING: u32 = 1002;
pub const MENU_TOGGLE_OVERLAY: u32 = 1003;
pub const MENU_TOGGLE_CROSSHAIR: u32 = 1004;
pub const MENU_CAP_2700: u32 = 1010;
pub const MENU_CAP_2900: u32 = 1011;
pub const MENU_CAP_3100: u32 = 1012;
pub const MENU_CAP_3400: u32 = 1013;
pub const MENU_CAP_3800: u32 = 1014;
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
        tray.add("FrameGuard v0.1.0 (beta) — Standby");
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
    ) -> Option<u32> {
        unsafe {
            let menu = CreatePopupMenu();
            if menu.is_null() {
                return None;
            }

            append_item(menu, MENU_OPEN, "Open FrameGuard Dashboard");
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
                append_item(sub, MENU_CAP_2700, "2700 MHz — Ultra-Cool");
                append_item(sub, MENU_CAP_2900, "2900 MHz — Cool");
                append_item(sub, MENU_CAP_3100, "3100 MHz — Balanced ★");
                append_item(sub, MENU_CAP_3400, "3400 MHz — Turbo");
                append_item(sub, MENU_CAP_3800, "Uncapped (Max Boost)");
                let sub_title = to_wide("CPU Thermal Ceiling");
                AppendMenuW(menu, MF_POPUP, sub as usize, sub_title.as_ptr());
            }

            AppendMenuW(menu, MF_SEPARATOR, 0, std::ptr::null());
            append_item(menu, MENU_PURGE_RAM, "Purge Standby RAM Now");
            append_item(menu, MENU_CLEAN_TEMP, "Clean Temp & %TEMP% Now");
            AppendMenuW(menu, MF_SEPARATOR, 0, std::ptr::null());
            append_item(menu, MENU_EXIT, "Exit FrameGuard (Restore Normal)");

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

/// Renders a crisp 32x32 anti-aliased FrameGuard badge HICON.
pub fn create_badge_icon(state: TrayVisualState) -> HICON {
    const N: i32 = 32;
    let rgb: [u8; 3] = match state {
        TrayVisualState::Standby => [56, 189, 248],      // Cyan
        TrayVisualState::ActiveCool => [22, 199, 132],   // Neo's Noir Emerald
        TrayVisualState::ThermalGuard => [245, 158, 11], // Amber
    };

    unsafe {
        let bmi = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: N,
                biHeight: -N,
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

        let px = std::slice::from_raw_parts_mut(bits as *mut u32, (N * N) as usize);
        let cx = 15.5f32;
        let cy = 15.5f32;
        for y in 0..N {
            for x in 0..N {
                let dx = x as f32 - cx;
                let dy = y as f32 - cy;
                let dist = (dx * dx + dy * dy).sqrt();
                let idx = (y * N + x) as usize;

                if dist <= 15.0 {
                    let edge_a = ((15.0 - dist).clamp(0.0, 1.0) * 255.0) as u32;
                    let is_ring = dist >= 11.6;
                    let in_bolt = (dx.abs() < 4.5 && dy > -7.2 && dy < 7.2)
                        && ((dy < 1.0 && dx < 2.2) || (dy >= -1.0 && dx > -2.2));
                    let (r, g, b) = if is_ring || in_bolt {
                        (rgb[0] as u32, rgb[1] as u32, rgb[2] as u32)
                    } else {
                        (14, 15, 18)
                    };
                    px[idx] = b | (g << 8) | (r << 16) | (edge_a << 24);
                } else {
                    px[idx] = 0;
                }
            }
        }

        let hbm_mask: HBITMAP = CreateBitmap(N, N, 1, 1, std::ptr::null());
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
