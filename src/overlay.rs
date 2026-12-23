//! Anti-cheat-safe external native Win32 Performance Overlay.
//! Uses a click-through topmost layered window (zero DLL injection, zero DirectX/Vulkan hooks).
//! Fully customisable layout, position, drag-to-place, metrics, colors, opacity, and typography.

use crate::canvas::{make_font, Align, Rect, Surface};
use crate::config::{parse_hex_rgb, OverlayAnchor, OverlayConfig, OverlayLayout};
use crate::engine::{format_mhz, local_hm};
use crate::fps::PresentMode;
use crate::telemetry::{BottleneckState, TelemetrySnapshot};
use crate::theme::{self, Color};
use std::sync::atomic::{AtomicBool, AtomicI32, Ordering};
use std::sync::Once;
use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, SIZE, WPARAM};
use windows_sys::Win32::Graphics::Gdi::{
    DeleteObject, AC_SRC_ALPHA, AC_SRC_OVER, BLENDFUNCTION, HGDIOBJ,
};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, GetSystemMetrics, GetWindowLongW,
    GetWindowRect, RegisterClassW, SetWindowLongW, SetWindowPos, ShowWindow, UpdateLayeredWindow,
    GWL_EXSTYLE, HTCAPTION, HTCLIENT, HWND_TOPMOST, SM_CXSCREEN, SM_CYSCREEN, SWP_NOACTIVATE,
    SWP_NOMOVE, SWP_NOSIZE, SW_SHOWNOACTIVATE, ULW_ALPHA, WM_EXITSIZEMOVE, WM_NCHITTEST,
    WNDCLASSW, WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST,
    WS_EX_TRANSPARENT, WS_POPUP,
};

const OVERLAY_CLASS: &str = "FrameGuardia_Overlay_v1";
static REGISTER_ONCE: Once = Once::new();
static DRAG_UNLOCKED: AtomicBool = AtomicBool::new(false);
static DRAG_MOVED: AtomicBool = AtomicBool::new(false);
static DRAG_NEW_X: AtomicI32 = AtomicI32::new(24);
static DRAG_NEW_Y: AtomicI32 = AtomicI32::new(24);

struct MetricItem {
    label: &'static str,
    value: String,
    accent: Color,
}

pub struct PerformanceOverlay {
    hwnd: HWND,
    drag_unlocked: bool,
    last_w: i32,
    last_h: i32,
    last_render_key: String,
}

impl PerformanceOverlay {
    pub fn new() -> Self {
        Self {
            hwnd: std::ptr::null_mut(),
            drag_unlocked: false,
            last_w: 0,
            last_h: 0,
            last_render_key: String::new(),
        }
    }

    pub fn is_visible(&self) -> bool {
        !self.hwnd.is_null()
    }

    pub fn is_drag_unlocked(&self) -> bool {
        self.drag_unlocked
    }

    pub fn set_drag_unlocked(&mut self, unlocked: bool) {
        self.drag_unlocked = unlocked;
        DRAG_UNLOCKED.store(unlocked, Ordering::SeqCst);
        if !self.hwnd.is_null() {
            unsafe {
                let mut ex = GetWindowLongW(self.hwnd, GWL_EXSTYLE) as u32;
                if unlocked {
                    ex &= !WS_EX_TRANSPARENT;
                } else {
                    ex |= WS_EX_TRANSPARENT;
                }
                SetWindowLongW(self.hwnd, GWL_EXSTYLE, ex as i32);
            }
        }
    }

    /// Returns Some((x, y)) if the user finished dragging the unlocked overlay to a new position.
    pub fn take_dragged_position(&self) -> Option<(i32, i32)> {
        if DRAG_MOVED.swap(false, Ordering::SeqCst) {
            Some((
                DRAG_NEW_X.load(Ordering::SeqCst),
                DRAG_NEW_Y.load(Ordering::SeqCst),
            ))
        } else {
            None
        }
    }

    pub fn hide(&mut self) {
        if !self.hwnd.is_null() {
            unsafe {
                DestroyWindow(self.hwnd);
            }
            self.hwnd = std::ptr::null_mut();
            self.last_w = 0;
            self.last_h = 0;
            self.last_render_key.clear();
        }
    }

    pub fn update(
        &mut self,
        visible: bool,
        cfg: &OverlayConfig,
        snap: &TelemetrySnapshot,
        gaming_mode: bool,
        gpu_hot_limit: u32,
    ) {
        if !visible {
            self.hide();
            return;
        }

        ensure_registered();
        if self.hwnd.is_null() {
            self.create_window();
            if self.hwnd.is_null() {
                return;
            }
        }

        let items = collect_metrics(cfg, snap, gaming_mode, gpu_hot_limit);
        let show_graph = cfg.metrics.frametime_graph && snap.recent_ft_len >= 2;
        if items.is_empty() && !show_graph {
            self.hide();
            return;
        }

        // Skip full rasterization & UpdateLayeredWindow if rendered content/style is unchanged
        let mut key = format!(
            "{:?}|{:?}|{}|{}|{}|{}|{}|{}|{}|{}|{}|{}|{}|{}|{}",
            cfg.layout,
            cfg.anchor,
            cfg.margin_x,
            cfg.margin_y,
            cfg.custom_x,
            cfg.custom_y,
            cfg.bg_opacity,
            cfg.master_opacity,
            cfg.font_size,
            cfg.monospace,
            cfg.corner_radius,
            cfg.show_border,
            cfg.show_labels,
            self.drag_unlocked,
            show_graph
        );
        key.push_str(&cfg.accent_hex);
        for it in &items {
            key.push('|');
            key.push_str(it.label);
            key.push(':');
            key.push_str(&it.value);
        }
        if show_graph {
            let n = (snap.recent_ft_len as usize).min(snap.recent_frametimes_ms.len());
            key.push_str(&format!("|G:{n}:"));
            for &v in &snap.recent_frametimes_ms[..n] {
                key.push_str(&format!("{},", (v * 10.0) as u32));
            }
        }
        if self.last_render_key == key {
            // Re-assert topmost Z-order even when text hasn't changed so fullscreen/borderless
            // games cannot bury the HUD behind the game window.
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
            return;
        }
        self.last_render_key = key;

        self.render(cfg, &items, snap, show_graph);
    }

    fn create_window(&mut self) {
        let class_w = to_wide(OVERLAY_CLASS);
        let title_w = to_wide("FrameGuardia Overlay");
        let mut ex = WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_LAYERED;
        if !self.drag_unlocked {
            ex |= WS_EX_TRANSPARENT;
        }
        unsafe {
            let hinst = GetModuleHandleW(std::ptr::null());
            let hwnd = CreateWindowExW(
                ex,
                class_w.as_ptr(),
                title_w.as_ptr(),
                WS_POPUP,
                16,
                16,
                200,
                32,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                hinst,
                std::ptr::null(),
            );
            if !hwnd.is_null() {
                self.hwnd = hwnd;
            }
        }
    }

    fn render(
        &mut self,
        cfg: &OverlayConfig,
        items: &[MetricItem],
        snap: &TelemetrySnapshot,
        show_graph: bool,
    ) {
        let font_px = cfg.font_size.clamp(10, 22) as i32;
        let face = if cfg.monospace { "Consolas" } else { "Segoe UI" };
        let f_val = make_font(face, -font_px, 700, false);
        let f_lbl = make_font("Segoe UI", -(font_px - 2).max(9), 600, false);

        let accent_rgb = parse_hex_rgb(&cfg.accent_hex, [0x16, 0xC7, 0x84]);
        let accent_col = Color::rgb(accent_rgb[0], accent_rgb[1], accent_rgb[2]);
        let text_rgb = parse_hex_rgb(&cfg.text_hex, [0xF4, 0xF5, 0xF7]);
        let text_col = Color::rgb(text_rgb[0], text_rgb[1], text_rgb[2]);
        let warn_rgb = parse_hex_rgb(&cfg.warn_hex, [0xF5, 0x9E, 0x0B]);
        let warn_col = Color::rgb(warn_rgb[0], warn_rgb[1], warn_rgb[2]);

        let pad_x = match cfg.layout {
            OverlayLayout::CompactPill => 10,
            _ => 12,
        };
        let pad_y = match cfg.layout {
            OverlayLayout::CompactPill => 5,
            _ => 8,
        };
        let row_h = font_px + 7;
        let horiz_graph_w = if show_graph { 82 } else { 0 };
        let vert_graph_h = if show_graph { 34 } else { 0 };

        // Measure required dimensions using a tiny 1x1 scratch surface for GDI text metrics
        let (win_w, win_h, item_widths) = {
            let Some(meas) = Surface::new_opaque(4, 4, theme::BG_WINDOW) else {
                unsafe {
                    DeleteObject(f_val as HGDIOBJ);
                    DeleteObject(f_lbl as HGDIOBJ);
                }
                return;
            };
            let mut widths: Vec<(i32, i32)> = Vec::with_capacity(items.len());
            for it in items {
                let lw = if cfg.show_labels && !it.label.is_empty() {
                    meas.measure_text(it.label, f_lbl).0 + 5
                } else {
                    0
                };
                let vw = meas.measure_text(&it.value, f_val).0 + 2;
                widths.push((lw, vw));
            }
            match cfg.layout {
                OverlayLayout::HorizontalBar | OverlayLayout::CompactPill => {
                    let sep = if cfg.layout == OverlayLayout::CompactPill { 10 } else { 14 };
                    let graph_extra = if show_graph { horiz_graph_w + sep } else { 0 };
                    let total_inner: i32 = widths
                        .iter()
                        .map(|(lw, vw)| lw + vw)
                        .sum::<i32>()
                        + (items.len().saturating_sub(1) as i32) * sep
                        + graph_extra
                        + if self.drag_unlocked { 56 } else { 12 };
                    let w = (total_inner + pad_x * 2).clamp(120, 1520);
                    let h = (row_h + pad_y * 2).clamp(24, 64);
                    (w, h, widths)
                }
                OverlayLayout::VerticalHud => {
                    let max_lbl = widths.iter().map(|(lw, _)| *lw).max().unwrap_or(0);
                    let max_val = widths.iter().map(|(_, vw)| *vw).max().unwrap_or(60);
                    let header_h = if self.drag_unlocked { 20 } else { 0 };
                    let w = (max_lbl + max_val + pad_x * 2 + 18).clamp(160, 420);
                    let h = (items.len() as i32 * row_h + pad_y * 2 + header_h + vert_graph_h)
                        .clamp(32, 660);
                    (w, h, widths)
                }
            }
        };

        let Some(mut surf) = Surface::new_transparent(win_w, win_h) else {
            unsafe {
                DeleteObject(f_val as HGDIOBJ);
                DeleteObject(f_lbl as HGDIOBJ);
            }
            return;
        };
        // Single tiny reusable scratch DIB for all text items in this overlay frame
        let Some(mut scratch) = Surface::new_opaque(win_w.min(480), row_h.max(24), Color::rgb(0, 0, 0)) else {
            unsafe {
                DeleteObject(f_val as HGDIOBJ);
                DeleteObject(f_lbl as HGDIOBJ);
            }
            return;
        };

        let bg_alpha = ((cfg.bg_opacity.min(100) as u32 * 245) / 100) as u8;
        let radius = if cfg.layout == OverlayLayout::CompactPill {
            (win_h as f32 * 0.5).min(24.0)
        } else {
            cfg.corner_radius.min(18) as f32
        };
        let border = if self.drag_unlocked {
            Some(accent_col.with_alpha(230))
        } else if cfg.show_border && bg_alpha > 0 {
            Some(Color::rgba(0x2C, 0x30, 0x38, bg_alpha.max(120)))
        } else {
            None
        };

        if bg_alpha > 0 || border.is_some() {
            surf.fill_rounded_rect(
                Rect::new(0, 0, win_w, win_h),
                radius,
                Color::rgba(0x0D, 0x0E, 0x11, bg_alpha),
                border,
            );
        }

        let shadow = cfg.bg_opacity < 55;

        match cfg.layout {
            OverlayLayout::HorizontalBar | OverlayLayout::CompactPill => {
                let sep = if cfg.layout == OverlayLayout::CompactPill { 10 } else { 14 };
                let cy = win_h as f32 * 0.5;
                // Leading brand dot
                surf.fill_circle(pad_x as f32 + 3.0, cy, 3.0, accent_col);
                let mut x = pad_x + 12;
                let y = (win_h - row_h) / 2;

                for (idx, it) in items.iter().enumerate() {
                    let (lw, vw) = item_widths[idx];
                    if lw > 0 {
                        surf.draw_text_layered_with_scratch(
                            &mut scratch,
                            it.label,
                            Rect::new(x, y, lw, row_h),
                            f_lbl,
                            theme::TEXT_MUTED,
                            Align::Left,
                            shadow,
                        );
                        x += lw;
                    }
                    let val_col = if it.accent == theme::TEXT_PRIMARY {
                        text_col
                    } else {
                        it.accent
                    };
                    surf.draw_text_layered_with_scratch(
                        &mut scratch,
                        &it.value,
                        Rect::new(x, y, vw + 2, row_h),
                        f_val,
                        val_col,
                        Align::Left,
                        shadow,
                    );
                    x += vw;
                    if idx + 1 < items.len() || show_graph {
                        // Subtle vertical divider
                        let dx = x + sep / 2;
                        surf.fill_rect(
                            Rect::new(dx, pad_y + 3, 1, (win_h - pad_y * 2 - 6).max(6)),
                            Color::rgba(255, 255, 255, if bg_alpha > 20 { 26 } else { 48 }),
                        );
                        x += sep;
                    }
                }
                if show_graph {
                    let gx = x;
                    let gy = pad_y + 2;
                    let gw = (win_w - gx - pad_x - if self.drag_unlocked { 46 } else { 0 }).max(40);
                    let gh = (win_h - pad_y * 2 - 4).max(14);
                    draw_frametime_sparkline(
                        &mut surf,
                        Rect::new(gx, gy, gw, gh),
                        &snap.recent_frametimes_ms,
                        snap.recent_ft_len as usize,
                        accent_col,
                        warn_col,
                    );
                }
                if self.drag_unlocked {
                    surf.draw_text_layered_with_scratch(
                        &mut scratch,
                        "DRAG",
                        Rect::new(win_w - 46, y, 40, row_h),
                        f_lbl,
                        accent_col,
                        Align::Right,
                        false,
                    );
                }
            }
            OverlayLayout::VerticalHud => {
                let mut y = pad_y;
                if self.drag_unlocked {
                    surf.draw_text_layered_with_scratch(
                        &mut scratch,
                        "DRAG TO MOVE",
                        Rect::new(pad_x, y, win_w - pad_x * 2, 16),
                        f_lbl,
                        accent_col,
                        Align::Center,
                        false,
                    );
                    y += 18;
                }
                for it in items {
                    surf.fill_circle(pad_x as f32 + 3.0, y as f32 + row_h as f32 * 0.5, 2.5, it.accent);
                    if cfg.show_labels && !it.label.is_empty() {
                        surf.draw_text_layered_with_scratch(
                            &mut scratch,
                            it.label,
                            Rect::new(pad_x + 11, y, win_w / 2, row_h),
                            f_lbl,
                            theme::TEXT_SECONDARY,
                            Align::Left,
                            shadow,
                        );
                    }
                    let val_col = if it.accent == theme::TEXT_PRIMARY {
                        text_col
                    } else {
                        it.accent
                    };
                    surf.draw_text_layered_with_scratch(
                        &mut scratch,
                        &it.value,
                        Rect::new(pad_x + 11, y, win_w - pad_x * 2 - 11, row_h),
                        f_val,
                        val_col,
                        if cfg.show_labels { Align::Right } else { Align::Left },
                        shadow,
                    );
                    y += row_h;
                }
                if show_graph {
                    let gr = Rect::new(pad_x, y + 4, (win_w - pad_x * 2).max(60), vert_graph_h - 6);
                    draw_frametime_sparkline(
                        &mut surf,
                        gr,
                        &snap.recent_frametimes_ms,
                        snap.recent_ft_len as usize,
                        accent_col,
                        warn_col,
                    );
                }
            }
        }

        let (px, py) = compute_position(cfg, win_w, win_h);
        let pt_dst = POINT { x: px, y: py };
        let pt_src = POINT { x: 0, y: 0 };
        let size = SIZE {
            cx: win_w,
            cy: win_h,
        };
        let master_alpha = ((cfg.master_opacity.clamp(25, 100) as u32 * 255) / 100) as u8;
        let blend = BLENDFUNCTION {
            BlendOp: AC_SRC_OVER as u8,
            BlendFlags: 0,
            SourceConstantAlpha: master_alpha,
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
            ShowWindow(self.hwnd, SW_SHOWNOACTIVATE);
            // Always re-assert topmost without ever stealing focus so borderless/fullscreen
            // games like VALORANT never push the HUD behind the game surface.
            SetWindowPos(
                self.hwnd,
                HWND_TOPMOST,
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
            );
            self.last_w = win_w;
            self.last_h = win_h;
            DeleteObject(f_val as HGDIOBJ);
            DeleteObject(f_lbl as HGDIOBJ);
        }
    }
}

impl Drop for PerformanceOverlay {
    fn drop(&mut self) {
        self.hide();
    }
}

fn collect_metrics(
    cfg: &OverlayConfig,
    snap: &TelemetrySnapshot,
    gaming_mode: bool,
    gpu_hot_limit: u32,
) -> Vec<MetricItem> {
    let m = &cfg.metrics;
    let accent_rgb = parse_hex_rgb(&cfg.accent_hex, [0x16, 0xC7, 0x84]);
    let accent = Color::rgb(accent_rgb[0], accent_rgb[1], accent_rgb[2]);
    let warn_rgb = parse_hex_rgb(&cfg.warn_hex, [0xF5, 0x9E, 0x0B]);
    let warn = Color::rgb(warn_rgb[0], warn_rgb[1], warn_rgb[2]);

    let mut out = Vec::with_capacity(12);

    if m.game_name {
        if let Some(g) = &snap.active_game {
            out.push(MetricItem {
                label: "",
                value: g.name.clone(),
                accent,
            });
        }
    }
    if m.fps {
        let val = match snap.fps {
            Some(fps) => format!("{fps:.0}"),
            None => "--".into(),
        };
        out.push(MetricItem {
            label: "FPS",
            value: val,
            accent,
        });
    }
    if m.fps_1_low {
        let val = match snap.fps_1_low {
            Some(low) => format!("{low:.0}"),
            None => "--".into(),
        };
        out.push(MetricItem {
            label: "1%L",
            value: val,
            accent: theme::CYAN,
        });
    }
    if m.fps_0_1_low {
        let val = match snap.fps_0_1_low {
            Some(low) => format!("{low:.0}"),
            None => "--".into(),
        };
        out.push(MetricItem {
            label: "0.1%",
            value: val,
            accent: theme::VIOLET,
        });
    }
    if m.frametime {
        let val = match snap.frametime_ms {
            Some(ft) => format!("{ft:.1}ms"),
            None => "--".into(),
        };
        let col = match snap.frametime_ms {
            Some(ft) if ft >= 20.0 => warn,
            _ => theme::TEXT_PRIMARY,
        };
        out.push(MetricItem {
            label: "FT",
            value: val,
            accent: col,
        });
    }
    if m.present_mode {
        let col = match snap.present_mode {
            PresentMode::HardwareIndependentFlip | PresentMode::HardwareComposed => accent,
            PresentMode::ComposedFlip => warn,
            PresentMode::Copy => theme::RED,
            PresentMode::Unknown => theme::TEXT_MUTED,
        };
        out.push(MetricItem {
            label: "FLIP",
            value: snap.present_mode.short_label().into(),
            accent: col,
        });
    }
    if m.render_latency {
        let val = match snap.render_latency_ms {
            Some(rl) => format!("{rl:.1}ms"),
            None => "--".into(),
        };
        let col = match snap.render_latency_ms {
            Some(rl) if rl >= 25.0 => theme::RED,
            Some(rl) if rl >= 15.0 => warn,
            _ => theme::CYAN,
        };
        out.push(MetricItem {
            label: "RLAT",
            value: val,
            accent: col,
        });
    }
    if m.input_latency {
        let val = match snap.input_latency_ms {
            Some(il) => format!("{il:.1}ms"),
            None => "--".into(),
        };
        let col = match snap.input_latency_ms {
            Some(il) if il >= 35.0 => theme::RED,
            Some(il) if il >= 20.0 => warn,
            _ => accent,
        };
        out.push(MetricItem {
            label: "INP",
            value: val,
            accent: col,
        });
    }
    if m.network_ping {
        let val = match snap.network_ping_ms {
            Some(ms) => format!("{ms}ms"),
            None => "--".into(),
        };
        let col = match snap.network_ping_ms {
            Some(ms) if ms >= 90 => theme::RED,
            Some(ms) if ms >= 50 => warn,
            _ => accent,
        };
        out.push(MetricItem {
            label: "PING",
            value: val,
            accent: col,
        });
    }
    if m.cpu_mhz || m.cpu_pct {
        let val = match (m.cpu_mhz, m.cpu_pct) {
            (true, true) => format!("{}MHz {:.0}%", snap.effective_cpu_mhz, snap.total_cpu_pct),
            (true, false) => format!("{} MHz", snap.effective_cpu_mhz),
            (false, true) => format!("{:.0}%", snap.total_cpu_pct),
            _ => unreachable!(),
        };
        out.push(MetricItem {
            label: "CPU",
            value: val,
            accent: if snap.is_throttling { warn } else { theme::TEXT_PRIMARY },
        });
    }
    if m.cpu_cap {
        out.push(MetricItem {
            label: "CAP",
            value: format_mhz(snap.active_cap_mhz),
            accent: theme::CYAN,
        });
    }
    if snap.gpu_available && (m.gpu_temp || m.gpu_util || m.gpu_power || m.gpu_clock) {
        let mut parts: Vec<String> = Vec::with_capacity(4);
        if m.gpu_temp && snap.gpu_temp_available {
            parts.push(format!("{}°C", snap.gpu_temp_c));
        }
        if m.gpu_util {
            parts.push(format!("{}%", snap.gpu_util_pct));
        }
        if m.gpu_clock && snap.gpu_clock_mhz > 0 {
            parts.push(format!("{}MHz", snap.gpu_clock_mhz));
        }
        if m.gpu_power && snap.gpu_power_w > 0.1 {
            parts.push(format!("{:.0}W", snap.gpu_power_w));
        }
        if !parts.is_empty() {
            let col = if snap.gpu_temp_available && snap.gpu_temp_c >= gpu_hot_limit {
                theme::RED
            } else if snap.gpu_temp_available && snap.gpu_temp_c >= 75 {
                warn
            } else {
                theme::TEXT_PRIMARY
            };
            out.push(MetricItem {
                label: "GPU",
                value: parts.join(" "),
                accent: col,
            });
        }
    }
    if snap.gpu_available && m.gpu_vram {
        out.push(MetricItem {
            label: "VRAM",
            value: format!("{:.1}GB", snap.gpu_vram_used_mb as f32 / 1024.0),
            accent: theme::VIOLET,
        });
    }
    if m.ram {
        let used = (snap.total_ram_gb - snap.free_ram_gb).max(0.0);
        out.push(MetricItem {
            label: "RAM",
            value: format!("{used:.1}/{:.0}GB", snap.total_ram_gb),
            accent: if snap.free_ram_gb < 2.5 { warn } else { theme::TEXT_PRIMARY },
        });
    }
    if m.thermal_status {
        let (txt, col) = if snap.is_throttling {
            ("THROTTLE", warn)
        } else if gaming_mode {
            ("COOL", accent)
        } else {
            ("STANDBY", theme::CYAN)
        };
        out.push(MetricItem {
            label: "",
            value: txt.into(),
            accent: col,
        });
    }
    if m.bottleneck && snap.bottleneck != BottleneckState::Unknown {
        let col = match snap.bottleneck {
            BottleneckState::ThermalBound => theme::RED,
            BottleneckState::CpuBound => warn,
            BottleneckState::GpuBound => theme::CYAN,
            BottleneckState::Balanced => accent,
            BottleneckState::Unknown => theme::TEXT_MUTED,
        };
        out.push(MetricItem {
            label: "BND",
            value: snap.bottleneck.short_label().into(),
            accent: col,
        });
    }
    if m.session_time {
        if let Some(g) = &snap.active_game {
            let mins = g.session_secs / 60;
            let secs = g.session_secs % 60;
            out.push(MetricItem {
                label: "TIME",
                value: format!("{mins:02}:{secs:02}"),
                accent: theme::TEXT_SECONDARY,
            });
        }
    }
    if m.clock_time {
        out.push(MetricItem {
            label: "",
            value: local_hm(),
            accent: theme::TEXT_SECONDARY,
        });
    }

    out
}

fn compute_position(cfg: &OverlayConfig, w: i32, h: i32) -> (i32, i32) {
    let sw = unsafe { GetSystemMetrics(SM_CXSCREEN) }.max(800);
    let sh = unsafe { GetSystemMetrics(SM_CYSCREEN) }.max(600);
    let mx = cfg.margin_x.clamp(0, sw / 2);
    let my = cfg.margin_y.clamp(0, sh / 2);

    match cfg.anchor {
        OverlayAnchor::TopLeft => (mx, my),
        OverlayAnchor::TopCenter => ((sw - w) / 2, my),
        OverlayAnchor::TopRight => (sw - w - mx, my),
        OverlayAnchor::BottomLeft => (mx, sh - h - my),
        OverlayAnchor::BottomRight => (sw - w - mx, sh - h - my),
        OverlayAnchor::Custom => (
            cfg.custom_x.clamp(0, (sw - w).max(0)),
            cfg.custom_y.clamp(0, (sh - h).max(0)),
        ),
    }
}

fn ensure_registered() {
    REGISTER_ONCE.call_once(|| {
        let class_w = to_wide(OVERLAY_CLASS);
        unsafe {
            let hinst = GetModuleHandleW(std::ptr::null());
            let wc = WNDCLASSW {
                style: 0,
                lpfnWndProc: Some(overlay_wnd_proc),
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

unsafe extern "system" fn overlay_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_NCHITTEST => {
            if DRAG_UNLOCKED.load(Ordering::Relaxed) {
                HTCAPTION as LRESULT
            } else {
                HTCLIENT as LRESULT
            }
        }
        WM_EXITSIZEMOVE => {
            let mut rc: RECT = unsafe { std::mem::zeroed() };
            unsafe {
                if GetWindowRect(hwnd, &mut rc) != 0 {
                    DRAG_NEW_X.store(rc.left, Ordering::SeqCst);
                    DRAG_NEW_Y.store(rc.top, Ordering::SeqCst);
                    DRAG_MOVED.store(true, Ordering::SeqCst);
                }
            }
            0
        }
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}

fn draw_frametime_sparkline(
    surf: &mut Surface,
    r: Rect,
    samples: &[f32],
    len: usize,
    accent: Color,
    warn: Color,
) {
    let n = len.min(samples.len());
    if n < 2 || r.w < 16 || r.h < 10 {
        return;
    }

    surf.fill_rounded_rect(
        r,
        4.0,
        Color::rgba(0x08, 0x09, 0x0C, 150),
        Some(Color::rgba(255, 255, 255, 24)),
    );

    let data = &samples[..n];
    let mut max_ms = 22.0f32;
    for &v in data {
        if v > max_ms {
            max_ms = v;
        }
    }
    max_ms = max_ms.min(60.0);

    // Subtle 16.6ms (60 FPS) reference line
    let ref_y = r.y as f32 + r.h as f32 - 2.0 - ((16.67 / max_ms).min(1.0) * (r.h - 4) as f32);
    surf.draw_line_aa(
        r.x as f32 + 2.0,
        ref_y,
        (r.x + r.w) as f32 - 2.0,
        ref_y,
        1.0,
        Color::rgba(255, 255, 255, 26),
    );

    let inner_w = (r.w - 4).max(4) as f32;
    let inner_h = (r.h - 4).max(4) as f32;
    let step_x = inner_w / (n - 1) as f32;

    for i in 1..n {
        let v0 = data[i - 1].clamp(0.0, max_ms);
        let v1 = data[i].clamp(0.0, max_ms);
        let x0 = r.x as f32 + 2.0 + (i - 1) as f32 * step_x;
        let x1 = r.x as f32 + 2.0 + i as f32 * step_x;
        let y0 = r.y as f32 + r.h as f32 - 2.0 - (v0 / max_ms) * inner_h;
        let y1 = r.y as f32 + r.h as f32 - 2.0 - (v1 / max_ms) * inner_h;
        let peak = v0.max(v1);
        let col = if peak >= 33.0 {
            theme::RED
        } else if peak >= 20.0 {
            warn
        } else {
            accent
        };
        surf.draw_line_aa(x0, y0, x1, y1, 1.5, col);
    }
}

fn to_wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}
