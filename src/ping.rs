//! Ultra-light optional ICMP Network Ping monitor via dynamic `iphlpapi.dll` (`IcmpSendEcho`).
//! Starts only when the user enables Network Ping in the overlay; stops completely when disabled.

use libloading::{Library, Symbol};
use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::Arc;
use std::thread::{self, JoinHandle};
use std::time::Duration;

type FnIcmpCreateFile = unsafe extern "system" fn() -> *mut c_void;
type FnIcmpCloseHandle = unsafe extern "system" fn(*mut c_void) -> i32;
type FnIcmpSendEcho = unsafe extern "system" fn(
    *mut c_void, // IcmpHandle
    u32,         // DestinationAddress (IPv4 network byte order)
    *const u8,   // RequestData
    u16,         // RequestSize
    *const c_void,
    *mut u8,     // ReplyBuffer
    u32,         // ReplySize
    u32,         // Timeout ms
) -> u32;

#[repr(C)]
struct IcmpEchoReplyHead {
    address: u32,
    status: u32,
    round_trip_time: u32,
    data_size: u16,
    reserved: u16,
    data: *mut c_void,
    options_ttl: u8,
    options_tos: u8,
    options_flags: u8,
    options_size: u8,
    options_data: *mut u8,
}

const INVALID_PING: u32 = u32::MAX;

pub struct PingMonitor {
    running: Arc<AtomicBool>,
    latest_ms: Arc<AtomicU32>,
    target_ip: Arc<AtomicU32>,
    worker: Option<JoinHandle<()>>,
}

impl PingMonitor {
    pub fn new() -> Self {
        Self {
            running: Arc::new(AtomicBool::new(false)),
            latest_ms: Arc::new(AtomicU32::new(INVALID_PING)),
            target_ip: Arc::new(AtomicU32::new(parse_ipv4_nbo("1.1.1.1").unwrap_or(0x01010101))),
            worker: None,
        }
    }

    pub fn set_enabled(&mut self, should_run: bool, host: &str) {
        if let Some(ip) = parse_ipv4_nbo(host) {
            self.target_ip.store(ip, Ordering::Relaxed);
        }
        if should_run && self.worker.is_none() {
            self.running.store(true, Ordering::SeqCst);
            self.latest_ms.store(INVALID_PING, Ordering::Relaxed);
            let run = Arc::clone(&self.running);
            let out = Arc::clone(&self.latest_ms);
            let ip_atom = Arc::clone(&self.target_ip);
            self.worker = thread::Builder::new()
                .name("fg-ping".into())
                .spawn(move || ping_loop(run, out, ip_atom))
                .ok();
        } else if !should_run && self.worker.is_some() {
            self.stop();
        }
    }

    pub fn current_ms(&self) -> Option<u32> {
        let v = self.latest_ms.load(Ordering::Relaxed);
        if v == INVALID_PING {
            None
        } else {
            Some(v)
        }
    }

    pub fn stop(&mut self) {
        self.running.store(false, Ordering::SeqCst);
        if let Some(h) = self.worker.take() {
            let _ = h.join();
        }
        self.latest_ms.store(INVALID_PING, Ordering::Relaxed);
    }
}

impl Drop for PingMonitor {
    fn drop(&mut self) {
        self.stop();
    }
}

fn parse_ipv4_nbo(s: &str) -> Option<u32> {
    let mut parts = s.trim().split('.');
    let a: u8 = parts.next()?.parse().ok()?;
    let b: u8 = parts.next()?.parse().ok()?;
    let c: u8 = parts.next()?.parse().ok()?;
    let d: u8 = parts.next()?.parse().ok()?;
    if parts.next().is_some() {
        return None;
    }
    // Windows IPAddr is network byte order stored in little-endian u32
    Some((a as u32) | ((b as u32) << 8) | ((c as u32) << 16) | ((d as u32) << 24))
}

fn ping_loop(running: Arc<AtomicBool>, out_ms: Arc<AtomicU32>, target_ip: Arc<AtomicU32>) {
    let Ok(lib) = (unsafe { Library::new("iphlpapi.dll") }) else {
        return;
    };
    let (create_fn, close_fn, send_fn) = unsafe {
        let c: Option<Symbol<FnIcmpCreateFile>> = lib.get(b"IcmpCreateFile\0").ok();
        let cl: Option<Symbol<FnIcmpCloseHandle>> = lib.get(b"IcmpCloseHandle\0").ok();
        let s: Option<Symbol<FnIcmpSendEcho>> = lib.get(b"IcmpSendEcho\0").ok();
        match (c, cl, s) {
            (Some(c), Some(cl), Some(s)) => (*c, *cl, *s),
            _ => return,
        }
    };

    let handle = unsafe { create_fn() };
    if handle.is_null() || handle as isize == -1 {
        return;
    }

    let payload = b"FG_PING!";
    let mut reply_buf = [0u8; 128];

    while running.load(Ordering::Relaxed) {
        let dest = target_ip.load(Ordering::Relaxed);
        let cnt = unsafe {
            send_fn(
                handle,
                dest,
                payload.as_ptr(),
                payload.len() as u16,
                std::ptr::null(),
                reply_buf.as_mut_ptr(),
                reply_buf.len() as u32,
                900,
            )
        };
        if cnt > 0 {
            let head = unsafe { &*(reply_buf.as_ptr() as *const IcmpEchoReplyHead) };
            if head.status == 0 {
                out_ms.store(head.round_trip_time.min(999), Ordering::Relaxed);
            } else {
                out_ms.store(INVALID_PING, Ordering::Relaxed);
            }
        } else {
            out_ms.store(INVALID_PING, Ordering::Relaxed);
        }

        // Sleep 2s in 250ms chunks so shutdown is responsive
        for _ in 0..8 {
            if !running.load(Ordering::Relaxed) {
                break;
            }
            thread::sleep(Duration::from_millis(250));
        }
    }

    unsafe {
        close_fn(handle);
    }
}
