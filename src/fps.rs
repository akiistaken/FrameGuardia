//! Anti-cheat-safe ETW DXGI Framerate, 1% Low FPS, Frametime, Render Latency & Input-to-Frame Latency.
//! Zero DLL injection, zero game hooks. Starts only when needed and frees all resources when off.

use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::Mutex;
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};
use windows_sys::core::GUID;
use windows_sys::Win32::Foundation::ERROR_SUCCESS;
use windows_sys::Win32::System::Diagnostics::Etw::{
    CloseTrace, ControlTraceW, EnableTraceEx2, OpenTraceW, ProcessTrace, StartTraceW,
    CONTROLTRACE_HANDLE, EVENT_CONTROL_CODE_ENABLE_PROVIDER, EVENT_RECORD,
    EVENT_TRACE_CONTROL_STOP, EVENT_TRACE_LOGFILEW, EVENT_TRACE_PROPERTIES,
    EVENT_TRACE_REAL_TIME_MODE, PROCESSTRACE_HANDLE, PROCESS_TRACE_MODE_EVENT_RECORD,
    PROCESS_TRACE_MODE_REAL_TIME, TRACE_LEVEL_INFORMATION, WNODE_FLAG_TRACED_GUID,
};
use windows_sys::Win32::System::Performance::{QueryPerformanceCounter, QueryPerformanceFrequency};
use windows_sys::Win32::UI::WindowsAndMessaging::{GetForegroundWindow, GetWindowThreadProcessId};

/// Microsoft-Windows-DXGI ETW Provider GUID {CA11C036-0102-4A2D-A6AD-F03CFED5D3C9}
const DXGI_PROVIDER_GUID: GUID = GUID {
    data1: 0xCA11C036,
    data2: 0x0102,
    data3: 0x4A2D,
    data4: [0xA6, 0xAD, 0xF0, 0x3C, 0xFE, 0xD5, 0xD3, 0xC9],
};

const DXGI_PRESENT_START: u16 = 42;
const DXGI_PRESENT_STOP: u16 = 43;
const DXGI_PRESENT_MPO_START: u16 = 55;
const DXGI_PRESENT_MPO_STOP: u16 = 56;

const SESSION_NAME: &str = "FrameGuardia_DXGI_FPS";
const RING_CAP: usize = 180;

#[derive(Debug, Clone, Copy, Default)]
pub struct FrameMetrics {
    pub fps: Option<f32>,
    pub fps_1_low: Option<f32>,
    pub frametime_ms: Option<f32>,
    pub render_latency_ms: Option<f32>,
    pub input_latency_ms: Option<f32>,
}

struct FrameRing {
    ft_us: [u32; RING_CAP],
    idx: usize,
    count: usize,
}

impl FrameRing {
    const fn new() -> Self {
        Self {
            ft_us: [0; RING_CAP],
            idx: 0,
            count: 0,
        }
    }
    fn push(&mut self, us: u32) {
        self.ft_us[self.idx] = us;
        self.idx = (self.idx + 1) % RING_CAP;
        if self.count < RING_CAP {
            self.count += 1;
        }
    }
    fn clear(&mut self) {
        self.idx = 0;
        self.count = 0;
    }
}

static QPC_FREQ: AtomicU64 = AtomicU64::new(10_000_000);
static TARGET_PID: AtomicU32 = AtomicU32::new(0);
static FRAME_COUNT: AtomicU32 = AtomicU32::new(0);
static LAST_START_QPC: AtomicU64 = AtomicU64::new(0);
static LAST_FT_US: AtomicU32 = AtomicU32::new(0);
static RENDER_LAT_US: AtomicU32 = AtomicU32::new(0);
static PENDING_INPUT_QPC: AtomicU64 = AtomicU64::new(0);
static INPUT_LAT_US: AtomicU32 = AtomicU32::new(0);
static RUNNING: AtomicBool = AtomicBool::new(false);
static FRAME_RING: Mutex<FrameRing> = Mutex::new(FrameRing::new());

/// Fast lock-free check used by `WM_INPUT` before calling `GetRawInputData`.
#[inline(always)]
pub fn wants_input_timestamp() -> bool {
    RUNNING.load(Ordering::Relaxed) && PENDING_INPUT_QPC.load(Ordering::Relaxed) == 0
}

/// Called from our lightweight Raw Input sink (`WM_INPUT`) on mouse click / key press.
/// Records ONLY the first input event waiting for the next Present — ~5ns, zero allocations.
pub fn record_input_event_qpc() {
    if !wants_input_timestamp() {
        return;
    }
    let mut now = 0i64;
    unsafe {
        QueryPerformanceCounter(&mut now);
    }
    if now > 0 {
        let _ = PENDING_INPUT_QPC.compare_exchange(
            0,
            now as u64,
            Ordering::Relaxed,
            Ordering::Relaxed,
        );
    }
}

pub struct FpsMonitor {
    active: bool,
    worker: Option<JoinHandle<()>>,
    last_sample: Instant,
    cached: FrameMetrics,
    smooth_render_ms: f32,
    smooth_input_ms: f32,
}

impl FpsMonitor {
    pub fn new() -> Self {
        let mut freq = 0i64;
        unsafe {
            QueryPerformanceFrequency(&mut freq);
        }
        if freq > 0 {
            QPC_FREQ.store(freq as u64, Ordering::Relaxed);
        }
        Self {
            active: false,
            worker: None,
            last_sample: Instant::now(),
            cached: FrameMetrics::default(),
            smooth_render_ms: 0.0,
            smooth_input_ms: 0.0,
        }
    }

    pub fn set_enabled(&mut self, should_run: bool, game_pid: Option<u32>) {
        let target = game_pid.unwrap_or_else(foreground_pid);
        let prev_pid = TARGET_PID.swap(target, Ordering::Relaxed);
        if prev_pid != target {
            if let Ok(mut ring) = FRAME_RING.lock() {
                ring.clear();
            }
            LAST_START_QPC.store(0, Ordering::Relaxed);
            RENDER_LAT_US.store(0, Ordering::Relaxed);
            INPUT_LAT_US.store(0, Ordering::Relaxed);
            PENDING_INPUT_QPC.store(0, Ordering::Relaxed);
            self.smooth_render_ms = 0.0;
            self.smooth_input_ms = 0.0;
        }

        if should_run && !self.active {
            self.start();
        } else if !should_run && self.active {
            self.stop();
        }
    }

    pub fn sample(&mut self) -> FrameMetrics {
        if !self.active {
            return FrameMetrics::default();
        }
        let now = Instant::now();
        let dt = now.duration_since(self.last_sample).as_secs_f32();
        if dt >= 0.45 {
            let frames = FRAME_COUNT.swap(0, Ordering::Relaxed);
            self.last_sample = now;

            if frames > 0 {
                let fps = (frames as f32 / dt).clamp(1.0, 999.0);
                let ft_us = LAST_FT_US.load(Ordering::Relaxed);
                let ft_ms = if ft_us > 100 && ft_us < 500_000 {
                    ft_us as f32 / 1000.0
                } else {
                    1000.0 / fps
                };

                // Compute 1% Low FPS (99th percentile frametime from ring buffer)
                let fps_1_low = if let Ok(ring) = FRAME_RING.lock() {
                    if ring.count >= 8 {
                        let mut sorted = [0u32; RING_CAP];
                        let n = ring.count;
                        sorted[..n].copy_from_slice(&ring.ft_us[..n]);
                        sorted[..n].sort_unstable();
                        let idx99 = ((n as f32 * 0.99).floor() as usize).min(n - 1);
                        let p99_us = sorted[idx99].max(500);
                        Some((1_000_000.0 / p99_us as f32).min(fps).clamp(1.0, 999.0))
                    } else {
                        Some(fps)
                    }
                } else {
                    None
                };

                // Render Latency (smoothed Present_Start -> Present_Stop + queue estimate)
                let raw_render_us = RENDER_LAT_US.load(Ordering::Relaxed);
                let render_ms = if raw_render_us > 0 && raw_render_us < 250_000 {
                    let cur = raw_render_us as f32 / 1000.0;
                    // Include present duration + half-frame pacing queue
                    let est = (cur + ft_ms * 0.5).clamp(0.5, 200.0);
                    if self.smooth_render_ms <= 0.01 {
                        self.smooth_render_ms = est;
                    } else {
                        self.smooth_render_ms = self.smooth_render_ms * 0.7 + est * 0.3;
                    }
                    Some(self.smooth_render_ms)
                } else {
                    // Fallback queue estimate: ~1 frame render pipeline
                    let est = ft_ms.clamp(0.8, 200.0);
                    if self.smooth_render_ms <= 0.01 {
                        self.smooth_render_ms = est;
                    } else {
                        self.smooth_render_ms = self.smooth_render_ms * 0.7 + est * 0.3;
                    }
                    Some(self.smooth_render_ms)
                };

                // Input-to-Frame Latency (Raw Input QPC -> next DXGI Present QPC)
                let raw_in_us = INPUT_LAT_US.load(Ordering::Relaxed);
                let input_ms = if raw_in_us > 100 && raw_in_us < 250_000 {
                    let cur = raw_in_us as f32 / 1000.0;
                    if self.smooth_input_ms <= 0.01 {
                        self.smooth_input_ms = cur;
                    } else {
                        self.smooth_input_ms = self.smooth_input_ms * 0.65 + cur * 0.35;
                    }
                    Some(self.smooth_input_ms)
                } else if self.smooth_input_ms > 0.01 {
                    Some(self.smooth_input_ms)
                } else {
                    None
                };

                self.cached = FrameMetrics {
                    fps: Some(fps),
                    fps_1_low,
                    frametime_ms: Some(ft_ms),
                    render_latency_ms: render_ms,
                    input_latency_ms: input_ms,
                };
            } else {
                self.cached = FrameMetrics::default();
            }
        }
        self.cached
    }

    fn start(&mut self) {
        if self.active {
            return;
        }
        stop_etw_session();
        FRAME_COUNT.store(0, Ordering::Relaxed);
        LAST_START_QPC.store(0, Ordering::Relaxed);
        LAST_FT_US.store(0, Ordering::Relaxed);
        RENDER_LAT_US.store(0, Ordering::Relaxed);
        PENDING_INPUT_QPC.store(0, Ordering::Relaxed);
        INPUT_LAT_US.store(0, Ordering::Relaxed);
        if let Ok(mut ring) = FRAME_RING.lock() {
            ring.clear();
        }
        RUNNING.store(true, Ordering::SeqCst);

        let handle = thread::Builder::new()
            .name("fg-etw-fps".into())
            .spawn(|| {
                run_etw_consumer();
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
        stop_etw_session();
        if let Some(h) = self.worker.take() {
            let _ = h.join();
        }
        self.active = false;
        self.cached = FrameMetrics::default();
    }
}

impl Drop for FpsMonitor {
    fn drop(&mut self) {
        self.stop();
    }
}

#[inline(always)]
fn qpc_delta_to_us(delta: u64) -> u32 {
    let freq = QPC_FREQ.load(Ordering::Relaxed).max(1);
    ((delta.saturating_mul(1_000_000)) / freq).min(u32::MAX as u64) as u32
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

fn session_wide() -> Vec<u16> {
    SESSION_NAME.encode_utf16().chain(std::iter::once(0)).collect()
}

fn alloc_properties_buffer() -> (Vec<u8>, usize) {
    let name_bytes = (SESSION_NAME.len() + 1) * 2;
    let header_size = std::mem::size_of::<EVENT_TRACE_PROPERTIES>();
    let total = header_size + name_bytes + 16;
    let mut buf = vec![0u8; total];
    let props = unsafe { &mut *(buf.as_mut_ptr() as *mut EVENT_TRACE_PROPERTIES) };
    props.Wnode.BufferSize = total as u32;
    props.Wnode.Flags = WNODE_FLAG_TRACED_GUID;
    props.Wnode.ClientContext = 1; // QPC timestamps
    props.LogFileMode = EVENT_TRACE_REAL_TIME_MODE;
    props.BufferSize = 16;
    props.MinimumBuffers = 2;
    props.MaximumBuffers = 4;
    props.FlushTimer = 1;
    props.LoggerNameOffset = header_size as u32;
    (buf, header_size)
}

fn stop_etw_session() {
    let wide = session_wide();
    let (mut buf, _) = alloc_properties_buffer();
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
    let target = TARGET_PID.load(Ordering::Relaxed);
    if target == 0 || rec.EventHeader.ProcessId != target {
        return;
    }
    let eid = rec.EventHeader.EventDescriptor.Id;
    let ts = rec.EventHeader.TimeStamp as u64;

    if eid == DXGI_PRESENT_START || eid == DXGI_PRESENT_MPO_START {
        let prev = LAST_START_QPC.swap(ts, Ordering::Relaxed);
        if prev > 0 && ts > prev {
            let dt_us = qpc_delta_to_us(ts - prev);
            if dt_us > 200 && dt_us < 500_000 {
                LAST_FT_US.store(dt_us, Ordering::Relaxed);
                if let Ok(mut ring) = FRAME_RING.try_lock() {
                    ring.push(dt_us);
                }
            }
        }
        // Correlate pending Raw Input event -> this Present (Input-to-Frame Latency)
        let in_qpc = PENDING_INPUT_QPC.swap(0, Ordering::Relaxed);
        if in_qpc > 0 && ts > in_qpc {
            let in_us = qpc_delta_to_us(ts - in_qpc);
            if in_us > 100 && in_us < 250_000 {
                INPUT_LAT_US.store(in_us, Ordering::Relaxed);
            }
        }
        FRAME_COUNT.fetch_add(1, Ordering::Relaxed);
    } else if eid == DXGI_PRESENT_STOP || eid == DXGI_PRESENT_MPO_STOP {
        let start = LAST_START_QPC.load(Ordering::Relaxed);
        if start > 0 && ts > start {
            let r_us = qpc_delta_to_us(ts - start);
            if r_us > 50 && r_us < 200_000 {
                RENDER_LAT_US.store(r_us, Ordering::Relaxed);
            }
        }
    }
}

fn run_etw_consumer() {
    let mut wide = session_wide();
    let (mut buf, _) = alloc_properties_buffer();
    let mut session_handle = CONTROLTRACE_HANDLE { Value: 0 };

    unsafe {
        let props = buf.as_mut_ptr() as *mut EVENT_TRACE_PROPERTIES;
        let st = StartTraceW(&mut session_handle, wide.as_ptr(), props);
        if st != ERROR_SUCCESS {
            return;
        }

        let en = EnableTraceEx2(
            session_handle,
            &DXGI_PROVIDER_GUID,
            EVENT_CONTROL_CODE_ENABLE_PROVIDER,
            TRACE_LEVEL_INFORMATION as u8,
            0x1,
            0,
            0,
            std::ptr::null(),
        );
        if en != ERROR_SUCCESS {
            stop_etw_session();
            return;
        }

        let mut logfile: EVENT_TRACE_LOGFILEW = std::mem::zeroed();
        logfile.LoggerName = wide.as_mut_ptr();
        logfile.Anonymous1.ProcessTraceMode =
            PROCESS_TRACE_MODE_REAL_TIME | PROCESS_TRACE_MODE_EVENT_RECORD;
        logfile.Anonymous2.EventRecordCallback = Some(etw_event_callback);

        let trace_handle: PROCESSTRACE_HANDLE = OpenTraceW(&mut logfile);
        if trace_handle.Value == u64::MAX {
            stop_etw_session();
            return;
        }

        let _ = ProcessTrace(&trace_handle, 1, std::ptr::null(), std::ptr::null());
        let _ = CloseTrace(trace_handle);
        stop_etw_session();
    }
    let _ = Duration::from_millis(1);
}
