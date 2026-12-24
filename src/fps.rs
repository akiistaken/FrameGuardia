//! Anti-cheat-safe ETW DXGI / D3D9 / DxgKrnl Framerate, 1% & 0.1% Low FPS, Frametime,
//! Stutter Counter, PresentMode, Render Latency & Input-to-Frame Latency.
//! Zero DLL injection, zero game hooks. Starts only when needed and frees all resources when off.

use serde::Serialize;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::Mutex;
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};
use windows_sys::core::GUID;
use windows_sys::Win32::Foundation::{ERROR_ALREADY_EXISTS, ERROR_SUCCESS};
use windows_sys::Win32::System::Diagnostics::Etw::{
    CloseTrace, ControlTraceW, EnableTraceEx2, OpenTraceW, ProcessTrace, StartTraceW,
    CONTROLTRACE_HANDLE, ENABLE_TRACE_PARAMETERS, ENABLE_TRACE_PARAMETERS_VERSION_2,
    EVENT_CONTROL_CODE_DISABLE_PROVIDER, EVENT_CONTROL_CODE_ENABLE_PROVIDER,
    EVENT_FILTER_DESCRIPTOR, EVENT_FILTER_TYPE_PID, EVENT_RECORD, EVENT_TRACE_CONTROL_STOP,
    EVENT_TRACE_LOGFILEW, EVENT_TRACE_PROPERTIES, EVENT_TRACE_REAL_TIME_MODE, PROCESSTRACE_HANDLE,
    PROCESS_TRACE_MODE_EVENT_RECORD, PROCESS_TRACE_MODE_REAL_TIME, TRACE_LEVEL_INFORMATION,
    WNODE_FLAG_TRACED_GUID,
};
use windows_sys::Win32::System::Performance::{QueryPerformanceCounter, QueryPerformanceFrequency};
use windows_sys::Win32::System::Threading::GetCurrentProcessId;
use windows_sys::Win32::UI::WindowsAndMessaging::{GetForegroundWindow, GetWindowThreadProcessId};

/// Microsoft-Windows-DXGI ETW Provider GUID {CA11C036-0102-4A2D-A6AD-F03CFED5D3C9}
/// Manifest keywords: 0x1 = Objects (IDs 1..12), 0x2 = Events (Present 42/43, MPO 55/56).
const DXGI_PROVIDER_GUID: GUID = GUID {
    data1: 0xCA11C036,
    data2: 0x0102,
    data3: 0x4A2D,
    data4: [0xA6, 0xAD, 0xF0, 0x3C, 0xFE, 0xD5, 0xD3, 0xC9],
};
const DXGI_KEYWORD_EVENTS: u64 = 0x2;
const DXGI_PRESENT_START: u16 = 42;
const DXGI_PRESENT_STOP: u16 = 43;
const DXGI_PRESENT_MPO_START: u16 = 55;
const DXGI_PRESENT_MPO_STOP: u16 = 56;

/// Microsoft-Windows-D3D9 ETW Provider GUID {783ACA0A-790E-4D7F-8451-AA850511C6B9}
/// Manifest keywords: 0x2 = Events (Present Start=1, Stop=2).
const D3D9_PROVIDER_GUID: GUID = GUID {
    data1: 0x783ACA0A,
    data2: 0x790E,
    data3: 0x4D7F,
    data4: [0x84, 0x51, 0xAA, 0x85, 0x05, 0x11, 0xC6, 0xB9],
};
const D3D9_KEYWORD_EVENTS: u64 = 0x2;
const D3D9_PRESENT_START: u16 = 1;
const D3D9_PRESENT_STOP: u16 = 2;

/// Microsoft-Windows-DxgKrnl ETW Provider GUID {802EC45A-1E99-4B83-9920-87C98277BA9D}
/// Manifest keywords: 0x0800_0000 = Present (Event 184 = Present_Info, 166 = Flip, 259/260 = MMIOFlipMPO).
/// Used for OpenGL/Vulkan frame fallback and PresentMode classification.
const DXGKRNL_PROVIDER_GUID: GUID = GUID {
    data1: 0x802EC45A,
    data2: 0x1E99,
    data3: 0x4B83,
    data4: [0x99, 0x20, 0x87, 0xC9, 0x82, 0x77, 0xBA, 0x9D],
};
const DXGKRNL_KEYWORD_PRESENT: u64 = 0x0800_0000;
const DXGKRNL_FLIP_INFO: u16 = 166;
const DXGKRNL_PRESENT_INFO: u16 = 184;
const DXGKRNL_MMIO_FLIP_MPO: u16 = 259;
const DXGKRNL_MMIO_FLIP_MPO2: u16 = 260;

const LEGACY_SESSION_NAME: &str = "FrameGuardia_DXGI_FPS";

/// Per-process ETW session name. A fixed name collides with an orphaned session left behind
/// by a killed/crashed earlier instance (StartTraceW then fails with ERROR_ACCESS_DENIED /
/// ERROR_ALREADY_EXISTS forever), so suffix our PID.
fn session_name() -> String {
    format!("{LEGACY_SESSION_NAME}_{}", OWN_PID.load(Ordering::Relaxed))
}
const RING_CAP: usize = 1024;
const LOW_1PCT_WINDOW: usize = 256;
const LOW_0_1PCT_WINDOW: usize = 1024;
pub const SPARKLINE_LEN: usize = 48;
const STALE_TIMEOUT: Duration = Duration::from_millis(2500);
const TARGET_FALLBACK_TIMEOUT: Duration = Duration::from_secs(3);
const RETRY_BACKOFF: Duration = Duration::from_secs(5);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum PresentMode {
    #[default]
    Unknown,
    HardwareIndependentFlip,
    HardwareComposed,
    ComposedFlip,
    Copy,
}

impl PresentMode {
    pub fn short_label(self) -> &'static str {
        match self {
            Self::HardwareIndependentFlip => "iFLIP",
            Self::HardwareComposed => "hFLIP",
            Self::ComposedFlip => "cFLIP",
            Self::Copy => "COPY",
            Self::Unknown => "--",
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub struct FrameMetrics {
    pub fps: Option<f32>,
    pub fps_1_low: Option<f32>,
    pub fps_0_1_low: Option<f32>,
    pub frametime_ms: Option<f32>,
    pub render_latency_ms: Option<f32>,
    pub input_latency_ms: Option<f32>,
    pub stutter_count: u32,
    pub present_mode: PresentMode,
    pub recent_frametimes_ms: [f32; SPARKLINE_LEN],
    pub recent_ft_len: u8,
}

impl Default for FrameMetrics {
    fn default() -> Self {
        Self {
            fps: None,
            fps_1_low: None,
            fps_0_1_low: None,
            frametime_ms: None,
            render_latency_ms: None,
            input_latency_ms: None,
            stutter_count: 0,
            present_mode: PresentMode::Unknown,
            recent_frametimes_ms: [0.0; SPARKLINE_LEN],
            recent_ft_len: 0,
        }
    }
}

struct FrameState {
    /// PID currently populating this ring buffer
    active_pid: u32,
    /// QPC timestamps of recent Present_Start events (ring buffer)
    present_qpc: [u64; RING_CAP],
    /// Consecutive frametimes in microseconds (ring buffer, aligned with present_qpc)
    ft_us: [u32; RING_CAP],
    idx: usize,
    count: usize,
    /// Last Present_Start QPC & thread ID (for frametime delta and Present_Start -> Stop)
    last_start_qpc: u64,
    last_start_tid: u32,
    /// Last DXGI/D3D9 Present_Start QPC so DxgKrnl fallback never double-counts
    last_primary_qpc: u64,
    /// Wall-clock instant of last accepted frame event (for staleness expiry)
    last_event_rx: Option<Instant>,
    /// Wall-clock instant when the configured TARGET_PID was selected (grace period before fg fallback)
    target_set_at: Option<Instant>,
    /// Wall-clock instant when the configured TARGET_PID last emitted a frame
    last_target_rx: Option<Instant>,
    /// Recent Present_Start -> Present_Stop duration in microseconds
    last_render_us: u32,
    /// Recent Raw Input -> Present_Start duration in microseconds
    last_input_us: u32,
    /// Latest classified presentation mode & timestamp of last hardware flip signal
    present_mode: PresentMode,
    last_hw_flip_qpc: u64,
}

impl FrameState {
    const fn new() -> Self {
        Self {
            active_pid: 0,
            present_qpc: [0; RING_CAP],
            ft_us: [0; RING_CAP],
            idx: 0,
            count: 0,
            last_start_qpc: 0,
            last_start_tid: 0,
            last_primary_qpc: 0,
            last_event_rx: None,
            target_set_at: None,
            last_target_rx: None,
            last_render_us: 0,
            last_input_us: 0,
            present_mode: PresentMode::Unknown,
            last_hw_flip_qpc: 0,
        }
    }

    fn reset_frames(&mut self, new_pid: u32) {
        self.active_pid = new_pid;
        self.idx = 0;
        self.count = 0;
        self.last_start_qpc = 0;
        self.last_start_tid = 0;
        self.last_primary_qpc = 0;
        self.last_event_rx = None;
        self.last_render_us = 0;
        self.last_input_us = 0;
        self.present_mode = PresentMode::Unknown;
        self.last_hw_flip_qpc = 0;
    }

    fn note_present_mode(&mut self, pid: u32, mode: PresentMode, ts: u64, freq: u64) {
        if mode == PresentMode::Unknown {
            return;
        }
        if self.active_pid != 0 && self.active_pid != pid {
            return;
        }
        if matches!(
            mode,
            PresentMode::HardwareIndependentFlip | PresentMode::HardwareComposed
        ) {
            self.last_hw_flip_qpc = ts;
            self.present_mode = mode;
        } else if self.last_hw_flip_qpc == 0
            || ts.saturating_sub(self.last_hw_flip_qpc) > freq.saturating_mul(2)
        {
            // Only downgrade to ComposedFlip / Copy if no direct hardware flip fired in the last 2s
            self.present_mode = mode;
        }
    }

    fn reset_all(&mut self, new_target: u32) {
        self.reset_frames(0);
        self.last_target_rx = None;
        self.target_set_at = if new_target != 0 {
            Some(Instant::now())
        } else {
            None
        };
    }

    fn record_present_start(&mut self, pid: u32, tid: u32, ts: u64, is_primary: bool, freq: u64) {
        if self.active_pid != pid {
            self.reset_frames(pid);
        }

        // Ignore DxgKrnl fallback events whenever DXGI or D3D9 is actively firing for this PID
        if !is_primary
            && self.last_primary_qpc > 0
            && ts.saturating_sub(self.last_primary_qpc) < freq.saturating_mul(3) / 2
        {
            return;
        }

        if is_primary {
            self.last_primary_qpc = ts;
        }

        let prev = self.last_start_qpc;
        // Guard against out-of-order timestamps across providers/threads
        if prev > 0 && ts <= prev {
            return;
        }

        let dt_us = if prev > 0 {
            qpc_delta_to_us_with_freq(ts - prev, freq)
        } else {
            0
        };

        // Ignore sub-0.25ms duplicate calls (e.g. auxiliary swapchains)
        if prev > 0 && dt_us < 250 {
            return;
        }

        self.last_start_qpc = ts;
        self.last_start_tid = tid;
        self.last_event_rx = Some(Instant::now());

        if dt_us >= 250 && dt_us < 2_000_000 {
            self.present_qpc[self.idx] = ts;
            self.ft_us[self.idx] = dt_us;
            self.idx = (self.idx + 1) % RING_CAP;
            if self.count < RING_CAP {
                self.count += 1;
            }
        }

        // Correlate pending Raw Input QPC -> this Present (Input-to-Frame Latency).
        // Only consume PENDING_INPUT_QPC once a Present occurs AFTER the input event,
        // so buffered earlier frames in an ETW flush batch never wipe a newer click!
        let in_qpc = PENDING_INPUT_QPC.load(Ordering::Relaxed);
        if in_qpc > 0 && ts > in_qpc {
            if PENDING_INPUT_QPC
                .compare_exchange(in_qpc, 0, Ordering::Relaxed, Ordering::Relaxed)
                .is_ok()
            {
                let in_us = qpc_delta_to_us_with_freq(ts - in_qpc, freq);
                if (100..250_000).contains(&in_us) {
                    self.last_input_us = in_us;
                    LAST_INPUT_CONSUMED_QPC.store(ts, Ordering::Relaxed);
                }
            }
        }
    }

    fn record_present_stop(&mut self, pid: u32, tid: u32, ts: u64, freq: u64) {
        if self.active_pid != pid || self.last_start_tid != tid {
            return;
        }
        let start = self.last_start_qpc;
        if start > 0 && ts > start {
            let r_us = qpc_delta_to_us_with_freq(ts - start, freq);
            if (1..250_000).contains(&r_us) {
                self.last_render_us = r_us;
            }
        }
    }

    fn compute_metrics(
        &self,
        freq: u64,
        smooth_render_ms: &mut f32,
        smooth_input_ms: &mut f32,
    ) -> FrameMetrics {
        let Some(last_rx) = self.last_event_rx else {
            return FrameMetrics::default();
        };
        if last_rx.elapsed() > STALE_TIMEOUT || self.count == 0 {
            return FrameMetrics::default();
        }

        let newest_idx = (self.idx + RING_CAP - 1) % RING_CAP;
        let newest_qpc = self.present_qpc[newest_idx];
        let newest_ft_us = self.ft_us[newest_idx];

        // Compute FPS directly from event QPC timestamps over a 1.0s event window.
        // Immune to ETW FlushTimer batching (no 0-frame dropouts or 2x flush spikes).
        let window_qpc = freq; // 1.0 second in QPC ticks
        let cutoff = newest_qpc.saturating_sub(window_qpc);

        let mut win_frames = 0usize;
        let mut oldest_qpc = newest_qpc;
        let mut recent_ft_sum = 0u64;
        let mut recent_ft_cnt = 0usize;

        for offset in 0..self.count {
            let slot = (self.idx + RING_CAP - 1 - offset) % RING_CAP;
            let q = self.present_qpc[slot];
            let ft = self.ft_us[slot];
            if offset < 16 {
                recent_ft_sum += ft as u64;
                recent_ft_cnt += 1;
            }
            if q >= cutoff {
                win_frames += 1;
                oldest_qpc = q;
            } else if offset >= 16 {
                break;
            }
        }

        let fps = if win_frames >= 2 && newest_qpc > oldest_qpc {
            let span_s = (newest_qpc - oldest_qpc) as f64 / freq.max(1) as f64;
            (((win_frames - 1) as f64) / span_s).clamp(1.0, 999.0) as f32
        } else if newest_ft_us > 0 {
            (1_000_000.0 / newest_ft_us as f32).clamp(1.0, 999.0)
        } else {
            return FrameMetrics::default();
        };

        let ft_ms = if recent_ft_cnt > 0 {
            ((recent_ft_sum as f64 / recent_ft_cnt as f64) / 1000.0).clamp(0.2, 2000.0) as f32
        } else {
            1000.0 / fps
        };

        // 1% Low FPS (99th percentile over recent 256 frames) & Stutter Count
        let n1 = self.count.min(LOW_1PCT_WINDOW);
        let mut stutter_count = 0u32;
        let fps_1_low = if n1 >= 8 {
            let mut sorted = [0u32; LOW_1PCT_WINDOW];
            for (dst, offset) in sorted[..n1].iter_mut().zip(0..n1) {
                let slot = (self.idx + RING_CAP - 1 - offset) % RING_CAP;
                *dst = self.ft_us[slot];
            }
            sorted[..n1].sort_unstable();
            let median_us = sorted[n1 / 2].max(500);
            let stutter_thresh = median_us.saturating_mul(2).max(25_000);
            for &ft in &sorted[..n1] {
                if ft >= stutter_thresh {
                    stutter_count = stutter_count.saturating_add(1);
                }
            }
            let idx99 = ((n1 as f32 * 0.99).floor() as usize).min(n1 - 1);
            let p99_us = sorted[idx99].max(500);
            Some((1_000_000.0 / p99_us as f32).min(fps).clamp(1.0, 999.0))
        } else {
            Some(fps)
        };

        // 0.1% Low FPS (99.9th percentile over recent up to 1024 frames)
        let n01 = self.count.min(LOW_0_1PCT_WINDOW);
        let fps_0_1_low = if n01 >= 32 {
            let mut sorted = [0u32; LOW_0_1PCT_WINDOW];
            for (dst, offset) in sorted[..n01].iter_mut().zip(0..n01) {
                let slot = (self.idx + RING_CAP - 1 - offset) % RING_CAP;
                *dst = self.ft_us[slot];
            }
            sorted[..n01].sort_unstable();
            let idx999 = ((n01 as f32 * 0.999).floor() as usize).min(n01 - 1);
            let p999_us = sorted[idx999].max(500);
            let val = (1_000_000.0 / p999_us as f32)
                .min(fps_1_low.unwrap_or(fps))
                .clamp(1.0, 999.0);
            Some(val)
        } else {
            fps_1_low
        };

        // Chronological frametime sparkline (oldest -> newest, up to SPARKLINE_LEN samples)
        let mut recent_frametimes_ms = [0.0f32; SPARKLINE_LEN];
        let spark_n = self.count.min(SPARKLINE_LEN);
        for (i, dst) in recent_frametimes_ms.iter_mut().take(spark_n).enumerate() {
            let offset = spark_n - 1 - i;
            let slot = (self.idx + RING_CAP - 1 - offset) % RING_CAP;
            *dst = (self.ft_us[slot] as f32 / 1000.0).clamp(0.2, 200.0);
        }

        // Render Latency (smoothed Present_Start -> Present_Stop + half-frame pacing queue)
        let est_render = if self.last_render_us > 0 && self.last_render_us < 250_000 {
            let cur = self.last_render_us as f32 / 1000.0;
            (cur + ft_ms * 0.5).clamp(0.5, 200.0)
        } else {
            ft_ms.clamp(0.8, 200.0)
        };
        if *smooth_render_ms <= 0.01 {
            *smooth_render_ms = est_render;
        } else {
            *smooth_render_ms = *smooth_render_ms * 0.7 + est_render * 0.3;
        }
        let render_ms = Some(*smooth_render_ms);

        // Input-to-Frame Latency (Raw Input QPC -> next Present QPC)
        let input_ms = if (100..250_000).contains(&self.last_input_us) {
            let cur = self.last_input_us as f32 / 1000.0;
            if *smooth_input_ms <= 0.01 {
                *smooth_input_ms = cur;
            } else {
                *smooth_input_ms = *smooth_input_ms * 0.65 + cur * 0.35;
            }
            Some(*smooth_input_ms)
        } else if *smooth_input_ms > 0.01 {
            Some(*smooth_input_ms)
        } else {
            None
        };

        FrameMetrics {
            fps: Some(fps),
            fps_1_low,
            fps_0_1_low,
            frametime_ms: Some(ft_ms),
            render_latency_ms: render_ms,
            input_latency_ms: input_ms,
            stutter_count,
            present_mode: self.present_mode,
            recent_frametimes_ms,
            recent_ft_len: spark_n as u8,
        }
    }
}

static QPC_FREQ: AtomicU64 = AtomicU64::new(10_000_000);
static OWN_PID: AtomicU32 = AtomicU32::new(0);
static TARGET_PID: AtomicU32 = AtomicU32::new(0);
static FILTERED_PID: AtomicU32 = AtomicU32::new(u32::MAX);
static SESSION_HANDLE_VAL: AtomicU64 = AtomicU64::new(0);
static FOREGROUND_PID: AtomicU32 = AtomicU32::new(0);
static PENDING_INPUT_QPC: AtomicU64 = AtomicU64::new(0);
static LAST_INPUT_CONSUMED_QPC: AtomicU64 = AtomicU64::new(0);
static RUNNING: AtomicBool = AtomicBool::new(false);
static FRAME_STATE: Mutex<FrameState> = Mutex::new(FrameState::new());
static LAST_ERROR: Mutex<Option<String>> = Mutex::new(None);

#[inline(always)]
fn query_qpc() -> u64 {
    let mut now = 0i64;
    unsafe {
        QueryPerformanceCounter(&mut now);
    }
    now.max(0) as u64
}

/// Fast lock-free check used by `WM_INPUT` before calling `GetRawInputData`.
/// Rate-limits capture to ~1 sample per 800ms (matching HUD refresh) so high-polling
/// 1000Hz–8000Hz mice never flood FrameGuardia with `GetRawInputData` syscalls during gameplay.
#[inline(always)]
pub fn wants_input_timestamp() -> bool {
    if !RUNNING.load(Ordering::Relaxed) {
        return false;
    }
    let freq = QPC_FREQ.load(Ordering::Relaxed).max(1);
    let now = query_qpc();
    let last_done = LAST_INPUT_CONSUMED_QPC.load(Ordering::Relaxed);
    if last_done > 0 && now.saturating_sub(last_done) < (freq.saturating_mul(4) / 5) {
        return false;
    }
    let pending = PENDING_INPUT_QPC.load(Ordering::Relaxed);
    if pending == 0 {
        return true;
    }
    // Allow replacing a stale pending timestamp (> 500ms old) if no frame arrived
    let stale_ticks = freq / 2;
    now.saturating_sub(pending) > stale_ticks
}

/// Called from our lightweight Raw Input sink (`WM_INPUT`) on mouse click / key press.
/// Records ONLY the first input event waiting for the next Present — ~5ns, zero allocations.
pub fn record_input_event_qpc() {
    if !RUNNING.load(Ordering::Relaxed) {
        return;
    }
    let now = query_qpc();
    if now == 0 {
        return;
    }
    let pending = PENDING_INPUT_QPC.load(Ordering::Relaxed);
    let stale_ticks = QPC_FREQ.load(Ordering::Relaxed) / 2;
    if pending == 0 || now.saturating_sub(pending) > stale_ticks {
        let _ = PENDING_INPUT_QPC.compare_exchange(
            pending,
            now,
            Ordering::Relaxed,
            Ordering::Relaxed,
        );
    }
}

pub struct FpsMonitor {
    active: bool,
    worker: Option<JoinHandle<()>>,
    last_sample: Instant,
    last_start_attempt: Option<Instant>,
    cached: FrameMetrics,
    smooth_render_ms: f32,
    smooth_input_ms: f32,
}

impl FpsMonitor {
    pub fn new() -> Self {
        let mut freq = 0i64;
        unsafe {
            QueryPerformanceFrequency(&mut freq);
            OWN_PID.store(GetCurrentProcessId(), Ordering::Relaxed);
        }
        if freq > 0 {
            QPC_FREQ.store(freq as u64, Ordering::Relaxed);
        }
        Self {
            active: false,
            worker: None,
            last_sample: Instant::now(),
            last_start_attempt: None,
            cached: FrameMetrics::default(),
            smooth_render_ms: 0.0,
            smooth_input_ms: 0.0,
        }
    }

    /// True once the ETW session is actually created and consuming.
    pub fn healthy(&self) -> bool {
        self.active && SESSION_HANDLE_VAL.load(Ordering::Relaxed) != 0
    }

    /// Returns any ETW startup/runtime error reported by the background thread (cleared on read).
    pub fn take_error(&mut self) -> Option<String> {
        LAST_ERROR.lock().ok().and_then(|mut g| g.take())
    }

    pub fn set_enabled(&mut self, should_run: bool, game_pid: Option<u32>) {
        // Refresh foreground window PID (ignoring our own process) for fallback / AlwaysOn mode
        let fg = foreground_pid();
        let own = OWN_PID.load(Ordering::Relaxed);
        if fg != 0 && fg != own {
            FOREGROUND_PID.store(fg, Ordering::Relaxed);
        }

        let target = game_pid.unwrap_or(0);
        let prev_pid = TARGET_PID.swap(target, Ordering::Relaxed);
        if prev_pid != target {
            if let Ok(mut st) = FRAME_STATE.lock() {
                st.reset_all(target);
            }
            PENDING_INPUT_QPC.store(0, Ordering::Relaxed);
            LAST_INPUT_CONSUMED_QPC.store(0, Ordering::Relaxed);
            self.smooth_render_ms = 0.0;
            self.smooth_input_ms = 0.0;
            self.cached = FrameMetrics::default();
        }
        // Reconcile kernel-level PID filter unconditionally on every tick while active so
        // any race during ETW startup (when SESSION_HANDLE_VAL was briefly 0) self-heals
        // on the next tick instead of staying pinned to a stale PID.
        let hval = SESSION_HANDLE_VAL.load(Ordering::Relaxed);
        if self.active && hval != 0 && FILTERED_PID.load(Ordering::Relaxed) != target {
            if let Err(err) = apply_etw_providers(CONTROLTRACE_HANDLE { Value: hval }, target) {
                if let Ok(mut g) = LAST_ERROR.lock() {
                    *g = Some(err);
                }
            }
        }

        // Reap worker if it exited unexpectedly (e.g., ETW session interrupted)
        if self.active && !RUNNING.load(Ordering::SeqCst) {
            if let Some(h) = self.worker.take() {
                let _ = h.join();
            }
            self.active = false;
            self.cached = FrameMetrics::default();
        }

        if should_run && !self.active {
            let can_retry = self
                .last_start_attempt
                .map(|t| t.elapsed() >= RETRY_BACKOFF)
                .unwrap_or(true);
            if can_retry {
                self.start();
            }
        } else if !should_run && self.active {
            self.stop();
        }
    }

    pub fn sample(&mut self) -> FrameMetrics {
        if !self.active {
            return FrameMetrics::default();
        }
        let now = Instant::now();
        if now.duration_since(self.last_sample) >= Duration::from_millis(250) {
            self.last_sample = now;
            let freq = QPC_FREQ.load(Ordering::Relaxed).max(1);
            if let Ok(st) = FRAME_STATE.lock() {
                let metrics = st.compute_metrics(
                    freq,
                    &mut self.smooth_render_ms,
                    &mut self.smooth_input_ms,
                );
                if metrics.fps.is_none() {
                    self.smooth_render_ms = 0.0;
                    self.smooth_input_ms = 0.0;
                }
                self.cached = metrics;
            }
        }
        self.cached
    }

    fn start(&mut self) {
        if self.active {
            return;
        }
        self.last_start_attempt = Some(Instant::now());
        stop_etw_session();
        // Best-effort cleanup of a fixed-name orphan left by a dead pre-per-PID instance.
        stop_etw_session_named(LEGACY_SESSION_NAME);
        if let Ok(mut st) = FRAME_STATE.lock() {
            st.reset_all(TARGET_PID.load(Ordering::Relaxed));
        }
        PENDING_INPUT_QPC.store(0, Ordering::Relaxed);
        RUNNING.store(true, Ordering::SeqCst);

        let handle = thread::Builder::new()
            .name("fg-etw-fps".into())
            .spawn(|| {
                if let Err(err) = run_etw_consumer() {
                    if let Ok(mut g) = LAST_ERROR.lock() {
                        *g = Some(err);
                    }
                }
                RUNNING.store(false, Ordering::SeqCst);
            })
            .ok();

        if handle.is_some() {
            self.worker = handle;
            self.active = true;
            self.last_sample = Instant::now();
        } else {
            RUNNING.store(false, Ordering::SeqCst);
        }
    }

    pub fn stop(&mut self) {
        if !self.active {
            return;
        }
        RUNNING.store(false, Ordering::SeqCst);
        SESSION_HANDLE_VAL.store(0, Ordering::Relaxed);
        FILTERED_PID.store(u32::MAX, Ordering::Relaxed);
        stop_etw_session();
        if let Some(h) = self.worker.take() {
            let _ = h.join();
        }
        self.active = false;
        self.last_start_attempt = None;
        self.cached = FrameMetrics::default();
    }
}

impl Drop for FpsMonitor {
    fn drop(&mut self) {
        self.stop();
    }
}

#[inline(always)]
fn guid_eq(a: &GUID, b: &GUID) -> bool {
    a.data1 == b.data1 && a.data2 == b.data2 && a.data3 == b.data3 && a.data4 == b.data4
}

#[inline(always)]
fn qpc_delta_to_us_with_freq(delta: u64, freq: u64) -> u32 {
    let f = freq.max(1);
    ((delta as u128).saturating_mul(1_000_000) / (f as u128)).min(u32::MAX as u128) as u32
}

fn foreground_pid() -> u32 {
    unsafe {
        let hwnd = GetForegroundWindow();
        if hwnd.is_null() {
            return 0;
        }
        let mut pid = 0u32;
        GetWindowThreadProcessId(hwnd, &mut pid);
        pid
    }
}

fn wide_of(name: &str) -> Vec<u16> {
    name.encode_utf16().chain(std::iter::once(0)).collect()
}

fn session_wide() -> Vec<u16> {
    wide_of(&session_name())
}

fn alloc_properties_buffer(name: &str) -> (Vec<u8>, usize) {
    let name_bytes = (name.len() + 1) * 2;
    let header_size = std::mem::size_of::<EVENT_TRACE_PROPERTIES>();
    let total = header_size + name_bytes + 16;
    let mut buf = vec![0u8; total];
    let props = unsafe { &mut *(buf.as_mut_ptr() as *mut EVENT_TRACE_PROPERTIES) };
    props.Wnode.BufferSize = total as u32;
    props.Wnode.Flags = WNODE_FLAG_TRACED_GUID;
    props.Wnode.ClientContext = 1; // QPC timestamps
    props.LogFileMode = EVENT_TRACE_REAL_TIME_MODE;
    props.BufferSize = 64; // 64 KB buffers; 0 min/max lets ETW size cleanly per core count
    props.MinimumBuffers = 0;
    props.MaximumBuffers = 0;
    props.FlushTimer = 1;
    props.LoggerNameOffset = header_size as u32;
    // Copy the logger name into the buffer at LoggerNameOffset (documented layout;
    // previously that offset pointed at zeroed bytes).
    for (i, u) in name.encode_utf16().chain(std::iter::once(0)).enumerate() {
        unsafe {
            *(buf.as_mut_ptr().add(header_size + i * 2) as *mut u16) = u;
        }
    }
    (buf, header_size)
}

fn stop_etw_session() {
    stop_etw_session_named(&session_name());
}

fn stop_etw_session_named(name: &str) {
    let wide = wide_of(name);
    let (mut buf, _) = alloc_properties_buffer(name);
    unsafe {
        let props = buf.as_mut_ptr() as *mut EVENT_TRACE_PROPERTIES;
        let _ = ControlTraceW(
            CONTROLTRACE_HANDLE { Value: 0 },
            wide.as_ptr(),
            props,
            EVENT_TRACE_CONTROL_STOP,
        );
    }
}

unsafe extern "system" fn etw_event_callback(record: *mut EVENT_RECORD) {
    if record.is_null() || !RUNNING.load(Ordering::Relaxed) {
        return;
    }
    let rec = unsafe { &*record };
    let pid = rec.EventHeader.ProcessId;
    if pid == 0 || pid == OWN_PID.load(Ordering::Relaxed) {
        return;
    }

    let target = TARGET_PID.load(Ordering::Relaxed);
    let fg = FOREGROUND_PID.load(Ordering::Relaxed);
    let is_target = target != 0 && pid == target;
    let is_fg = fg != 0 && pid == fg;
    if !is_target && !is_fg {
        return;
    }

    let prov = &rec.EventHeader.ProviderId;
    let eid = rec.EventHeader.EventDescriptor.Id;
    let is_dxgi = guid_eq(prov, &DXGI_PROVIDER_GUID);
    let is_d3d9 = !is_dxgi && guid_eq(prov, &D3D9_PROVIDER_GUID);
    let is_dxgkrnl = !is_dxgi && !is_d3d9 && guid_eq(prov, &DXGKRNL_PROVIDER_GUID);

    let (is_start, is_stop, is_primary, mode_hint) = if is_dxgi {
        match eid {
            DXGI_PRESENT_START => {
                let mut hint = PresentMode::Unknown;
                // DXGI Present_Start x64 payload: pSwapChain (u64) + Flags (u32) + SyncInterval (u32)
                if !rec.UserData.is_null() && rec.UserDataLength >= 12 {
                    let flags = unsafe { *(rec.UserData.add(8) as *const u32) };
                    // DXGI_PRESENT_ALLOW_TEARING (0x200) requires Flip model + direct scanout
                    if (flags & 0x0000_0200) != 0 {
                        hint = PresentMode::HardwareIndependentFlip;
                    }
                }
                (true, false, true, hint)
            }
            DXGI_PRESENT_MPO_START => (true, false, true, PresentMode::HardwareComposed),
            DXGI_PRESENT_STOP | DXGI_PRESENT_MPO_STOP => (false, true, true, PresentMode::Unknown),
            _ => return,
        }
    } else if is_d3d9 {
        match eid {
            D3D9_PRESENT_START => (true, false, true, PresentMode::Copy),
            D3D9_PRESENT_STOP => (false, true, true, PresentMode::Unknown),
            _ => return,
        }
    } else if is_dxgkrnl {
        match eid {
            DXGKRNL_PRESENT_INFO => {
                let hint = classify_dxgkrnl_present_info(rec.UserData, rec.UserDataLength);
                (true, false, false, hint)
            }
            DXGKRNL_FLIP_INFO | DXGKRNL_MMIO_FLIP_MPO | DXGKRNL_MMIO_FLIP_MPO2 => {
                (false, false, false, PresentMode::HardwareIndependentFlip)
            }
            _ => return,
        }
    } else {
        return;
    };

    let ts = rec.EventHeader.TimeStamp as u64;
    let tid = rec.EventHeader.ThreadId;
    let freq = QPC_FREQ.load(Ordering::Relaxed).max(1);

    let Ok(mut st) = FRAME_STATE.lock() else {
        return;
    };

    if is_target {
        if is_start {
            st.last_target_rx = Some(Instant::now());
            st.record_present_start(pid, tid, ts, is_primary, freq);
        } else if is_stop {
            st.record_present_stop(pid, tid, ts, freq);
        }
        st.note_present_mode(pid, mode_hint, ts, freq);
    } else if is_fg {
        // If a game profile PID is actively emitting frames, never let another foreground window
        // (e.g. clicking Discord while the game runs in windowed mode) hijack the game's FPS.
        if target != 0 {
            let in_grace = st
                .target_set_at
                .map(|t| t.elapsed() < TARGET_FALLBACK_TIMEOUT)
                .unwrap_or(false);
            let target_alive = st
                .last_target_rx
                .map(|t| t.elapsed() < TARGET_FALLBACK_TIMEOUT)
                .unwrap_or(false);
            if in_grace || target_alive {
                return;
            }
        }
        if is_start {
            st.record_present_start(pid, tid, ts, is_primary, freq);
        } else if is_stop {
            st.record_present_stop(pid, tid, ts, freq);
        }
        st.note_present_mode(pid, mode_hint, ts, freq);
    }
}

/// Safely extracts `D3DKMT_PRESENTFLAGS` from `DxgKrnl` Event 184 (`Present_Info`) payload.
fn classify_dxgkrnl_present_info(user_data: *const std::ffi::c_void, len: u16) -> PresentMode {
    // x64 Present_Info layout: hContext(8) + hSrcAllocation(8) + hDstAllocation(8) + Flags(4)
    if user_data.is_null() || len < 28 {
        return PresentMode::Unknown;
    }
    let flags = unsafe { *(user_data.add(24) as *const u32) };
    // D3DKMT_PRESENTFLAGS bitfield: bit 0 = Blt, bit 2 = Flip, bit 14 = RedirectedFlip
    if (flags & (1 << 2)) != 0 {
        PresentMode::HardwareIndependentFlip
    } else if (flags & (1 << 14)) != 0 {
        PresentMode::ComposedFlip
    } else if (flags & 1) != 0 {
        PresentMode::Copy
    } else {
        PresentMode::Unknown
    }
}

fn enable_provider_with_optional_pid(
    session: CONTROLTRACE_HANDLE,
    provider: &GUID,
    keywords: u64,
    pid: u32,
    clear_prior_filter: bool,
) -> u32 {
    unsafe {
        // When clearing or changing an existing kernel PID filter on a live session,
        // disable the provider first so Windows ETW never retains a stale dead-PID filter.
        if clear_prior_filter {
            let _ = EnableTraceEx2(
                session,
                provider,
                EVENT_CONTROL_CODE_DISABLE_PROVIDER,
                0,
                0,
                0,
                0,
                std::ptr::null(),
            );
        }
        if pid != 0 {
            let pid_val = pid;
            let mut filter = EVENT_FILTER_DESCRIPTOR {
                Ptr: (&pid_val as *const u32) as u64,
                Size: std::mem::size_of::<u32>() as u32,
                Type: EVENT_FILTER_TYPE_PID,
            };
            let params = ENABLE_TRACE_PARAMETERS {
                Version: ENABLE_TRACE_PARAMETERS_VERSION_2,
                EnableProperty: 0,
                ControlFlags: 0,
                SourceId: GUID {
                    data1: 0,
                    data2: 0,
                    data3: 0,
                    data4: [0; 8],
                },
                EnableFilterDesc: &mut filter,
                FilterDescCount: 1,
            };
            let rc = EnableTraceEx2(
                session,
                provider,
                EVENT_CONTROL_CODE_ENABLE_PROVIDER,
                TRACE_LEVEL_INFORMATION as u8,
                keywords,
                0,
                0,
                &params,
            );
            if rc == ERROR_SUCCESS {
                return ERROR_SUCCESS;
            }
        }
        // Fallback / global foreground mode (pid == 0): explicitly unfiltered
        let empty_params = ENABLE_TRACE_PARAMETERS {
            Version: ENABLE_TRACE_PARAMETERS_VERSION_2,
            EnableProperty: 0,
            ControlFlags: 0,
            SourceId: GUID {
                data1: 0,
                data2: 0,
                data3: 0,
                data4: [0; 8],
            },
            EnableFilterDesc: std::ptr::null_mut(),
            FilterDescCount: 0,
        };
        let rc = EnableTraceEx2(
            session,
            provider,
            EVENT_CONTROL_CODE_ENABLE_PROVIDER,
            TRACE_LEVEL_INFORMATION as u8,
            keywords,
            0,
            0,
            &empty_params,
        );
        if rc == ERROR_SUCCESS {
            return ERROR_SUCCESS;
        }
        EnableTraceEx2(
            session,
            provider,
            EVENT_CONTROL_CODE_ENABLE_PROVIDER,
            TRACE_LEVEL_INFORMATION as u8,
            keywords,
            0,
            0,
            std::ptr::null(),
        )
    }
}

fn apply_etw_providers(session: CONTROLTRACE_HANDLE, pid: u32) -> Result<(), String> {
    let prev = FILTERED_PID.load(Ordering::Relaxed);
    let clear_prior = prev != u32::MAX && prev != 0 && prev != pid;

    // 1. Primary: Microsoft-Windows-DXGI Events keyword (0x2) -> Present (42/43) & MPO (55/56)
    let en_dxgi = enable_provider_with_optional_pid(
        session,
        &DXGI_PROVIDER_GUID,
        DXGI_KEYWORD_EVENTS,
        pid,
        clear_prior,
    );
    if en_dxgi != ERROR_SUCCESS {
        return Err(format!("EnableTraceEx2(DXGI) failed (Win32 error {en_dxgi})"));
    }

    // 2. Best-effort: Microsoft-Windows-D3D9 Events keyword (0x2) -> Present (1/2)
    let _ = enable_provider_with_optional_pid(
        session,
        &D3D9_PROVIDER_GUID,
        D3D9_KEYWORD_EVENTS,
        pid,
        clear_prior,
    );

    // 3. Best-effort fallback & PresentMode: Microsoft-Windows-DxgKrnl Present keyword (0x0800_0000)
    // Kernel PID filtering drops all non-game DWM/browser presentation noise before reaching our thread.
    let _ = enable_provider_with_optional_pid(
        session,
        &DXGKRNL_PROVIDER_GUID,
        DXGKRNL_KEYWORD_PRESENT,
        pid,
        clear_prior,
    );

    FILTERED_PID.store(pid, Ordering::Relaxed);
    Ok(())
}

fn run_etw_consumer() -> Result<(), String> {
    // Creating a real-time ETW session requires SeSystemProfilePrivilege, which is
    // present but disabled by default even in an elevated token.
    let _ = crate::system::enable_privilege("SeSystemProfilePrivilege");
    let mut wide = session_wide();
    let (mut buf, _) = alloc_properties_buffer(&session_name());
    let mut session_handle = CONTROLTRACE_HANDLE { Value: 0 };

    unsafe {
        let props = buf.as_mut_ptr() as *mut EVENT_TRACE_PROPERTIES;
        let mut st = StartTraceW(&mut session_handle, wide.as_ptr(), props);
        if st == ERROR_ALREADY_EXISTS {
            stop_etw_session();
            let (mut retry_buf, _) = alloc_properties_buffer(&session_name());
            st = StartTraceW(
                &mut session_handle,
                wide.as_ptr(),
                retry_buf.as_mut_ptr() as *mut EVENT_TRACE_PROPERTIES,
            );
        }
        if st != ERROR_SUCCESS {
            return Err(format!("StartTraceW failed (Win32 error {st})"));
        }

        SESSION_HANDLE_VAL.store(session_handle.Value, Ordering::Relaxed);
        let init_pid = TARGET_PID.load(Ordering::Relaxed);
        if let Err(err) = apply_etw_providers(session_handle, init_pid) {
            SESSION_HANDLE_VAL.store(0, Ordering::Relaxed);
            FILTERED_PID.store(u32::MAX, Ordering::Relaxed);
            stop_etw_session();
            return Err(err);
        }

        let mut logfile: EVENT_TRACE_LOGFILEW = std::mem::zeroed();
        logfile.LoggerName = wide.as_mut_ptr();
        logfile.Anonymous1.ProcessTraceMode =
            PROCESS_TRACE_MODE_REAL_TIME | PROCESS_TRACE_MODE_EVENT_RECORD;
        logfile.Anonymous2.EventRecordCallback = Some(etw_event_callback);

        let trace_handle: PROCESSTRACE_HANDLE = OpenTraceW(&mut logfile);
        if trace_handle.Value == u64::MAX {
            SESSION_HANDLE_VAL.store(0, Ordering::Relaxed);
            FILTERED_PID.store(u32::MAX, Ordering::Relaxed);
            stop_etw_session();
            return Err("OpenTraceW failed for ETW real-time session".into());
        }

        let _ = ProcessTrace(&trace_handle, 1, std::ptr::null(), std::ptr::null());
        let _ = CloseTrace(trace_handle);
        SESSION_HANDLE_VAL.store(0, Ordering::Relaxed);
        FILTERED_PID.store(u32::MAX, Ordering::Relaxed);
        stop_etw_session();
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn computes_steady_60fps_independent_of_flush_bursts() {
        let freq: u64 = 10_000_000; // 10 MHz QPC
        let frame_ticks: u64 = freq / 60; // 16.666ms
        let mut st = FrameState::new();
        let mut ts = 100 * freq;

        for _ in 0..70 {
            st.record_present_start(4242, 100, ts, true, freq);
            st.record_present_stop(4242, 100, ts + 2_000, freq); // 0.2ms present
            ts += frame_ticks;
        }

        let mut sr = 0.0;
        let mut si = 0.0;
        let m = st.compute_metrics(freq, &mut sr, &mut si);
        let fps = m.fps.expect("fps should be Some");
        let low = m.fps_1_low.expect("1% low should be Some");
        let ft = m.frametime_ms.expect("ft should be Some");
        let rlat = m.render_latency_ms.expect("rlat should be Some");

        assert!((fps - 60.0).abs() < 0.5, "expected ~60 FPS, got {fps}");
        assert!((low - 60.0).abs() < 1.0, "expected ~60 1%L, got {low}");
        assert!((ft - 16.67).abs() < 0.2, "expected ~16.67ms, got {ft}");
        assert!(rlat > 1.0 && rlat < 15.0, "unexpected rlat {rlat}");
    }

    #[test]
    fn dxgkrnl_fallback_does_not_double_count_dxgi() {
        let freq: u64 = 10_000_000;
        let frame_ticks: u64 = freq / 120;
        let mut st = FrameState::new();
        let mut ts = 50 * freq;

        for _ in 0..130 {
            // Both DXGI (primary) and DxgKrnl (fallback) fire for the same frame
            st.record_present_start(999, 10, ts, true, freq);
            st.record_present_start(999, 10, ts + 5_000, false, freq);
            ts += frame_ticks;
        }

        let mut sr = 0.0;
        let mut si = 0.0;
        let m = st.compute_metrics(freq, &mut sr, &mut si);
        let fps = m.fps.expect("fps should be Some");
        assert!((fps - 120.0).abs() < 1.0, "expected ~120 FPS (no double-count), got {fps}");
    }

    #[test]
    fn dxgkrnl_fallback_works_alone_for_opengl_vulkan() {
        let freq: u64 = 10_000_000;
        let frame_ticks: u64 = freq / 144;
        let mut st = FrameState::new();
        let mut ts = 20 * freq;

        for _ in 0..150 {
            st.record_present_start(777, 1, ts, false, freq);
            ts += frame_ticks;
        }

        let mut sr = 0.0;
        let mut si = 0.0;
        let m = st.compute_metrics(freq, &mut sr, &mut si);
        let fps = m.fps.expect("fps should be Some");
        assert!((fps - 144.0).abs() < 1.5, "expected ~144 FPS via DxgKrnl, got {fps}");
    }

    #[test]
    fn computes_0_1_low_stutters_and_sparkline() {
        let freq: u64 = 10_000_000;
        let steady_ticks: u64 = freq / 120; // ~8.33ms
        let stutter_ticks: u64 = freq / 20; // 50ms spike
        let mut st = FrameState::new();
        let mut ts = 10 * freq;

        for i in 0..200 {
            st.record_present_start(888, 1, ts, true, freq);
            ts += if i == 100 || i == 150 {
                stutter_ticks
            } else {
                steady_ticks
            };
        }
        st.note_present_mode(888, PresentMode::HardwareIndependentFlip, ts, freq);

        let mut sr = 0.0;
        let mut si = 0.0;
        let m = st.compute_metrics(freq, &mut sr, &mut si);
        assert!(m.fps_0_1_low.unwrap() < m.fps.unwrap());
        assert_eq!(m.stutter_count, 2);
        assert_eq!(m.recent_ft_len as usize, SPARKLINE_LEN);
        assert_eq!(m.present_mode, PresentMode::HardwareIndependentFlip);
    }
}
