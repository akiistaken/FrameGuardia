//! Animated Native Win32 Neo's Noir Optimization Toast.
//! Smooth cubic-eased slide-in + fade-in, animated emerald countdown progress sweep,
//! smooth slide-out + fade-out, and complete HWND/buffer teardown on dismiss (0 KB idle RAM).

use crate::canvas::{make_font, Align, Rect, Surface};
use crate::engine::ToastPayload;
use crate::theme::{self, Color};
use std::ffi::c_void;
use std::sync::Once;
use std::time::Instant;
use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, SIZE, WPARAM};
use windows_sys::Win32::Graphics::Gdi::{
    DeleteObject, AC_SRC_ALPHA, AC_SRC_OVER, BLENDFUNCTION, HGDIOBJ,
};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, GetWindowLongPtrW, KillTimer, RegisterClassW,
    SetTimer, SetWindowLongPtrW, ShowWindow, SystemParametersInfoW, UpdateLayeredWindow,
    CREATESTRUCTW, GWLP_USERDATA, SPI_GETWORKAREA, SW_SHOWNOACTIVATE, ULW_ALPHA, WM_CREATE,
    WM_DESTROY, WM_TIMER, WNDCLASSW, WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW,
    WS_EX_TOPMOST, WS_EX_TRANSPARENT, WS_POPUP,
};

const TOAST_CLASS: &str = "FrameGuard_AnimToast_v2";
const TIMER_ANIM: usize = 1;
const FRAME_MS: u32 = 25; // ~40 FPS during brief 4.2s toast lifetime
const TOAST_W: i32 = 360;
const TOAST_H: i32 = 76;

const IN_MS: f32 = 240.0;
const HOLD_MS: f32 = 3600.0;
const OUT_MS: f32 = 260.0;
const TOTAL_MS: f32 = IN_MS + HOLD_MS + OUT_MS;

static REGISTER_ONCE: Once = Once::new();

struct ToastAnimState {
    surf: Surface,
    base_x: i32,
    base_y: i32,
    accent: Color,
    start: Instant,
    last_bar_w: i32,
}

pub struct ToastManager {
    hwnd: HWND,
}

impl ToastManager {
    pub fn new() -> Self {
        Self {
            hwnd: std::ptr::null_mut(),
        }
    }

    pub fn show(&mut self, payload: &ToastPayload) {
        self.dismiss();
        ensure_registered();

        let (base_x, base_y) = toast_position(TOAST_W, TOAST_H);
        let accent = if payload.accent_emerald {
            theme::EMERALD_BRIGHT
        } else {
            theme::CYAN
        };
        let Some(surf) = build_toast_surface(payload, accent) else {
            return;
        };

        let anim = Box::new(ToastAnimState {
            surf,
            base_x,
            base_y,
            accent,
            start: Instant::now(),
            last_bar_w: TOAST_W - 24,
        });
        let ptr = Box::into_raw(anim);

        let class_w = to_wide(TOAST_CLASS);
        let title_w = to_wide("FrameGuard Notification");

        unsafe {
            let hinst = GetModuleHandleW(std::ptr::null());
            let hwnd = CreateWindowExW(
                WS_EX_TOPMOST
                    | WS_EX_TOOLWINDOW
                    | WS_EX_NOACTIVATE
                    | WS_EX_LAYERED
                    | WS_EX_TRANSPARENT,
                class_w.as_ptr(),
                title_w.as_ptr(),
                WS_POPUP,
                base_x,
                base_y + 26,
                TOAST_W,
                TOAST_H,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                hinst,
                ptr as *const c_void,
            );
            if hwnd.is_null() {
                drop(Box::from_raw(ptr));
                return;
            }
            self.hwnd = hwnd;
            present_frame(hwnd, &mut *ptr);
            ShowWindow(hwnd, SW_SHOWNOACTIVATE);
            SetTimer(hwnd, TIMER_ANIM, FRAME_MS, None);
        }
    }

    pub fn dismiss(&mut self) {
        if !self.hwnd.is_null() {
            unsafe {
                KillTimer(self.hwnd, TIMER_ANIM);
                DestroyWindow(self.hwnd);
            }
            self.hwnd = std::ptr::null_mut();
        }
    }
}

impl Drop for ToastManager {
    fn drop(&mut self) {
        self.dismiss();
    }
}

fn ensure_registered() {
    REGISTER_ONCE.call_once(|| {
        let class_w = to_wide(TOAST_CLASS);
        unsafe {
            let hinst = GetModuleHandleW(std::ptr::null());
            let wc = WNDCLASSW {
                style: 0,
                lpfnWndProc: Some(toast_wnd_proc),
                cbClsExtra: 0,
                cbWndExtra: 0,
                hInstance: hinst,
                hIcon: std::ptr::null_mut(),
                hCursor: std::ptr::null_mut(),
                hbrBackground: std::ptr::null_mut(),
                lpszMenuName: std::ptr::null(),
                lpszClassName: class_w.as_ptr(),
            };
            RegisterClassW(&wc);
        }
    });
}

unsafe extern "system" fn toast_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if msg == WM_CREATE {
        let cs = unsafe { &*(lparam as *const CREATESTRUCTW) };
        unsafe {
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, cs.lpCreateParams as isize);
        }
        return 0;
    }

    let ptr = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut ToastAnimState };
    match msg {
        WM_TIMER => {
            if wparam == TIMER_ANIM && !ptr.is_null() {
                let st = unsafe { &mut *ptr };
                if st.start.elapsed().as_secs_f32() * 1000.0 >= TOTAL_MS {
                    unsafe {
                        KillTimer(hwnd, TIMER_ANIM);
                        DestroyWindow(hwnd);
                    }
                } else {
                    present_frame(hwnd, st);
                }
            }
            0
        }
        WM_DESTROY => {
            if !ptr.is_null() {
                unsafe {
                    SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
                    drop(Box::from_raw(ptr));
                }
            }
            0
        }
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}

fn present_frame(hwnd: HWND, st: &mut ToastAnimState) {
    let elapsed_ms = st.start.elapsed().as_secs_f32() * 1000.0;

    let (alpha, dy) = if elapsed_ms < IN_MS {
        let t = (elapsed_ms / IN_MS).clamp(0.0, 1.0);
        // Cubic ease-out
        let e = 1.0 - (1.0 - t).powi(3);
        ((e * 255.0).round() as u8, ((1.0 - e) * 26.0).round() as i32)
    } else if elapsed_ms < IN_MS + HOLD_MS {
        // Update subtle 3px countdown progress bar along bottom edge
        let hold_t = ((elapsed_ms - IN_MS) / HOLD_MS).clamp(0.0, 1.0);
        let max_bar = TOAST_W - 28;
        let bar_w = ((1.0 - hold_t) * max_bar as f32).round() as i32;
        if bar_w != st.last_bar_w {
            let track = Rect::new(14, TOAST_H - 7, max_bar, 3);
            st.surf.fill_rect(track, Color::rgba(0x25, 0x28, 0x2E, 240));
            if bar_w > 0 {
                st.surf.fill_rect(Rect::new(14, TOAST_H - 7, bar_w, 3), st.accent);
            }
            st.last_bar_w = bar_w;
        }
        (255u8, 0)
    } else {
        let t = ((elapsed_ms - IN_MS - HOLD_MS) / OUT_MS).clamp(0.0, 1.0);
        // Cubic ease-in
        let e = t * t * t;
        (((1.0 - e) * 255.0).round() as u8, (e * 18.0).round() as i32)
    };

    let pt_dst = POINT {
        x: st.base_x,
        y: st.base_y + dy,
    };
    let pt_src = POINT { x: 0, y: 0 };
    let size = SIZE {
        cx: TOAST_W,
        cy: TOAST_H,
    };
    let blend = BLENDFUNCTION {
        BlendOp: AC_SRC_OVER as u8,
        BlendFlags: 0,
        SourceConstantAlpha: alpha,
        AlphaFormat: AC_SRC_ALPHA as u8,
    };

    unsafe {
        UpdateLayeredWindow(
            hwnd,
            std::ptr::null_mut(),
            &pt_dst,
            &size,
            st.surf.hdc,
            &pt_src,
            0,
            &blend,
            ULW_ALPHA,
        );
    }
}

fn build_toast_surface(payload: &ToastPayload, accent: Color) -> Option<Surface> {
    let mut surf = Surface::new_transparent(TOAST_W, TOAST_H)?;

    surf.fill_rounded_rect(
        Rect::new(1, 1, TOAST_W - 2, TOAST_H - 2),
        12.0,
        Color::rgba(0x13, 0x14, 0x17, 244),
        Some(accent.with_alpha(135)),
    );
    surf.fill_rounded_rect(Rect::new(10, 14, 4, TOAST_H - 30), 2.0, accent, None);
    surf.fill_circle(28.0, 23.0, 4.0, accent);

    // Initial full countdown bar
    surf.fill_rect(Rect::new(14, TOAST_H - 7, TOAST_W - 28, 3), accent);

    let f_tag = make_font("Segoe UI", -10, 700, false);
    let f_title = make_font("Segoe UI", -14, 700, false);
    let f_sub = make_font("Segoe UI", -11, 400, false);

    surf.draw_text_layered(
        "FRAMEGUARD · OPTIMIZING",
        Rect::new(38, 14, 200, 16),
        f_tag,
        accent,
        Align::Left,
        false,
    );
    surf.draw_text_layered(
        &payload.title,
        Rect::new(24, 29, TOAST_W - 36, 20),
        f_title,
        theme::TEXT_PRIMARY,
        Align::Left,
        false,
    );
    surf.draw_text_layered(
        &payload.subtitle,
        Rect::new(24, 48, TOAST_W - 36, 16),
        f_sub,
        theme::TEXT_SECONDARY,
        Align::Left,
        false,
    );

    unsafe {
        DeleteObject(f_tag as HGDIOBJ);
        DeleteObject(f_title as HGDIOBJ);
        DeleteObject(f_sub as HGDIOBJ);
    }
    Some(surf)
}

fn toast_position(w: i32, h: i32) -> (i32, i32) {
    let mut work = RECT {
        left: 0,
        top: 0,
        right: 1920,
        bottom: 1040,
    };
    unsafe {
        SystemParametersInfoW(
            SPI_GETWORKAREA,
            0,
            &mut work as *mut RECT as *mut _,
            0,
        );
    }
    (work.right - w - 18, work.bottom - h - 18)
}

fn to_wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}
