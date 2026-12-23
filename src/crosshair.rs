//! Anti-cheat-safe external Crosshair Overlay supporting fully customisable Vector shapes
//! AND custom 32-bit transparent PNG images (decoded natively via Windows GDI+, zero extra crates).
//! Renders ONCE per settings change -> 0.000% steady-state CPU during gameplay!

use crate::canvas::{Rect, Surface};
use crate::config::{parse_hex_rgb, CrosshairConfig, CrosshairMode, CrosshairShape};
use crate::theme::Color;
use libloading::{Library, Symbol};
use std::ffi::c_void;
use std::sync::{Once, OnceLock};
use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, SIZE, WPARAM};
use windows_sys::Win32::Graphics::Gdi::{AC_SRC_ALPHA, AC_SRC_OVER, BLENDFUNCTION};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, GetSystemMetrics, RegisterClassW,
    SetWindowPos, ShowWindow, UpdateLayeredWindow, HWND_TOPMOST, SM_CXSCREEN, SM_CYSCREEN,
    SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SW_HIDE, SW_SHOWNOACTIVATE, ULW_ALPHA, WNDCLASSW,
    WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_EX_TRANSPARENT, WS_POPUP,
};

const XHAIR_CLASS: &str = "FrameGuardia_Crosshair_v1";
const CANVAS_SIZE: i32 = 144;
static REGISTER_ONCE: Once = Once::new();

#[derive(Clone)]
pub struct DecodedPng {
    pub path: String,
    pub size: u16,
    pub w: i32,
    pub h: i32,
    pub bgra: Vec<u32>,
}

#[derive(Debug, Clone, Copy)]
pub struct MonitorBounds {
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
    pub primary: bool,
}

#[repr(C)]
struct MonitorInfo {
    cb_size: u32,
    rc_monitor: RECT,
    rc_work: RECT,
    dw_flags: u32,
}
#[repr(C)]
struct CursorInfo {
    cb_size: u32,
    flags: u32,
    h_cursor: *mut c_void,
    pt_screen_pos: POINT,
}

type MonitorEnumProc = unsafe extern "system" fn(*mut c_void, *mut c_void, *const RECT, isize) -> i32;
type FnEnumDisplayMonitors =
    unsafe extern "system" fn(*mut c_void, *const RECT, MonitorEnumProc, isize) -> i32;
type FnGetMonitorInfoW = unsafe extern "system" fn(*mut c_void, *mut MonitorInfo) -> i32;
type FnGetCursorInfo = unsafe extern "system" fn(*mut CursorInfo) -> i32;

struct CachedUser32 {
    _lib: Library,
    enum_monitors: Option<FnEnumDisplayMonitors>,
    get_monitor_info: Option<FnGetMonitorInfoW>,
    get_cursor_info: Option<FnGetCursorInfo>,
}
unsafe impl Send for CachedUser32 {}
unsafe impl Sync for CachedUser32 {}

fn user32_api() -> Option<&'static CachedUser32> {
    static CELL: OnceLock<Option<CachedUser32>> = OnceLock::new();
    CELL.get_or_init(|| unsafe {
        let lib = Library::new("user32.dll").ok()?;
        let enum_monitors = lib
            .get::<FnEnumDisplayMonitors>(b"EnumDisplayMonitors\0")
            .ok()
            .map(|f| *f);
        let get_monitor_info = lib
            .get::<FnGetMonitorInfoW>(b"GetMonitorInfoW\0")
            .ok()
            .map(|f| *f);
        let get_cursor_info = lib
            .get::<FnGetCursorInfo>(b"GetCursorInfo\0")
            .ok()
            .map(|f| *f);
        Some(CachedUser32 {
            _lib: lib,
            enum_monitors,
            get_monitor_info,
            get_cursor_info,
        })
    })
    .as_ref()
}

/// Enumerates connected Windows displays (primary monitor always placed at index 0).
pub fn enumerate_monitors() -> Vec<MonitorBounds> {
    struct Ctx {
        get_info: FnGetMonitorInfoW,
        list: Vec<MonitorBounds>,
    }

    unsafe extern "system" fn cb(
        hmon: *mut c_void,
        _hdc: *mut c_void,
        rc: *const RECT,
        data: isize,
    ) -> i32 {
        if data == 0 {
            return 1;
        }
        let ctx = unsafe { &mut *(data as *mut Ctx) };
        let mut mi = MonitorInfo {
            cb_size: std::mem::size_of::<MonitorInfo>() as u32,
            rc_monitor: RECT {
                left: 0,
                top: 0,
                right: 0,
                bottom: 0,
            },
            rc_work: RECT {
                left: 0,
                top: 0,
                right: 0,
                bottom: 0,
            },
            dw_flags: 0,
        };
        let (r, primary) = if unsafe { (ctx.get_info)(hmon, &mut mi) } != 0 {
            (mi.rc_monitor, (mi.dw_flags & 1) != 0)
        } else if !rc.is_null() {
            (unsafe { *rc }, false)
        } else {
            return 1;
        };
        let w = (r.right - r.left).max(1);
        let h = (r.bottom - r.top).max(1);
        ctx.list.push(MonitorBounds {
            x: r.left,
            y: r.top,
            w,
            h,
            primary,
        });
        1
    }

    let mut ctx_list: Vec<MonitorBounds> = Vec::new();
    if let Some(api) = user32_api() {
        if let (Some(enum_fn), Some(info_fn)) = (api.enum_monitors, api.get_monitor_info) {
            let mut ctx = Ctx {
                get_info: info_fn,
                list: Vec::new(),
            };
            unsafe {
                let _ = enum_fn(
                    std::ptr::null_mut(),
                    std::ptr::null(),
                    cb,
                    &mut ctx as *mut Ctx as isize,
                );
            }
            ctx_list = ctx.list;
        }
    }

    if ctx_list.is_empty() {
        let sw = unsafe { GetSystemMetrics(SM_CXSCREEN) }.max(800);
        let sh = unsafe { GetSystemMetrics(SM_CYSCREEN) }.max(600);
        ctx_list.push(MonitorBounds {
            x: 0,
            y: 0,
            w: sw,
            h: sh,
            primary: true,
        });
    } else {
        // Put primary monitor at index 0, remaining monitors ordered left-to-right
        ctx_list.sort_by(|a, b| b.primary.cmp(&a.primary).then(a.x.cmp(&b.x)));
    }
    ctx_list
}

pub fn monitor_count() -> usize {
    enumerate_monitors().len().max(1)
}

/// Returns `true` when the standard Windows mouse cursor is currently visible on screen
/// (e.g., buy menus, inventory, scoreboard, desktop). Zero injection, cached function pointer (~1 µs).
pub fn is_system_cursor_visible() -> bool {
    const CURSOR_SHOWING: u32 = 0x0000_0001;
    if let Some(f) = user32_api().and_then(|a| a.get_cursor_info) {
        let mut ci = CursorInfo {
            cb_size: std::mem::size_of::<CursorInfo>() as u32,
            flags: 0,
            h_cursor: std::ptr::null_mut(),
            pt_screen_pos: POINT { x: 0, y: 0 },
        };
        if unsafe { f(&mut ci) } != 0 {
            return (ci.flags & CURSOR_SHOWING) != 0;
        }
    }
    false
}

pub struct CrosshairOverlay {
    hwnd: HWND,
    last_sig: String,
    cached_png: Option<DecodedPng>,
    ads_hidden: bool,
    cursor_hidden: bool,
    actually_hidden: bool,
}

impl CrosshairOverlay {
    pub fn new() -> Self {
        Self {
            hwnd: std::ptr::null_mut(),
            last_sig: String::new(),
            cached_png: None,
            ads_hidden: false,
            cursor_hidden: false,
            actually_hidden: false,
        }
    }

    pub fn is_visible(&self) -> bool {
        !self.hwnd.is_null()
    }

    fn sync_window_visibility(&mut self) {
        let should_hide = self.ads_hidden || self.cursor_hidden;
        if self.actually_hidden == should_hide {
            return;
        }
        self.actually_hidden = should_hide;
        if !self.hwnd.is_null() {
            unsafe {
                ShowWindow(
                    self.hwnd,
                    if should_hide { SW_HIDE } else { SW_SHOWNOACTIVATE },
                );
            }
        }
    }

    /// Zero-CPU instant hide/show triggered by Win32 Raw Input RMB down/up when `hide_on_ads` is on.
    pub fn set_ads_hidden(&mut self, hidden: bool) {
        self.ads_hidden = hidden;
        self.sync_window_visibility();
    }

    /// Lightweight cursor visibility poll (called on 150ms timer ONLY when `hide_on_cursor` is active).
    pub fn poll_cursor_visibility(&mut self, hide_on_cursor: bool) {
        let next = if hide_on_cursor && !self.hwnd.is_null() {
            is_system_cursor_visible()
        } else {
            false
        };
        if self.cursor_hidden != next {
            self.cursor_hidden = next;
            self.sync_window_visibility();
        }
    }

    pub fn hide(&mut self) {
        if !self.hwnd.is_null() {
            unsafe {
                DestroyWindow(self.hwnd);
            }
            self.hwnd = std::ptr::null_mut();
        }
        self.ads_hidden = false;
        self.cursor_hidden = false;
        self.actually_hidden = false;
        self.last_sig.clear();
        self.cached_png = None;
    }

    pub fn update(&mut self, visible: bool, cfg: &CrosshairConfig) {
        if !visible {
            self.hide();
            return;
        }

        if !cfg.hide_on_ads && self.ads_hidden {
            self.ads_hidden = false;
        }
        if !cfg.hide_on_cursor && self.cursor_hidden {
            self.cursor_hidden = false;
        }
        self.sync_window_visibility();

        let mons = enumerate_monitors();
        let mon = mons
            .get(cfg.monitor_index as usize)
            .copied()
            .unwrap_or(mons[0]);

        let sig = format!(
            "{:?}|{:?}|{}|{}|{}|{}|{}|{}|{}|{}|{}|{}|{}|{}|{}|{}|{}@{},{}x{}",
            cfg.mode,
            cfg.shape,
            cfg.length,
            cfg.thickness,
            cfg.gap,
            cfg.center_dot,
            cfg.dot_radius,
            cfg.circle_radius,
            cfg.outline,
            cfg.outline_thickness,
            cfg.color_hex,
            cfg.opacity,
            cfg.offset_x,
            cfg.offset_y,
            cfg.png_path,
            cfg.png_size,
            cfg.monitor_index,
            mon.x,
            mon.y,
            mon.w * 10000 + mon.h
        );

        // Zero-CPU fast path: static crosshair only renders when config or monitor geometry changes!
        // Re-assert topmost Z-order so borderless/fullscreen games cannot bury it.
        if !self.hwnd.is_null() && self.last_sig == sig {
            if !self.actually_hidden {
                unsafe {
                    SetWindowPos(
                        self.hwnd,
                        HWND_TOPMOST,
                        0,
                        0,
                        0,
                        0,
                        SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
                    );
                }
            }
            return;
        }

        ensure_registered();
        if self.hwnd.is_null() {
            let class_w = to_wide(XHAIR_CLASS);
            let title_w = to_wide("FrameGuardia Crosshair");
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
                    0,
                    0,
                    CANVAS_SIZE,
                    CANVAS_SIZE,
                    std::ptr::null_mut(),
                    std::ptr::null_mut(),
                    hinst,
                    std::ptr::null(),
                );
                if hwnd.is_null() {
                    return;
                }
                self.hwnd = hwnd;
                if !self.actually_hidden {
                    ShowWindow(hwnd, SW_SHOWNOACTIVATE);
                }
            }
        }

        // Load or reuse decoded PNG if in PNG mode
        if cfg.mode == CrosshairMode::Png && !cfg.png_path.is_empty() {
            let need_reload = self
                .cached_png
                .as_ref()
                .map(|p| p.path != cfg.png_path || p.size != cfg.png_size)
                .unwrap_or(true);
            if need_reload {
                self.cached_png = load_png_scaled(&cfg.png_path, cfg.png_size.clamp(16, 128));
            }
        } else {
            self.cached_png = None;
        }

        let Some(mut surf) = Surface::new_transparent(CANVAS_SIZE, CANVAS_SIZE) else {
            return;
        };

        let cx = CANVAS_SIZE / 2;
        let cy = CANVAS_SIZE / 2;
        paint_crosshair(&mut surf, cx, cy, cfg, self.cached_png.as_ref());

        let px = mon.x + (mon.w - CANVAS_SIZE) / 2 + cfg.offset_x.clamp(-200, 200);
        let py = mon.y + (mon.h - CANVAS_SIZE) / 2 + cfg.offset_y.clamp(-200, 200);
        let pt_dst = POINT { x: px, y: py };
        let pt_src = POINT { x: 0, y: 0 };
        let size = SIZE {
            cx: CANVAS_SIZE,
            cy: CANVAS_SIZE,
        };
        let alpha = ((cfg.opacity.clamp(10, 100) as u32 * 255) / 100) as u8;
        let blend = BLENDFUNCTION {
            BlendOp: AC_SRC_OVER as u8,
            BlendFlags: 0,
            SourceConstantAlpha: alpha,
            AlphaFormat: AC_SRC_ALPHA as u8,
        };

        unsafe {
            UpdateLayeredWindow(
                self.hwnd,
                std::ptr::null_mut(),
                &pt_dst,
                &size,
                surf.hdc,
                &pt_src,
                0,
                &blend,
                ULW_ALPHA,
            );
            SetWindowPos(
                self.hwnd,
                HWND_TOPMOST,
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
            );
        }

        self.last_sig = sig;
    }
}

impl Drop for CrosshairOverlay {
    fn drop(&mut self) {
        self.hide();
    }
}

/// Shared crosshair renderer used by BOTH the live screen overlay AND the dashboard preview box.
pub fn paint_crosshair(
    surf: &mut Surface,
    cx: i32,
    cy: i32,
    cfg: &CrosshairConfig,
    png: Option<&DecodedPng>,
) {
    if cfg.mode == CrosshairMode::Png {
        if let Some(img) = png {
            let op = ((cfg.opacity.clamp(10, 100) as u32 * 255) / 100) as u8;
            surf.blit_premul_bgra(cx, cy, img.w, img.h, &img.bgra, op);
            return;
        }
    }

    let rgb = parse_hex_rgb(&cfg.color_hex, [0x00, 0xFF, 0x66]);
    let main_col = Color::rgb(rgb[0], rgb[1], rgb[2]);
    let out_col = Color::rgba(0, 0, 0, 225);

    let len = cfg.length.clamp(2, 32) as i32;
    let thick = cfg.thickness.clamp(1, 8) as i32;
    let gap = cfg.gap.clamp(0, 24) as i32;
    let ot = if cfg.outline { cfg.outline_thickness.clamp(1, 3) as i32 } else { 0 };
    let half_t = thick / 2;

    let draw_arm = |s: &mut Surface, r: Rect| {
        if ot > 0 {
            s.fill_rect(
                Rect::new(r.x - ot, r.y - ot, r.w + ot * 2, r.h + ot * 2),
                out_col,
            );
        }
        s.fill_rect(r, main_col);
    };

    match cfg.shape {
        CrosshairShape::Cross => {
            // Top, Bottom, Left, Right
            draw_arm(surf, Rect::new(cx - half_t, cy - gap - len, thick, len));
            draw_arm(surf, Rect::new(cx - half_t, cy + gap + (thick & 1), thick, len));
            draw_arm(surf, Rect::new(cx - gap - len, cy - half_t, len, thick));
            draw_arm(surf, Rect::new(cx + gap + (thick & 1), cy - half_t, len, thick));
        }
        CrosshairShape::TShape => {
            // Left, Right, Bottom (no top arm)
            draw_arm(surf, Rect::new(cx - half_t, cy + gap + (thick & 1), thick, len));
            draw_arm(surf, Rect::new(cx - gap - len, cy - half_t, len, thick));
            draw_arm(surf, Rect::new(cx + gap + (thick & 1), cy - half_t, len, thick));
        }
        CrosshairShape::Dot => {
            let dr = cfg.dot_radius.clamp(1, 8) as f32;
            if ot > 0 {
                surf.fill_circle(cx as f32, cy as f32, dr + ot as f32, out_col);
            }
            surf.fill_circle(cx as f32, cy as f32, dr, main_col);
            return;
        }
        CrosshairShape::CircleDot => {
            let cr = cfg.circle_radius.clamp(4, 36) as f32;
            let tf = thick as f32;
            if ot > 0 {
                surf.stroke_circle(cx as f32, cy as f32, cr, tf + (ot * 2) as f32, out_col);
            }
            surf.stroke_circle(cx as f32, cy as f32, cr, tf, main_col);
        }
        CrosshairShape::DiagonalX => {
            let d = 0.707_106_77f32;
            let g = gap as f32;
            let l = len as f32;
            let tf = thick as f32;
            let dirs = [(-1.0, -1.0), (1.0, -1.0), (-1.0, 1.0), (1.0, 1.0)];
            for (sx, sy) in dirs {
                let x0 = cx as f32 + sx * g * d;
                let y0 = cy as f32 + sy * g * d;
                let x1 = cx as f32 + sx * (g + l) * d;
                let y1 = cy as f32 + sy * (g + l) * d;
                if ot > 0 {
                    surf.draw_line_aa(x0, y0, x1, y1, tf + (ot * 2) as f32, out_col);
                }
                surf.draw_line_aa(x0, y0, x1, y1, tf, main_col);
            }
        }
    }

    if cfg.center_dot {
        let dr = cfg.dot_radius.clamp(1, 6) as f32;
        if ot > 0 {
            surf.fill_circle(cx as f32, cy as f32, dr + ot as f32, out_col);
        }
        surf.fill_circle(cx as f32, cy as f32, dr, main_col);
    }
}

/// Decodes and scales any local PNG file into premultiplied 32-bit BGRA using built-in Windows GDI+.
/// Unloads `gdiplus.dll` immediately on return so it leaves 0 KB overhead when idle.
pub fn load_png_scaled(path: &str, target_max_px: u16) -> Option<DecodedPng> {
    if path.trim().is_empty() || !std::path::Path::new(path).is_file() {
        return None;
    }

    #[repr(C)]
    struct GdiplusStartupInput {
        version: u32,
        debug_event_cb: *const c_void,
        suppress_bg_thread: i32,
        suppress_ext_codecs: i32,
    }
    #[repr(C)]
    struct GpRect {
        x: i32,
        y: i32,
        w: i32,
        h: i32,
    }
    #[repr(C)]
    struct BitmapData {
        width: u32,
        height: u32,
        stride: i32,
        pixel_format: i32,
        scan0: *mut u8,
        reserved: usize,
    }

    const PIXEL_FORMAT_32BPP_PARGB: i32 = 0x000E200B; // PixelFormat32bppPARGB (premultiplied BGRA!)
    const IMAGE_LOCK_MODE_READ: u32 = 1;
    const INTERPOLATION_HIGH_QUALITY_BICUBIC: i32 = 7;

    type FnStartup = unsafe extern "system" fn(*mut usize, *const GdiplusStartupInput, *mut c_void) -> i32;
    type FnShutdown = unsafe extern "system" fn(usize);
    type FnCreateBitmapFromFile = unsafe extern "system" fn(*const u16, *mut *mut c_void) -> i32;
    type FnGetDim = unsafe extern "system" fn(*mut c_void, *mut u32) -> i32;
    type FnCreateBitmapFromScan0 =
        unsafe extern "system" fn(i32, i32, i32, i32, *mut u8, *mut *mut c_void) -> i32;
    type FnGetGraphics = unsafe extern "system" fn(*mut c_void, *mut *mut c_void) -> i32;
    type FnSetInterp = unsafe extern "system" fn(*mut c_void, i32) -> i32;
    type FnDrawImageRectI =
        unsafe extern "system" fn(*mut c_void, *mut c_void, i32, i32, i32, i32) -> i32;
    type FnDeleteGraphics = unsafe extern "system" fn(*mut c_void) -> i32;
    type FnLockBits =
        unsafe extern "system" fn(*mut c_void, *const GpRect, u32, i32, *mut BitmapData) -> i32;
    type FnUnlockBits = unsafe extern "system" fn(*mut c_void, *mut BitmapData) -> i32;
    type FnDisposeImage = unsafe extern "system" fn(*mut c_void) -> i32;

    unsafe {
        let lib = Library::new("gdiplus.dll").ok()?;
        let startup: Symbol<FnStartup> = lib.get(b"GdiplusStartup\0").ok()?;
        let shutdown: Symbol<FnShutdown> = lib.get(b"GdiplusShutdown\0").ok()?;
        let from_file: Symbol<FnCreateBitmapFromFile> = lib.get(b"GdipCreateBitmapFromFile\0").ok()?;
        let get_w: Symbol<FnGetDim> = lib.get(b"GdipGetImageWidth\0").ok()?;
        let get_h: Symbol<FnGetDim> = lib.get(b"GdipGetImageHeight\0").ok()?;
        let create_bmp: Symbol<FnCreateBitmapFromScan0> =
            lib.get(b"GdipCreateBitmapFromScan0\0").ok()?;
        let get_gfx: Symbol<FnGetGraphics> = lib.get(b"GdipGetImageGraphicsContext\0").ok()?;
        let set_interp: Symbol<FnSetInterp> = lib.get(b"GdipSetInterpolationMode\0").ok()?;
        let draw_rect: Symbol<FnDrawImageRectI> = lib.get(b"GdipDrawImageRectI\0").ok()?;
        let del_gfx: Symbol<FnDeleteGraphics> = lib.get(b"GdipDeleteGraphics\0").ok()?;
        let lock_bits: Symbol<FnLockBits> = lib.get(b"GdipBitmapLockBits\0").ok()?;
        let unlock_bits: Symbol<FnUnlockBits> = lib.get(b"GdipBitmapUnlockBits\0").ok()?;
        let dispose_img: Symbol<FnDisposeImage> = lib.get(b"GdipDisposeImage\0").ok()?;

        let mut token: usize = 0;
        let input = GdiplusStartupInput {
            version: 1,
            debug_event_cb: std::ptr::null(),
            suppress_bg_thread: 0,
            suppress_ext_codecs: 0,
        };
        if startup(&mut token, &input, std::ptr::null_mut()) != 0 {
            return None;
        }

        let wide_path = to_wide(path);
        let mut src_img: *mut c_void = std::ptr::null_mut();
        if from_file(wide_path.as_ptr(), &mut src_img) != 0 || src_img.is_null() {
            shutdown(token);
            return None;
        }

        let (mut sw, mut sh) = (0u32, 0u32);
        let _ = get_w(src_img, &mut sw);
        let _ = get_h(src_img, &mut sh);
        if sw == 0 || sh == 0 {
            dispose_img(src_img);
            shutdown(token);
            return None;
        }

        // Preserve aspect ratio within target_max_px
        let max_side = target_max_px.clamp(16, 128) as f32;
        let scale = max_side / (sw.max(sh) as f32);
        let dw = ((sw as f32 * scale).round() as i32).clamp(4, 128);
        let dh = ((sh as f32 * scale).round() as i32).clamp(4, 128);

        let mut dst_bmp: *mut c_void = std::ptr::null_mut();
        if create_bmp(dw, dh, 0, PIXEL_FORMAT_32BPP_PARGB, std::ptr::null_mut(), &mut dst_bmp) != 0
            || dst_bmp.is_null()
        {
            dispose_img(src_img);
            shutdown(token);
            return None;
        }

        let mut gfx: *mut c_void = std::ptr::null_mut();
        if get_gfx(dst_bmp, &mut gfx) == 0 && !gfx.is_null() {
            let _ = set_interp(gfx, INTERPOLATION_HIGH_QUALITY_BICUBIC);
            let _ = draw_rect(gfx, src_img, 0, 0, dw, dh);
            let _ = del_gfx(gfx);
        }

        let mut bd: BitmapData = std::mem::zeroed();
        let rc = GpRect { x: 0, y: 0, w: dw, h: dh };
        let mut out_pixels = Vec::with_capacity((dw * dh) as usize);
        if lock_bits(dst_bmp, &rc, IMAGE_LOCK_MODE_READ, PIXEL_FORMAT_32BPP_PARGB, &mut bd) == 0
            && !bd.scan0.is_null()
        {
            let stride = bd.stride.unsigned_abs() as usize;
            for y in 0..dh as usize {
                let row_ptr = bd.scan0.add(y * stride) as *const u32;
                let row = std::slice::from_raw_parts(row_ptr, dw as usize);
                out_pixels.extend_from_slice(row);
            }
            let _ = unlock_bits(dst_bmp, &mut bd);
        }

        dispose_img(dst_bmp);
        dispose_img(src_img);
        shutdown(token);

        if out_pixels.len() == (dw * dh) as usize {
            Some(DecodedPng {
                path: path.to_string(),
                size: target_max_px,
                w: dw,
                h: dh,
                bgra: out_pixels,
            })
        } else {
            None
        }
    }
}

/// Opens a native Windows File Open dialog filtered to PNG images (via dynamic `comdlg32.dll`).
pub fn browse_png_file(owner: HWND) -> Option<String> {
    #[repr(C)]
    struct OpenFileNameW {
        l_struct_size: u32,
        hwnd_owner: HWND,
        h_instance: *mut c_void,
        lpstr_filter: *const u16,
        lpstr_custom_filter: *mut u16,
        n_max_cust_filter: u32,
        n_filter_index: u32,
        lpstr_file: *mut u16,
        n_max_file: u32,
        lpstr_file_title: *mut u16,
        n_max_file_title: u32,
        lpstr_initial_dir: *const u16,
        lpstr_title: *const u16,
        flags: u32,
        n_file_offset: u16,
        n_file_extension: u16,
        lpstr_def_ext: *const u16,
        l_cust_data: isize,
        lpfn_hook: *const c_void,
        lp_template_name: *const u16,
        pv_reserved: *mut c_void,
        dw_reserved: u32,
        flags_ex: u32,
    }

    type FnGetOpenFileNameW = unsafe extern "system" fn(*mut OpenFileNameW) -> i32;
    const OFN_FILEMUSTEXIST: u32 = 0x0000_1000;
    const OFN_PATHMUSTEXIST: u32 = 0x0000_0800;
    const OFN_NOCHANGEDIR: u32 = 0x0000_0008;

    let filter: Vec<u16> = "PNG Crosshair (*.png)\0*.png\0All Files (*.*)\0*.*\0\0"
        .encode_utf16()
        .collect();
    let title = to_wide("Select Custom PNG Crosshair");
    let mut file_buf = [0u16; 512];

    unsafe {
        let lib = Library::new("comdlg32.dll").ok()?;
        let f: Symbol<FnGetOpenFileNameW> = lib.get(b"GetOpenFileNameW\0").ok()?;
        let mut ofn: OpenFileNameW = std::mem::zeroed();
        ofn.l_struct_size = std::mem::size_of::<OpenFileNameW>() as u32;
        ofn.hwnd_owner = owner;
        ofn.lpstr_filter = filter.as_ptr();
        ofn.lpstr_file = file_buf.as_mut_ptr();
        ofn.n_max_file = file_buf.len() as u32;
        ofn.lpstr_title = title.as_ptr();
        ofn.flags = OFN_FILEMUSTEXIST | OFN_PATHMUSTEXIST | OFN_NOCHANGEDIR;

        if f(&mut ofn) != 0 {
            let len = file_buf.iter().position(|&c| c == 0).unwrap_or(0);
            if len > 0 {
                return Some(String::from_utf16_lossy(&file_buf[..len]));
            }
        }
    }
    None
}

fn ensure_registered() {
    REGISTER_ONCE.call_once(|| {
        let class_w = to_wide(XHAIR_CLASS);
        unsafe {
            let hinst = GetModuleHandleW(std::ptr::null());
            let wc = WNDCLASSW {
                style: 0,
                lpfnWndProc: Some(xhair_wnd_proc),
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

unsafe extern "system" fn xhair_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
}

fn to_wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}
