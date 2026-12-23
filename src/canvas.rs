//! Zero-dependency anti-aliased 2D/SDF software canvas backed by a transient Win32 32-bit DIB,
//! paired with native Win32 ClearType GDI text rendering.
//! Designed to stay strictly within <=5 MB RAM (buffers live only during WM_PAINT / redraw).

use crate::theme::Color;
use std::ffi::c_void;
use windows_sys::Win32::Foundation::RECT;
use windows_sys::Win32::Graphics::Gdi::{
    BitBlt, CreateCompatibleDC, CreateDIBSection, CreateFontW, DeleteDC, DeleteObject, DrawTextW,
    SelectObject, SetBkMode, SetTextColor, ANTIALIASED_QUALITY, BITMAPINFO, BITMAPINFOHEADER,
    BI_RGB, CLEARTYPE_QUALITY, CLIP_DEFAULT_PRECIS, DEFAULT_CHARSET, DEFAULT_PITCH,
    DIB_RGB_COLORS, DT_CALCRECT, DT_CENTER, DT_END_ELLIPSIS, DT_LEFT, DT_NOPREFIX, DT_RIGHT,
    DT_SINGLELINE, DT_VCENTER, FF_DONTCARE, HBITMAP, HDC, HFONT, HGDIOBJ, OUT_DEFAULT_PRECIS,
    SRCCOPY, TRANSPARENT,
};

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Rect {
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
}

impl Rect {
    pub const fn new(x: i32, y: i32, w: i32, h: i32) -> Self {
        Self { x, y, w, h }
    }

    pub const fn right(self) -> i32 {
        self.x + self.w
    }

    pub const fn bottom(self) -> i32 {
        self.y + self.h
    }

    pub const fn contains(self, px: i32, py: i32) -> bool {
        px >= self.x && px < self.x + self.w && py >= self.y && py < self.y + self.h
    }

    pub const fn inset(self, pad: i32) -> Self {
        Self {
            x: self.x + pad,
            y: self.y + pad,
            w: if self.w > pad * 2 { self.w - pad * 2 } else { 0 },
            h: if self.h > pad * 2 { self.h - pad * 2 } else { 0 },
        }
    }

    pub fn intersect(self, other: Self) -> Self {
        let x0 = self.x.max(other.x);
        let y0 = self.y.max(other.y);
        let x1 = self.right().min(other.right());
        let y1 = self.bottom().min(other.bottom());
        Self {
            x: x0,
            y: y0,
            w: (x1 - x0).max(0),
            h: (y1 - y0).max(0),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Align {
    Left,
    Center,
    Right,
}

/// Cached pool of lightweight Win32 GDI fonts for the main Neo's Noir dashboard.
pub struct FontSet {
    pub sans_11: HFONT,
    pub sans_11_bold: HFONT,
    pub sans_12: HFONT,
    pub sans_12_semi: HFONT,
    pub sans_13: HFONT,
    pub sans_13_semi: HFONT,
    pub sans_14_bold: HFONT,
    pub sans_17_bold: HFONT,
    pub sans_22_bold: HFONT,
    pub sans_24_extra: HFONT,
    pub mono_11: HFONT,
    pub mono_12: HFONT,
}

impl FontSet {
    pub fn new(dpi: u32) -> Self {
        let sc = |px: i32| -((px * dpi as i32 + 48) / 96);
        Self {
            sans_11: make_font("Segoe UI", sc(11), 400, true),
            sans_11_bold: make_font("Segoe UI", sc(11), 700, true),
            sans_12: make_font("Segoe UI", sc(12), 400, true),
            sans_12_semi: make_font("Segoe UI", sc(12), 600, true),
            sans_13: make_font("Segoe UI", sc(13), 400, true),
            sans_13_semi: make_font("Segoe UI", sc(13), 600, true),
            sans_14_bold: make_font("Segoe UI", sc(14), 700, true),
            sans_17_bold: make_font("Segoe UI", sc(17), 700, true),
            sans_22_bold: make_font("Segoe UI", sc(22), 700, true),
            sans_24_extra: make_font("Segoe UI", sc(24), 800, true),
            mono_11: make_font("Consolas", sc(11), 400, true),
            mono_12: make_font("Consolas", sc(12), 600, true),
        }
    }
}

impl Drop for FontSet {
    fn drop(&mut self) {
        let all = [
            self.sans_11,
            self.sans_11_bold,
            self.sans_12,
            self.sans_12_semi,
            self.sans_13,
            self.sans_13_semi,
            self.sans_14_bold,
            self.sans_17_bold,
            self.sans_22_bold,
            self.sans_24_extra,
            self.mono_11,
            self.mono_12,
        ];
        unsafe {
            for f in all {
                if !f.is_null() {
                    DeleteObject(f as HGDIOBJ);
                }
            }
        }
    }
}

pub fn make_font(face: &str, height: i32, weight: i32, cleartype: bool) -> HFONT {
    let mut face_w = [0u16; 32];
    for (i, ch) in face.encode_utf16().take(31).enumerate() {
        face_w[i] = ch;
    }
    unsafe {
        CreateFontW(
            height,
            0,
            0,
            0,
            weight,
            0,
            0,
            0,
            DEFAULT_CHARSET as u32,
            OUT_DEFAULT_PRECIS as u32,
            CLIP_DEFAULT_PRECIS as u32,
            if cleartype {
                CLEARTYPE_QUALITY as u32
            } else {
                ANTIALIASED_QUALITY as u32
            },
            (DEFAULT_PITCH | FF_DONTCARE) as u32,
            face_w.as_ptr(),
        )
    }
}

/// Transient 32-bit BGRA Win32 DIB surface with anti-aliased SDF drawing & ClearType text.
pub struct Surface {
    pub hdc: HDC,
    hbmp: HBITMAP,
    old_bmp: HGDIOBJ,
    bits: *mut u32,
    pub width: i32,
    pub height: i32,
    pub clip: Rect,
    pub premultiplied: bool,
}

impl Surface {
    pub fn new_opaque(width: i32, height: i32, bg: Color) -> Option<Self> {
        let mut s = Self::alloc(width, height, false)?;
        let px = bg.bgra_opaque();
        let slice = s.pixels_mut();
        slice.fill(px);
        Some(s)
    }

    pub fn new_transparent(width: i32, height: i32) -> Option<Self> {
        let mut s = Self::alloc(width, height, true)?;
        s.pixels_mut().fill(0);
        Some(s)
    }

    fn alloc(width: i32, height: i32, premultiplied: bool) -> Option<Self> {
        if width <= 0 || height <= 0 {
            return None;
        }
        unsafe {
            let hdc = CreateCompatibleDC(std::ptr::null_mut());
            if hdc.is_null() {
                return None;
            }
            let bmi = BITMAPINFO {
                bmiHeader: BITMAPINFOHEADER {
                    biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                    biWidth: width,
                    biHeight: -height, // Top-down DIB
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
            let hbmp = CreateDIBSection(
                hdc,
                &bmi,
                DIB_RGB_COLORS,
                &mut bits,
                std::ptr::null_mut(),
                0,
            );
            if hbmp.is_null() || bits.is_null() {
                DeleteDC(hdc);
                return None;
            }
            let old_bmp = SelectObject(hdc, hbmp as HGDIOBJ);
            SetBkMode(hdc, TRANSPARENT as i32);
            Some(Self {
                hdc,
                hbmp,
                old_bmp,
                bits: bits as *mut u32,
                width,
                height,
                clip: Rect::new(0, 0, width, height),
                premultiplied,
            })
        }
    }

    #[inline]
    fn pixels_mut(&mut self) -> &mut [u32] {
        let len = (self.width as usize) * (self.height as usize);
        unsafe { std::slice::from_raw_parts_mut(self.bits, len) }
    }

    #[inline]
    fn pixels(&self) -> &[u32] {
        let len = (self.width as usize) * (self.height as usize);
        unsafe { std::slice::from_raw_parts(self.bits, len) }
    }

    pub fn push_clip(&mut self, r: Rect) -> Rect {
        let prev = self.clip;
        self.clip = prev.intersect(r);
        prev
    }

    pub fn pop_clip(&mut self, prev: Rect) {
        self.clip = prev;
    }

    pub fn blit_to(&self, dst: HDC, dst_x: i32, dst_y: i32) {
        unsafe {
            BitBlt(dst, dst_x, dst_y, self.width, self.height, self.hdc, 0, 0, SRCCOPY);
        }
    }

    /// Alpha-blends a premultiplied BGRA bitmap centered at (cx, cy) with optional master opacity (0..=255).
    pub fn blit_premul_bgra(&mut self, cx: i32, cy: i32, sw: i32, sh: i32, src: &[u32], opacity: u8) {
        if sw <= 0 || sh <= 0 || opacity == 0 || src.len() < (sw * sh) as usize {
            return;
        }
        let x0 = cx - sw / 2;
        let y0 = cy - sh / 2;
        let op = opacity as u32;
        for sy in 0..sh {
            let dy = y0 + sy;
            if dy < self.clip.y || dy >= self.clip.bottom() {
                continue;
            }
            let srow = (sy * sw) as usize;
            let drow = (dy * self.width) as usize;
            for sx in 0..sw {
                let dx = x0 + sx;
                if dx < self.clip.x || dx >= self.clip.right() {
                    continue;
                }
                let p = src[srow + sx as usize];
                let sa = (p >> 24) & 0xFF;
                if sa == 0 {
                    continue;
                }
                // Un-premultiply to pass through standard blend_pixel_unchecked
                let eff_a = (sa * op + 127) / 255;
                if eff_a == 0 {
                    continue;
                }
                let sb = (((p & 0xFF) * 255) / sa).min(255);
                let sg = ((((p >> 8) & 0xFF) * 255) / sa).min(255);
                let sr = ((((p >> 16) & 0xFF) * 255) / sa).min(255);
                self.blend_pixel_unchecked(drow + dx as usize, sr, sg, sb, eff_a);
            }
        }
    }

    #[inline(always)]
    fn blend_pixel_unchecked(&mut self, idx: usize, sr: u32, sg: u32, sb: u32, sa: u32) {
        if sa == 0 {
            return;
        }
        let dst = unsafe { *self.bits.add(idx) };
        if self.premultiplied {
            // Porter-Duff SrcOver in premultiplied BGRA
            let db = dst & 0xFF;
            let dg = (dst >> 8) & 0xFF;
            let dr = (dst >> 16) & 0xFF;
            let da = (dst >> 24) & 0xFF;

            let p_sr = (sr * sa + 127) / 255;
            let p_sg = (sg * sa + 127) / 255;
            let p_sb = (sb * sa + 127) / 255;

            let inv_a = 255 - sa;
            let out_r = (p_sr + (dr * inv_a + 127) / 255).min(255);
            let out_g = (p_sg + (dg * inv_a + 127) / 255).min(255);
            let out_b = (p_sb + (db * inv_a + 127) / 255).min(255);
            let out_a = (sa + (da * inv_a + 127) / 255).min(255);

            unsafe {
                *self.bits.add(idx) = out_b | (out_g << 8) | (out_r << 16) | (out_a << 24);
            }
        } else if sa >= 255 {
            unsafe {
                *self.bits.add(idx) = sb | (sg << 8) | (sr << 16) | (0xFFu32 << 24);
            }
        } else {
            let db = dst & 0xFF;
            let dg = (dst >> 8) & 0xFF;
            let dr = (dst >> 16) & 0xFF;
            let inv = 255 - sa;
            let out_r = (sr * sa + dr * inv + 127) / 255;
            let out_g = (sg * sa + dg * inv + 127) / 255;
            let out_b = (sb * sa + db * inv + 127) / 255;
            unsafe {
                *self.bits.add(idx) = out_b | (out_g << 8) | (out_r << 16) | (0xFFu32 << 24);
            }
        }
    }

    #[inline(always)]
    fn blend_at(&mut self, x: i32, y: i32, c: Color, cov: f32) {
        if x < self.clip.x || x >= self.clip.right() || y < self.clip.y || y >= self.clip.bottom()
        {
            return;
        }
        let a = ((c.a as f32) * cov.clamp(0.0, 1.0) + 0.5) as u32;
        if a == 0 {
            return;
        }
        let idx = (y as usize) * (self.width as usize) + (x as usize);
        self.blend_pixel_unchecked(idx, c.r as u32, c.g as u32, c.b as u32, a);
    }

    pub fn fill_rect(&mut self, r: Rect, c: Color) {
        let cr = r.intersect(self.clip);
        if cr.w <= 0 || cr.h <= 0 || c.a == 0 {
            return;
        }
        let w = self.width as usize;
        for y in cr.y..cr.bottom() {
            let row = (y as usize) * w;
            for x in cr.x..cr.right() {
                self.blend_pixel_unchecked(
                    row + x as usize,
                    c.r as u32,
                    c.g as u32,
                    c.b as u32,
                    c.a as u32,
                );
            }
        }
    }

    /// Anti-aliased rounded rectangle fill + optional 1px crisp border (fast-path interior fill)
    pub fn fill_rounded_rect(&mut self, r: Rect, radius: f32, fill: Color, border: Option<Color>) {
        if r.w <= 0 || r.h <= 0 {
            return;
        }
        let cr = Rect::new(r.x - 1, r.y - 1, r.w + 2, r.h + 2).intersect(self.clip);
        if cr.w <= 0 || cr.h <= 0 {
            return;
        }
        let hw = r.w as f32 * 0.5;
        let hh = r.h as f32 * 0.5;
        let cx = r.x as f32 + hw;
        let cy = r.y as f32 + hh;
        let rad = radius.min(hw).min(hh).max(0.0);
        let bx = hw - rad;
        let by = hh - rad;
        let w = self.width as usize;

        // Fast-path interior bounds (away from rounded corners & 2px border band)
        let pad = (rad.ceil() as i32).max(2) + 1;
        let inner_x0 = (r.x + pad).max(cr.x);
        let inner_x1 = (r.right() - pad).min(cr.right());
        let inner_y0 = (r.y + 2).max(cr.y);
        let inner_y1 = (r.bottom() - 2).min(cr.bottom());
        let fast_opaque = !self.premultiplied && fill.a == 255;
        let opaque_px = fill.bgra_opaque();

        for y in cr.y..cr.bottom() {
            let dy = ((y as f32 + 0.5) - cy).abs() - by;
            let row = (y as usize) * w;
            let in_flat_y = y >= inner_y0 && y < inner_y1 && dy < -2.0;

            if in_flat_y && inner_x0 < inner_x1 {
                // Left edge strip (rounded/border)
                for x in cr.x..inner_x0 {
                    let dx = ((x as f32 + 0.5) - cx).abs() - bx;
                    self.shade_rounded_px(row + x as usize, sd_box_corner(dx, dy, rad), fill, border);
                }
                // Flat interior span — ZERO sqrt / ZERO float math!
                if fast_opaque {
                    let slice = unsafe {
                        std::slice::from_raw_parts_mut(
                            self.bits.add(row + inner_x0 as usize),
                            (inner_x1 - inner_x0) as usize,
                        )
                    };
                    slice.fill(opaque_px);
                } else if fill.a > 0 {
                    for x in inner_x0..inner_x1 {
                        self.blend_pixel_unchecked(
                            row + x as usize,
                            fill.r as u32,
                            fill.g as u32,
                            fill.b as u32,
                            fill.a as u32,
                        );
                    }
                }
                // Right edge strip
                for x in inner_x1..cr.right() {
                    let dx = ((x as f32 + 0.5) - cx).abs() - bx;
                    self.shade_rounded_px(row + x as usize, sd_box_corner(dx, dy, rad), fill, border);
                }
            } else {
                for x in cr.x..cr.right() {
                    let dx = ((x as f32 + 0.5) - cx).abs() - bx;
                    self.shade_rounded_px(row + x as usize, sd_box_corner(dx, dy, rad), fill, border);
                }
            }
        }
    }

    #[inline(always)]
    fn shade_rounded_px(&mut self, idx: usize, dist: f32, fill: Color, border: Option<Color>) {
        if fill.a > 0 && dist < 0.5 {
            let cov = (0.5 - dist).clamp(0.0, 1.0);
            let a = ((fill.a as f32) * cov + 0.5) as u32;
            if a > 0 {
                self.blend_pixel_unchecked(idx, fill.r as u32, fill.g as u32, fill.b as u32, a);
            }
        }
        if let Some(bc) = border {
            if bc.a > 0 && dist > -1.5 && dist < 0.5 {
                let cov = (0.5 - (dist + 0.5).abs()).clamp(0.0, 1.0);
                let a = ((bc.a as f32) * cov + 0.5) as u32;
                if a > 0 {
                    self.blend_pixel_unchecked(idx, bc.r as u32, bc.g as u32, bc.b as u32, a);
                }
            }
        }
    }

    /// Rounded rectangle with vertical linear gradient fill + optional border
    pub fn fill_rounded_rect_vgrad(
        &mut self,
        r: Rect,
        radius: f32,
        top: Color,
        bottom: Color,
        border: Option<Color>,
    ) {
        if r.w <= 0 || r.h <= 0 {
            return;
        }
        let cr = Rect::new(r.x - 1, r.y - 1, r.w + 2, r.h + 2).intersect(self.clip);
        if cr.w <= 0 || cr.h <= 0 {
            return;
        }
        let hw = r.w as f32 * 0.5;
        let hh = r.h as f32 * 0.5;
        let cx = r.x as f32 + hw;
        let cy = r.y as f32 + hh;
        let rad = radius.min(hw).min(hh).max(0.0);
        let bx = hw - rad;
        let by = hh - rad;
        let inv_h = 1.0 / (r.h.max(1) as f32);
        let w = self.width as usize;

        for y in cr.y..cr.bottom() {
            let t = ((y - r.y) as f32 * inv_h).clamp(0.0, 1.0);
            let fc = top.lerp(bottom, t);
            let dy = ((y as f32 + 0.5) - cy).abs() - by;
            let row = (y as usize) * w;
            for x in cr.x..cr.right() {
                let dx = ((x as f32 + 0.5) - cx).abs() - bx;
                let dist = sd_box_corner(dx, dy, rad);
                if fc.a > 0 && dist < 0.5 {
                    let cov = (0.5 - dist).clamp(0.0, 1.0);
                    let a = ((fc.a as f32) * cov + 0.5) as u32;
                    if a > 0 {
                        self.blend_pixel_unchecked(
                            row + x as usize,
                            fc.r as u32,
                            fc.g as u32,
                            fc.b as u32,
                            a,
                        );
                    }
                }
                if let Some(bc) = border {
                    if bc.a > 0 && dist > -1.5 && dist < 0.5 {
                        let cov = (0.5 - (dist + 0.5).abs()).clamp(0.0, 1.0);
                        let a = ((bc.a as f32) * cov + 0.5) as u32;
                        if a > 0 {
                            self.blend_pixel_unchecked(
                                row + x as usize,
                                bc.r as u32,
                                bc.g as u32,
                                bc.b as u32,
                                a,
                            );
                        }
                    }
                }
            }
        }
    }

    /// Soft radial glow clipped inside a rounded rectangle (Hero card violet glow)
    pub fn fill_radial_glow_in_rounded(
        &mut self,
        r: Rect,
        radius: f32,
        gx: f32,
        gy: f32,
        glow_r: f32,
        color: Color,
    ) {
        if r.w <= 0 || r.h <= 0 || glow_r <= 1.0 || color.a == 0 {
            return;
        }
        let cr = r.intersect(self.clip);
        let hw = r.w as f32 * 0.5;
        let hh = r.h as f32 * 0.5;
        let cx = r.x as f32 + hw;
        let cy = r.y as f32 + hh;
        let rad = radius.min(hw).min(hh).max(0.0);
        let bx = hw - rad;
        let by = hh - rad;
        let inv_gr = 1.0 / glow_r;
        let w = self.width as usize;

        for y in cr.y..cr.bottom() {
            let py = y as f32 + 0.5;
            let dgy = py - gy;
            if dgy.abs() >= glow_r {
                continue;
            }
            let dy = (py - cy).abs() - by;
            let row = (y as usize) * w;
            for x in cr.x..cr.right() {
                let px = x as f32 + 0.5;
                let dgx = px - gx;
                if dgx.abs() >= glow_r {
                    continue;
                }
                let gd = (dgx * dgx + dgy * dgy).sqrt() * inv_gr;
                if gd >= 1.0 {
                    continue;
                }
                let dx = (px - cx).abs() - bx;
                let box_d = sd_box_corner(dx, dy, rad);
                if box_d >= 0.5 {
                    continue;
                }
                let box_cov = (0.5 - box_d).clamp(0.0, 1.0);
                let falloff = (1.0 - gd) * (1.0 - gd);
                let a = ((color.a as f32) * falloff * box_cov + 0.5) as u32;
                if a > 0 {
                    self.blend_pixel_unchecked(
                        row + x as usize,
                        color.r as u32,
                        color.g as u32,
                        color.b as u32,
                        a,
                    );
                }
            }
        }
    }

    pub fn fill_circle(&mut self, cx: f32, cy: f32, radius: f32, c: Color) {
        if radius <= 0.0 || c.a == 0 {
            return;
        }
        let x0 = ((cx - radius - 1.5).floor() as i32).max(self.clip.x);
        let y0 = ((cy - radius - 1.5).floor() as i32).max(self.clip.y);
        let x1 = ((cx + radius + 1.5).ceil() as i32).min(self.clip.right());
        let y1 = ((cy + radius + 1.5).ceil() as i32).min(self.clip.bottom());
        let w = self.width as usize;

        for y in y0..y1 {
            let dy = (y as f32 + 0.5) - cy;
            let row = (y as usize) * w;
            for x in x0..x1 {
                let dx = (x as f32 + 0.5) - cx;
                let dist = (dx * dx + dy * dy).sqrt() - radius;
                if dist < 0.5 {
                    let cov = (0.5 - dist).clamp(0.0, 1.0);
                    let a = ((c.a as f32) * cov + 0.5) as u32;
                    if a > 0 {
                        self.blend_pixel_unchecked(
                            row + x as usize,
                            c.r as u32,
                            c.g as u32,
                            c.b as u32,
                            a,
                        );
                    }
                }
            }
        }
    }

    pub fn stroke_circle(&mut self, cx: f32, cy: f32, radius: f32, width: f32, c: Color) {
        if radius <= 0.0 || c.a == 0 {
            return;
        }
        let half = width * 0.5;
        let bound = radius + half + 1.5;
        let x0 = ((cx - bound).floor() as i32).max(self.clip.x);
        let y0 = ((cy - bound).floor() as i32).max(self.clip.y);
        let x1 = ((cx + bound).ceil() as i32).min(self.clip.right());
        let y1 = ((cy + bound).ceil() as i32).min(self.clip.bottom());
        let w = self.width as usize;

        for y in y0..y1 {
            let dy = (y as f32 + 0.5) - cy;
            let row = (y as usize) * w;
            for x in x0..x1 {
                let dx = (x as f32 + 0.5) - cx;
                let dist = ((dx * dx + dy * dy).sqrt() - radius).abs() - half;
                if dist < 0.5 {
                    let cov = (0.5 - dist).clamp(0.0, 1.0);
                    let a = ((c.a as f32) * cov + 0.5) as u32;
                    if a > 0 {
                        self.blend_pixel_unchecked(
                            row + x as usize,
                            c.r as u32,
                            c.g as u32,
                            c.b as u32,
                            a,
                        );
                    }
                }
            }
        }
    }

    /// 270-degree Neo's Noir Circular Arc Gauge with smooth anti-aliased rounded endcaps.
    /// `start_deg = 135.0`, `sweep_deg = 270.0` (standard Neo's Noir orientation: gap at bottom).
    pub fn draw_arc_gauge(
        &mut self,
        cx: f32,
        cy: f32,
        radius: f32,
        thickness: f32,
        frac: f32,
        track_col: Color,
        fill_col: Color,
    ) {
        const START_DEG: f32 = 135.0;
        const SWEEP_DEG: f32 = 270.0;
        let frac = frac.clamp(0.0, 1.0);

        self.draw_arc_segment(cx, cy, radius, thickness, START_DEG, SWEEP_DEG, track_col);
        if frac > 0.005 {
            self.draw_arc_segment(
                cx,
                cy,
                radius,
                thickness,
                START_DEG,
                SWEEP_DEG * frac,
                fill_col,
            );
        }
    }

    fn draw_arc_segment(
        &mut self,
        cx: f32,
        cy: f32,
        radius: f32,
        thickness: f32,
        start_deg: f32,
        sweep_deg: f32,
        col: Color,
    ) {
        if sweep_deg <= 0.1 || col.a == 0 {
            return;
        }
        let half_t = thickness * 0.5;
        let bound = radius + half_t + 1.5;
        let x0 = ((cx - bound).floor() as i32).max(self.clip.x);
        let y0 = ((cy - bound).floor() as i32).max(self.clip.y);
        let x1 = ((cx + bound).ceil() as i32).min(self.clip.right());
        let y1 = ((cy + bound).ceil() as i32).min(self.clip.bottom());

        let start_rad = start_deg.to_radians();
        let end_rad = (start_deg + sweep_deg).to_radians();
        let cap0_x = cx + radius * start_rad.cos();
        let cap0_y = cy + radius * start_rad.sin();
        let cap1_x = cx + radius * end_rad.cos();
        let cap1_y = cy + radius * end_rad.sin();
        let w = self.width as usize;

        let r_min_sq = (radius - half_t - 1.5).max(0.0).powi(2);
        let r_max_sq = (radius + half_t + 1.5).powi(2);

        for y in y0..y1 {
            let py = y as f32 + 0.5;
            let dy = py - cy;
            let dy_sq = dy * dy;
            let row = (y as usize) * w;
            for x in x0..x1 {
                let px = x as f32 + 0.5;
                let dx = px - cx;
                let r_sq = dx * dx + dy_sq;
                if r_sq < r_min_sq || r_sq > r_max_sq {
                    continue;
                }
                let r = r_sq.sqrt();
                let mut ang = dy.atan2(dx).to_degrees();
                if ang < 0.0 {
                    ang += 360.0;
                }
                let mut rel = ang - start_deg;
                if rel < 0.0 {
                    rel += 360.0;
                }

                let dist = if rel <= sweep_deg {
                    (r - radius).abs() - half_t
                } else {
                    // Rounded endcap SDF
                    let d0 = ((px - cap0_x).powi(2) + (py - cap0_y).powi(2)).sqrt();
                    let d1 = ((px - cap1_x).powi(2) + (py - cap1_y).powi(2)).sqrt();
                    d0.min(d1) - half_t
                };

                if dist < 0.5 {
                    let cov = (0.5 - dist).clamp(0.0, 1.0);
                    let a = ((col.a as f32) * cov + 0.5) as u32;
                    if a > 0 {
                        self.blend_pixel_unchecked(
                            row + x as usize,
                            col.r as u32,
                            col.g as u32,
                            col.b as u32,
                            a,
                        );
                    }
                }
            }
        }
    }

    /// Anti-aliased line segment using exact capsule SDF
    pub fn draw_line_aa(&mut self, x0: f32, y0: f32, x1: f32, y1: f32, width: f32, col: Color) {
        if col.a == 0 {
            return;
        }
        let half = width * 0.5;
        let pad = half + 1.5;
        let min_x = (x0.min(x1) - pad).floor() as i32;
        let max_x = (x0.max(x1) + pad).ceil() as i32;
        let min_y = (y0.min(y1) - pad).floor() as i32;
        let max_y = (y0.max(y1) + pad).ceil() as i32;

        let bx0 = min_x.max(self.clip.x);
        let by0 = min_y.max(self.clip.y);
        let bx1 = max_x.min(self.clip.right());
        let by1 = max_y.min(self.clip.bottom());
        if bx0 >= bx1 || by0 >= by1 {
            return;
        }

        let vx = x1 - x0;
        let vy = y1 - y0;
        let len_sq = vx * vx + vy * vy;
        let w = self.width as usize;

        for y in by0..by1 {
            let py = y as f32 + 0.5;
            let row = (y as usize) * w;
            for x in bx0..bx1 {
                let px = x as f32 + 0.5;
                let t = if len_sq > 1e-6 {
                    (((px - x0) * vx + (py - y0) * vy) / len_sq).clamp(0.0, 1.0)
                } else {
                    0.0
                };
                let cx = x0 + t * vx;
                let cy = y0 + t * vy;
                let dist = ((px - cx).powi(2) + (py - cy).powi(2)).sqrt() - half;
                if dist < 0.5 {
                    let cov = (0.5 - dist).clamp(0.0, 1.0);
                    let a = ((col.a as f32) * cov + 0.5) as u32;
                    if a > 0 {
                        self.blend_pixel_unchecked(
                            row + x as usize,
                            col.r as u32,
                            col.g as u32,
                            col.b as u32,
                            a,
                        );
                    }
                }
            }
        }
    }

    /// Neo's Noir dotted/dashed cubic Bezier wave motif (Hero card & Hogs summary)
    pub fn draw_dashed_wave(
        &mut self,
        p0: (f32, f32),
        p1: (f32, f32),
        p2: (f32, f32),
        p3: (f32, f32),
        col_a: Color,
        col_b: Color,
        col_c: Color,
        steps: usize,
    ) {
        for i in 0..steps {
            let t = i as f32 / (steps.max(1) as f32);
            let inv = 1.0 - t;
            let x = inv * inv * inv * p0.0
                + 3.0 * inv * inv * t * p1.0
                + 3.0 * inv * t * t * p2.0
                + t * t * t * p3.0;
            let y = inv * inv * inv * p0.1
                + 3.0 * inv * inv * t * p1.1
                + 3.0 * inv * t * t * p2.1
                + t * t * t * p3.1;
            let c = if t < 0.5 {
                col_a.lerp(col_b, t * 2.0)
            } else {
                col_b.lerp(col_c, (t - 0.5) * 2.0)
            };
            self.blend_at(x.round() as i32, y.round() as i32, c, 0.9);
            self.blend_at(x.round() as i32 + 1, y.round() as i32, c, 0.4);
        }
    }

    /// Dual-series telemetry sparkline with smooth area gradient + anti-aliased stroke
    pub fn draw_chart_series(
        &mut self,
        area: Rect,
        values: &[f32],
        min_v: f32,
        max_v: f32,
        line_col: Color,
        fill_top_alpha: u8,
    ) {
        if values.len() < 2 || area.w <= 4 || area.h <= 4 {
            return;
        }
        let span = (max_v - min_v).max(1.0);
        let n = values.len();
        let step_x = area.w as f32 / (n - 1) as f32;

        // Compute screen points
        let mut pts: Vec<(f32, f32)> = Vec::with_capacity(n);
        for (i, &v) in values.iter().enumerate() {
            let x = area.x as f32 + i as f32 * step_x;
            let norm = ((v - min_v) / span).clamp(0.0, 1.0);
            let y = area.bottom() as f32 - 3.0 - norm * (area.h as f32 - 6.0);
            pts.push((x, y));
        }

        // Translucent vertical gradient fill under polyline
        if fill_top_alpha > 0 {
            let bottom = area.bottom();
            let w = self.width as usize;
            let clip_x0 = area.x.max(self.clip.x);
            let clip_x1 = area.right().min(self.clip.right());
            let clip_y0 = area.y.max(self.clip.y);
            let clip_y1 = bottom.min(self.clip.bottom());

            for x in clip_x0..clip_x1 {
                let fx = (x - area.x) as f32 / step_x;
                let idx = (fx.floor() as usize).min(n - 2);
                let frac = (fx - idx as f32).clamp(0.0, 1.0);
                let top_y = pts[idx].1 * (1.0 - frac) + pts[idx + 1].1 * frac;
                let start_y = (top_y.ceil() as i32).max(clip_y0);
                let denom = (bottom as f32 - top_y).max(1.0);
                for y in start_y..clip_y1 {
                    let t = ((y as f32 - top_y) / denom).clamp(0.0, 1.0);
                    let a = ((fill_top_alpha as f32) * (1.0 - t) * (1.0 - t) + 0.5) as u32;
                    if a > 0 {
                        self.blend_pixel_unchecked(
                            (y as usize) * w + x as usize,
                            line_col.r as u32,
                            line_col.g as u32,
                            line_col.b as u32,
                            a,
                        );
                    }
                }
            }
        }

        // Anti-aliased stroke
        for seg in pts.windows(2) {
            self.draw_line_aa(seg[0].0, seg[0].1, seg[1].0, seg[1].1, 1.75, line_col);
        }
    }

    /// Fast one-shot darkened backdrop for modal overlay (simulates Neo's Noir backdrop blur)
    pub fn dim_and_soften(&mut self, alpha: u8) {
        let w = self.width as usize;
        let h = self.height as usize;
        if w < 4 || h < 4 {
            return;
        }
        // Lightweight 3-tap horizontal + vertical soften + darken
        let inv_a = 255u32 - alpha as u32;
        let pixels = self.pixels_mut();
        for y in 1..h - 1 {
            let row = y * w;
            for x in 1..w - 1 {
                let c0 = pixels[row + x - 1];
                let c1 = pixels[row + x];
                let c2 = pixels[row + x + 1];
                let b = (((c0 & 0xFF) + ((c1 & 0xFF) * 2) + (c2 & 0xFF)) >> 2) * inv_a / 255;
                let g = ((((c0 >> 8) & 0xFF) + (((c1 >> 8) & 0xFF) * 2) + ((c2 >> 8) & 0xFF))
                    >> 2)
                    * inv_a
                    / 255;
                let r = ((((c0 >> 16) & 0xFF) + (((c1 >> 16) & 0xFF) * 2) + ((c2 >> 16) & 0xFF))
                    >> 2)
                    * inv_a
                    / 255;
                pixels[row + x] = b | (g << 8) | (r << 16) | (0xFFu32 << 24);
            }
        }
    }

    /// Draw crisp ClearType text on an opaque main-window surface.
    pub fn draw_text(&mut self, text: &str, r: Rect, font: HFONT, col: Color, align: Align) {
        if text.is_empty() || r.w <= 0 || r.h <= 0 {
            return;
        }
        let cr = r.intersect(self.clip);
        if cr.w <= 0 || cr.h <= 0 {
            return;
        }
        let wide: Vec<u16> = text.encode_utf16().collect();
        let mut rc = RECT {
            left: r.x,
            top: r.y,
            right: r.right(),
            bottom: r.bottom(),
        };
        let mut flags = DT_SINGLELINE | DT_VCENTER | DT_END_ELLIPSIS | DT_NOPREFIX;
        flags |= match align {
            Align::Left => DT_LEFT,
            Align::Center => DT_CENTER,
            Align::Right => DT_RIGHT,
        };
        unsafe {
            let old = SelectObject(self.hdc, font as HGDIOBJ);
            SetTextColor(self.hdc, col.colorref());
            DrawTextW(self.hdc, wide.as_ptr(), wide.len() as i32, &mut rc, flags);
            SelectObject(self.hdc, old);
        }
    }

    /// Draw smooth anti-aliased text onto a premultiplied-alpha layered surface (Toast / Overlay).
    /// Uses a caller-provided or tiny transient scratch DIB so UpdateLayeredWindow preserves 100% alpha.
    pub fn draw_text_layered(
        &mut self,
        text: &str,
        r: Rect,
        font: HFONT,
        col: Color,
        align: Align,
        drop_shadow: bool,
    ) {
        let sw = r.w.min(self.width);
        let sh = r.h.min(self.height);
        let Some(mut scratch) = Surface::new_opaque(sw, sh, Color::rgb(0, 0, 0)) else {
            return;
        };
        self.draw_text_layered_with_scratch(&mut scratch, text, r, font, col, align, drop_shadow);
    }

    pub fn draw_text_layered_with_scratch(
        &mut self,
        scratch: &mut Surface,
        text: &str,
        r: Rect,
        font: HFONT,
        col: Color,
        align: Align,
        drop_shadow: bool,
    ) {
        if text.is_empty() || r.w <= 0 || r.h <= 0 {
            return;
        }
        let sw = r.w.min(scratch.width).min(self.width);
        let sh = r.h.min(scratch.height).min(self.height);
        if sw <= 0 || sh <= 0 {
            return;
        }
        // Zero only the sub-region we'll render into
        let sc_w = scratch.width as usize;
        let px_mut = scratch.pixels_mut();
        for y in 0..sh as usize {
            let row = y * sc_w;
            px_mut[row..row + sw as usize].fill(0xFF00_0000);
        }

        let wide: Vec<u16> = text.encode_utf16().collect();
        let mut rc = RECT {
            left: 0,
            top: 0,
            right: sw,
            bottom: sh,
        };
        let mut flags = DT_SINGLELINE | DT_VCENTER | DT_END_ELLIPSIS | DT_NOPREFIX;
        flags |= match align {
            Align::Left => DT_LEFT,
            Align::Center => DT_CENTER,
            Align::Right => DT_RIGHT,
        };
        unsafe {
            let old = SelectObject(scratch.hdc, font as HGDIOBJ);
            SetTextColor(scratch.hdc, Color::rgb(255, 255, 255).colorref());
            DrawTextW(scratch.hdc, wide.as_ptr(), wide.len() as i32, &mut rc, flags);
            SelectObject(scratch.hdc, old);
        }

        let spx = scratch.pixels();
        if drop_shadow {
            let shadow = Color::rgba(0, 0, 0, 190);
            for y in 0..sh {
                let srow = (y as usize) * sc_w;
                for x in 0..sw {
                    let p = spx[srow + x as usize];
                    let cov = ((p & 0xFF).max((p >> 8) & 0xFF).max((p >> 16) & 0xFF)) as f32 / 255.0;
                    if cov > 0.02 {
                        self.blend_at(r.x + x + 1, r.y + y + 1, shadow, cov);
                    }
                }
            }
        }
        for y in 0..sh {
            let srow = (y as usize) * sc_w;
            for x in 0..sw {
                let p = spx[srow + x as usize];
                let cov = ((p & 0xFF).max((p >> 8) & 0xFF).max((p >> 16) & 0xFF)) as f32 / 255.0;
                if cov > 0.02 {
                    self.blend_at(r.x + x, r.y + y, col, cov);
                }
            }
        }
    }

    pub fn draw_brand_logo(&mut self, r: Rect, accent: Color, with_tile: bool) {
        let size = r.w.min(r.h);
        if size <= 0 {
            return;
        }
        let ox = r.x + (r.w - size) / 2;
        let oy = r.y + (r.h - size) / 2;
        let small_opt = size <= 26;
        let pixels = render_brand_logo_bgra(size, accent, with_tile, small_opt);
        for py in 0..size {
            let dy = oy + py;
            if dy < self.clip.y || dy >= self.clip.bottom() {
                continue;
            }
            let row = (py * size) as usize;
            let drow = (dy * self.width) as usize;
            for px in 0..size {
                let dx = ox + px;
                if dx < self.clip.x || dx >= self.clip.right() {
                    continue;
                }
                let p = pixels[row + px as usize];
                let sa = (p >> 24) & 0xFF;
                if sa == 0 {
                    continue;
                }
                let sb = p & 0xFF;
                let sg = (p >> 8) & 0xFF;
                let sr = (p >> 16) & 0xFF;
                self.blend_pixel_unchecked(drow + dx as usize, sr, sg, sb, sa);
            }
        }
    }

    pub fn measure_text(&self, text: &str, font: HFONT) -> (i32, i32) {
        if text.is_empty() {
            return (0, 0);
        }
        let wide: Vec<u16> = text.encode_utf16().collect();
        let mut rc = RECT {
            left: 0,
            top: 0,
            right: 2000,
            bottom: 200,
        };
        unsafe {
            let old = SelectObject(self.hdc, font as HGDIOBJ);
            DrawTextW(
                self.hdc,
                wide.as_ptr(),
                wide.len() as i32,
                &mut rc,
                DT_SINGLELINE | DT_CALCRECT | DT_NOPREFIX,
            );
            SelectObject(self.hdc, old);
        }
        (rc.right - rc.left, rc.bottom - rc.top)
    }
}

impl Drop for Surface {
    fn drop(&mut self) {
        unsafe {
            if !self.hdc.is_null() {
                SelectObject(self.hdc, self.old_bmp);
                DeleteObject(self.hbmp as HGDIOBJ);
                DeleteDC(self.hdc);
            }
        }
    }
}

#[inline(always)]
fn sd_box_corner(dx: f32, dy: f32, rad: f32) -> f32 {
    let qx = dx.max(0.0);
    let qy = dy.max(0.0);
    (qx * qx + qy * qy).sqrt() + dx.max(dy).min(0.0) - rad
}

/// Renders the FrameGuard Concept 2 "Silicon Frame-Lock Monogram" into a `size x size`
/// non-premultiplied BGRA pixel buffer with 4x4 supersampling.
pub fn render_brand_logo_bgra(
    size: i32,
    accent: Color,
    with_tile: bool,
    small_opt: bool,
) -> Vec<u32> {
    const POLY_F: &[(f32, f32)] = &[
        (34.0, 27.0),
        (68.5, 27.0),
        (59.0, 36.5),
        (37.0, 36.5),
        (37.0, 43.0),
        (52.5, 43.0),
        (43.0, 52.5),
        (37.0, 52.5),
        (37.0, 72.5),
        (27.0, 62.5),
        (27.0, 34.0),
    ];
    const POLY_G: &[(f32, f32)] = &[
        (59.5, 43.0),
        (73.0, 43.0),
        (73.0, 65.5),
        (66.0, 72.5),
        (42.5, 72.5),
        (42.5, 63.0),
        (63.0, 63.0),
        (63.0, 52.5),
        (50.0, 52.5),
    ];

    let n = size.max(1);
    let mut out = vec![0u32; (n * n) as usize];
    let inv = 100.0 / n as f32;

    // Octagon SDF parameters in 0..100 coordinates centered at (50, 50)
    let (oct_r, oct_d, in_r, in_d) = if small_opt {
        (40.0f32, 62.5f32, 31.0f32, 49.8f32)
    } else {
        (36.5f32, 57.5f32, 29.5f32, 47.6f32)
    };

    let silver_top = Color::rgb(250, 251, 253);
    let silver_bot = Color::rgb(206, 212, 222);
    let accent_top = accent.lerp(Color::rgb(255, 255, 255), 0.14);
    let accent_bot = accent.lerp(Color::rgb(0, 0, 0), 0.10);

    const SUB: [f32; 4] = [0.125, 0.375, 0.625, 0.875];

    for py in 0..n {
        let row = (py * n) as usize;
        for px in 0..n {
            let mut acc_r = 0.0f32;
            let mut acc_g = 0.0f32;
            let mut acc_b = 0.0f32;
            let mut acc_a = 0.0f32;

            for &sy in &SUB {
                let ny = (py as f32 + sy) * inv;
                let dy = (ny - 50.0).abs();
                let grad_t = (ny / 100.0).clamp(0.0, 1.0);

                for &sx in &SUB {
                    let nx = (px as f32 + sx) * inv;
                    let dx = (nx - 50.0).abs();

                    // 1. Background (rounded obsidian tile OR solid octagonal backing)
                    let bg_col = if with_tile {
                        let d_tile = sd_box_corner(dx - 25.0, dy - 25.0, 22.0);
                        if d_tile > 0.0 {
                            None
                        } else if d_tile > -1.8 {
                            Some(Color::rgb(54, 60, 72))
                        } else {
                            let base = Color::rgb(26, 28, 34).lerp(Color::rgb(11, 12, 15), grad_t);
                            // Subtle emerald ambient reflection near lower-right G
                            let gx = nx - 60.0;
                            let gy = ny - 60.0;
                            let gd = (gx * gx + gy * gy).sqrt();
                            let glow = ((30.0 - gd) / 30.0).clamp(0.0, 1.0);
                            Some(base.lerp(accent, glow * glow * 0.12))
                        }
                    } else {
                        let in_oct = dx <= oct_r && dy <= oct_r && (dx + dy) <= oct_d;
                        if in_oct {
                            Some(Color::rgb(13, 14, 18))
                        } else {
                            None
                        }
                    };

                    let Some(mut col) = bg_col else {
                        continue;
                    };

                    // 2. Octagonal Chamfered Frame
                    let in_outer_oct = dx <= oct_r && dy <= oct_r && (dx + dy) <= oct_d;
                    let in_inner_oct = dx <= in_r && dy <= in_r && (dx + dy) <= in_d;

                    if in_outer_oct && !in_inner_oct {
                        col = silver_top.lerp(silver_bot, grad_t);
                    } else if in_inner_oct {
                        if point_in_poly(nx, ny, POLY_F) {
                            col = silver_top.lerp(silver_bot, grad_t);
                        } else if point_in_poly(nx, ny, POLY_G) {
                            col = accent_top.lerp(accent_bot, grad_t);
                        }
                    }

                    acc_r += col.r as f32;
                    acc_g += col.g as f32;
                    acc_b += col.b as f32;
                    acc_a += 1.0;
                }
            }

            if acc_a > 0.0 {
                let r = (acc_r / acc_a).round().clamp(0.0, 255.0) as u32;
                let g = (acc_g / acc_a).round().clamp(0.0, 255.0) as u32;
                let b = (acc_b / acc_a).round().clamp(0.0, 255.0) as u32;
                let a = ((acc_a / 16.0) * 255.0).round().clamp(0.0, 255.0) as u32;
                out[row + px as usize] = b | (g << 8) | (r << 16) | (a << 24);
            }
        }
    }

    out
}

#[inline(always)]
fn point_in_poly(px: f32, py: f32, poly: &[(f32, f32)]) -> bool {
    let mut inside = false;
    let mut j = poly.len() - 1;
    for i in 0..poly.len() {
        let (xi, yi) = poly[i];
        let (xj, yj) = poly[j];
        let intersect =
            ((yi > py) != (yj > py)) && (px < (xj - xi) * (py - yi) / (yj - yi) + xi);
        if intersect {
            inside = !inside;
        }
        j = i;
    }
    inside
}
