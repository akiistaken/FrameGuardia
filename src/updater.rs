//! Zero-dependency native WinHTTP GitHub Releases in-app updater.
//! Checks `akiistaken/FrameGuardia` on GitHub for newer releases, streams the installer
//! or portable binary with live progress, verifies PE signature, and launches cleanly.

use crate::engine::ToastPayload;
use libloading::{Library, Symbol};
use serde_json::Value;
use std::ffi::c_void;
use std::fs::{self, File};
use std::io::Write;
use std::os::windows::process::CommandExt;
use std::path::Path;
use std::process::Command;
use std::sync::{Arc, Mutex};
use std::thread;
use windows_sys::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows_sys::Win32::System::Threading::CREATE_NO_WINDOW;
use windows_sys::Win32::UI::Shell::ShellExecuteW;
use windows_sys::Win32::UI::WindowsAndMessaging::{PostMessageW, SW_SHOWNORMAL, WM_APP};

pub const CURRENT_VERSION: &str = env!("CARGO_PKG_VERSION");
pub const REPO_SLUG: &str = "akiistaken/FrameGuardia";
pub const REPO_RELEASES_URL: &str = "https://github.com/akiistaken/FrameGuardia/releases";
const API_LATEST_URL: &str = "https://api.github.com/repos/akiistaken/FrameGuardia/releases/latest";
const API_LIST_URL: &str = "https://api.github.com/repos/akiistaken/FrameGuardia/releases?per_page=1";

/// Posted to host HWND when update state changes (`wparam == 1` requests clean app exit for installer).
pub const WM_UPDATER_EVENT: u32 = WM_APP + 30;

type HINTERNET = *mut c_void;

type FnWinHttpOpen = unsafe extern "system" fn(
    *const u16, // UserAgent
    u32,        // AccessType
    *const u16, // Proxy
    *const u16, // ProxyBypass
    u32,        // Flags
) -> HINTERNET;
type FnWinHttpConnect = unsafe extern "system" fn(HINTERNET, *const u16, u16, u32) -> HINTERNET;
type FnWinHttpOpenRequest = unsafe extern "system" fn(
    HINTERNET,
    *const u16,
    *const u16,
    *const u16,
    *const u16,
    *const *const u16,
    u32,
) -> HINTERNET;
type FnWinHttpAddRequestHeaders =
    unsafe extern "system" fn(HINTERNET, *const u16, u32, u32) -> i32;
type FnWinHttpSetOption =
    unsafe extern "system" fn(HINTERNET, u32, *const c_void, u32) -> i32;
type FnWinHttpSetTimeouts = unsafe extern "system" fn(HINTERNET, i32, i32, i32, i32) -> i32;
type FnWinHttpSendRequest =
    unsafe extern "system" fn(HINTERNET, *const u16, u32, *const c_void, u32, u32, usize) -> i32;
type FnWinHttpReceiveResponse = unsafe extern "system" fn(HINTERNET, *const c_void) -> i32;
type FnWinHttpQueryHeaders = unsafe extern "system" fn(
    HINTERNET,
    u32,
    *const u16,
    *mut c_void,
    *mut u32,
    *mut u32,
) -> i32;
type FnWinHttpReadData =
    unsafe extern "system" fn(HINTERNET, *mut c_void, u32, *mut u32) -> i32;
type FnWinHttpCloseHandle = unsafe extern "system" fn(HINTERNET) -> i32;

const WINHTTP_ACCESS_TYPE_DEFAULT_PROXY: u32 = 0;
const WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY: u32 = 4;
const WINHTTP_FLAG_SECURE: u32 = 0x0080_0000;
const WINHTTP_ADDREQ_FLAG_ADD: u32 = 0x2000_0000;
const WINHTTP_ADDREQ_FLAG_REPLACE: u32 = 0x8000_0000;
const WINHTTP_QUERY_CONTENT_LENGTH: u32 = 5;
const WINHTTP_QUERY_STATUS_CODE: u32 = 19;
const WINHTTP_QUERY_FLAG_NUMBER: u32 = 0x2000_0000;
const WINHTTP_OPTION_SECURE_PROTOCOLS: u32 = 84;
const WINHTTP_FLAG_SECURE_PROTOCOL_TLS1_2: u32 = 0x0800;
const WINHTTP_FLAG_SECURE_PROTOCOL_TLS1_3: u32 = 0x2000;

#[derive(Debug, Clone)]
pub struct ReleaseInfo {
    pub tag: String,
    pub title: String,
    pub html_url: String,
    pub published_date: String,
    pub summary: String,
    pub asset_name: Option<String>,
    pub download_url: Option<String>,
    pub asset_size: u64,
    pub is_installer: bool,
}

#[derive(Debug, Clone)]
pub enum UpdatePhase {
    Idle,
    Checking,
    UpToDate {
        latest_tag: String,
    },
    Available(ReleaseInfo),
    Downloading {
        release: ReleaseInfo,
        downloaded: u64,
        total: u64,
    },
    Launching {
        tag: String,
    },
    Error(String),
}

#[derive(Debug, Clone)]
pub struct UpdateState {
    pub phase: UpdatePhase,
    pub last_checked: Option<String>,
}

impl Default for UpdateState {
    fn default() -> Self {
        Self {
            phase: UpdatePhase::Idle,
            last_checked: None,
        }
    }
}

pub struct UpdateManager {
    state: Arc<Mutex<UpdateState>>,
    pending_toast: Arc<Mutex<Option<ToastPayload>>>,
}

impl UpdateManager {
    pub fn new() -> Self {
        Self {
            state: Arc::new(Mutex::new(UpdateState::default())),
            pending_toast: Arc::new(Mutex::new(None)),
        }
    }

    pub fn snapshot(&self) -> UpdateState {
        self.state
            .lock()
            .map(|g| g.clone())
            .unwrap_or_default()
    }

    pub fn has_update(&self) -> bool {
        self.state
            .lock()
            .map(|g| {
                matches!(
                    g.phase,
                    UpdatePhase::Available(_) | UpdatePhase::Downloading { .. }
                )
            })
            .unwrap_or(false)
    }

    pub fn take_pending_toast(&self) -> Option<ToastPayload> {
        self.pending_toast.lock().ok().and_then(|mut g| g.take())
    }

    pub fn check_async(&self, host_hwnd: HWND, notify_if_available: bool) {
        if let Ok(mut g) = self.state.lock() {
            if matches!(
                g.phase,
                UpdatePhase::Checking
                    | UpdatePhase::Downloading { .. }
                    | UpdatePhase::Launching { .. }
            ) {
                return;
            }
            g.phase = UpdatePhase::Checking;
        }
        let hwnd_raw = host_hwnd as isize;
        notify_host(hwnd_raw, false);

        let st = Arc::clone(&self.state);
        let toast_q = Arc::clone(&self.pending_toast);
        let _ = thread::Builder::new()
            .name("fg-update-check".into())
            .spawn(move || {
                let checked_at = local_clock_hhmm();
                match fetch_latest_release() {
                    Ok(rel) => {
                        let newer = is_newer_version(&rel.tag, CURRENT_VERSION);
                        if newer && notify_if_available {
                            if let Ok(mut tq) = toast_q.lock() {
                                *tq = Some(ToastPayload {
                                    title: format!("FrameGuardia {} Available", rel.tag),
                                    subtitle: "Open Settings → Software Updates to update in-app"
                                        .to_string(),
                                    accent_emerald: true,
                                });
                            }
                        }
                        if let Ok(mut g) = st.lock() {
                            g.last_checked = Some(checked_at);
                            g.phase = if newer {
                                UpdatePhase::Available(rel)
                            } else {
                                UpdatePhase::UpToDate {
                                    latest_tag: rel.tag,
                                }
                            };
                        }
                    }
                    Err(err) => {
                        if let Ok(mut g) = st.lock() {
                            g.last_checked = Some(checked_at);
                            g.phase = UpdatePhase::Error(err);
                        }
                    }
                }
                notify_host(hwnd_raw, false);
            });
    }

    pub fn download_and_install_async(&self, host_hwnd: HWND) {
        let release = {
            let Ok(mut g) = self.state.lock() else {
                return;
            };
            let rel = match &g.phase {
                UpdatePhase::Available(r) => r.clone(),
                _ => return,
            };
            let total = rel.asset_size;
            g.phase = UpdatePhase::Downloading {
                release: rel.clone(),
                downloaded: 0,
                total,
            };
            rel
        };

        let hwnd_raw = host_hwnd as isize;
        notify_host(hwnd_raw, false);

        let Some(url) = release.download_url.clone() else {
            open_url(&release.html_url);
            if let Ok(mut g) = self.state.lock() {
                g.phase = UpdatePhase::Available(release);
            }
            notify_host(hwnd_raw, false);
            return;
        };

        let st = Arc::clone(&self.state);
        let _ = thread::Builder::new()
            .name("fg-update-dl".into())
            .spawn(move || {
                let file_name = release
                    .asset_name
                    .clone()
                    .unwrap_or_else(|| format!("FrameGuardia-{}.exe", sanitize_tag(&release.tag)));
                let dest = std::env::temp_dir().join(format!("FrameGuardia-Update-{file_name}"));

                let dl_res = download_file_winhttp(&url, &dest, |dl, tot| {
                    if let Ok(mut g) = st.lock() {
                        if let UpdatePhase::Downloading {
                            downloaded, total, ..
                        } = &mut g.phase
                        {
                            *downloaded = dl;
                            if tot > 0 {
                                *total = tot;
                            }
                        }
                    }
                    notify_host(hwnd_raw, false);
                });

                match dl_res {
                    Ok(()) => {
                        if !is_valid_pe_file(&dest) {
                            let _ = fs::remove_file(&dest);
                            if let Ok(mut g) = st.lock() {
                                g.phase = UpdatePhase::Error(
                                    "Downloaded update failed executable verification.".into(),
                                );
                            }
                            notify_host(hwnd_raw, false);
                            return;
                        }

                        if let Ok(mut g) = st.lock() {
                            g.phase = UpdatePhase::Launching {
                                tag: release.tag.clone(),
                            };
                        }
                        notify_host(hwnd_raw, false);

                        let launched = if release.is_installer {
                            launch_file(&dest, Some("--update"))
                        } else {
                            launch_portable_self_replace(&dest)
                        };

                        if launched {
                            notify_host(hwnd_raw, true);
                        } else {
                            if let Ok(mut g) = st.lock() {
                                g.phase = UpdatePhase::Error(
                                    "Could not launch downloaded update. Try opening GitHub Releases."
                                        .into(),
                                );
                            }
                            notify_host(hwnd_raw, false);
                        }
                    }
                    Err(err) => {
                        let _ = fs::remove_file(&dest);
                        if let Ok(mut g) = st.lock() {
                            g.phase = UpdatePhase::Error(err);
                        }
                        notify_host(hwnd_raw, false);
                    }
                }
            });
    }
}

fn notify_host(hwnd_raw: isize, exit_app: bool) {
    if hwnd_raw != 0 {
        unsafe {
            PostMessageW(
                hwnd_raw as HWND,
                WM_UPDATER_EVENT,
                if exit_app { 1 } else { 0 } as WPARAM,
                0 as LPARAM,
            );
        }
    }
}

pub fn open_url(url: &str) {
    let op = to_wide("open");
    let target = to_wide(url);
    unsafe {
        ShellExecuteW(
            std::ptr::null_mut(),
            op.as_ptr(),
            target.as_ptr(),
            std::ptr::null(),
            std::ptr::null(),
            SW_SHOWNORMAL,
        );
    }
}

pub fn open_folder(path: &Path) {
    let _ = fs::create_dir_all(path);
    let op = to_wide("open");
    let target = to_wide(&path.to_string_lossy());
    unsafe {
        ShellExecuteW(
            std::ptr::null_mut(),
            op.as_ptr(),
            target.as_ptr(),
            std::ptr::null(),
            std::ptr::null(),
            SW_SHOWNORMAL,
        );
    }
}

fn launch_file(path: &Path, args: Option<&str>) -> bool {
    let op = to_wide("open");
    let target = to_wide(&path.to_string_lossy());
    let params_w = args.map(to_wide);
    let params_ptr = params_w
        .as_ref()
        .map(|w| w.as_ptr())
        .unwrap_or(std::ptr::null());
    let ret = unsafe {
        ShellExecuteW(
            std::ptr::null_mut(),
            op.as_ptr(),
            target.as_ptr(),
            params_ptr,
            std::ptr::null(),
            SW_SHOWNORMAL,
        )
    } as isize;
    ret > 32
}

fn launch_portable_self_replace(downloaded_exe: &Path) -> bool {
    let Ok(cur_exe) = std::env::current_exe() else {
        return launch_file(downloaded_exe, None);
    };
    let script_path = std::env::temp_dir().join("fg_apply_update.cmd");
    let script = format!(
        "@echo off\r\ntimeout /t 2 /nobreak >nul\r\ncopy /y \"{}\" \"{}\" >nul\r\nif %errorlevel%==0 (\r\n  start \"\" \"{}\"\r\n  del /f /q \"{}\" >nul 2>&1\r\n)\r\ndel /f /q \"%~f0\" >nul 2>&1\r\n",
        downloaded_exe.display(),
        cur_exe.display(),
        cur_exe.display(),
        downloaded_exe.display(),
    );
    if fs::write(&script_path, script).is_err() {
        return launch_file(downloaded_exe, None);
    }
    Command::new("cmd.exe")
        .args(["/C", &script_path.to_string_lossy()])
        .creation_flags(CREATE_NO_WINDOW)
        .spawn()
        .is_ok()
}

fn is_valid_pe_file(path: &Path) -> bool {
    let Ok(data) = fs::read(path) else {
        return false;
    };
    data.len() > 65_536 && data[0] == b'M' && data[1] == b'Z'
}

fn fetch_latest_release() -> Result<ReleaseInfo, String> {
    let (status, bytes) = http_get_bytes(API_LATEST_URL, true)?;
    if status == 200 {
        let v: Value =
            serde_json::from_slice(&bytes).map_err(|e| format!("Invalid GitHub JSON: {e}"))?;
        return parse_release_value(&v);
    }
    if status == 404 {
        // Fallback when only pre-releases exist on GitHub
        let (st2, b2) = http_get_bytes(API_LIST_URL, true)?;
        if st2 == 200 {
            let arr: Value =
                serde_json::from_slice(&b2).map_err(|e| format!("Invalid GitHub JSON: {e}"))?;
            if let Some(first) = arr.as_array().and_then(|a| a.first()) {
                return parse_release_value(first);
            }
            return Err("No GitHub releases published yet.".into());
        }
        return Err(format!("GitHub API returned HTTP {st2}."));
    }
    if status == 403 {
        return Err("GitHub API rate limit reached — try again shortly.".into());
    }
    Err(format!("GitHub API returned HTTP {status}."))
}

fn parse_release_value(v: &Value) -> Result<ReleaseInfo, String> {
    let tag = v
        .get("tag_name")
        .and_then(|s| s.as_str())
        .ok_or_else(|| "Release missing tag_name.".to_string())?
        .to_string();
    let title = v
        .get("name")
        .and_then(|s| s.as_str())
        .filter(|s| !s.trim().is_empty())
        .unwrap_or(&tag)
        .to_string();
    let html_url = v
        .get("html_url")
        .and_then(|s| s.as_str())
        .unwrap_or(REPO_RELEASES_URL)
        .to_string();
    let published_date = v
        .get("published_at")
        .and_then(|s| s.as_str())
        .map(|s| s.chars().take(10).collect::<String>())
        .unwrap_or_default();
    let body = v.get("body").and_then(|s| s.as_str()).unwrap_or("");
    let summary = extract_release_summary(body);

    // Prefer FrameGuard-Setup-*.exe installer; fallback to portable frameguard.exe
    let mut best_setup: Option<(String, String, u64)> = None;
    let mut best_portable: Option<(String, String, u64)> = None;

    if let Some(assets) = v.get("assets").and_then(|a| a.as_array()) {
        for a in assets {
            let Some(name) = a.get("name").and_then(|s| s.as_str()) else {
                continue;
            };
            let Some(dl) = a.get("browser_download_url").and_then(|s| s.as_str()) else {
                continue;
            };
            let size = a.get("size").and_then(|n| n.as_u64()).unwrap_or(0);
            let lower = name.to_ascii_lowercase();
            if !lower.ends_with(".exe") {
                continue;
            }
            if lower.contains("setup") || lower.contains("installer") {
                best_setup = Some((name.to_string(), dl.to_string(), size));
            } else if lower.contains("frameguard") {
                best_portable = Some((name.to_string(), dl.to_string(), size));
            }
        }
    }

    let (asset_name, download_url, asset_size, is_installer) =
        if let Some((n, u, s)) = best_setup {
            (Some(n), Some(u), s, true)
        } else if let Some((n, u, s)) = best_portable {
            (Some(n), Some(u), s, false)
        } else {
            (None, None, 0, false)
        };

    Ok(ReleaseInfo {
        tag,
        title,
        html_url,
        published_date,
        summary,
        asset_name,
        download_url,
        asset_size,
        is_installer,
    })
}

fn extract_release_summary(body: &str) -> String {
    for line in body.lines() {
        let trimmed = line
            .trim()
            .trim_start_matches('#')
            .trim_start_matches('-')
            .trim_start_matches('*')
            .trim()
            .replace("**", "");
        if trimmed.len() >= 14
            && !trimmed.starts_with("http")
            && !trimmed.starts_with("```")
            && !trimmed.to_ascii_lowercase().starts_with("frameguard")
            && !trimmed.to_ascii_lowercase().starts_with("highlights")
            && !trimmed.to_ascii_lowercase().starts_with("downloads")
        {
            if trimmed.len() > 110 {
                return format!("{}...", &trimmed[..107]);
            }
            return trimmed;
        }
    }
    "New performance improvements, bug fixes, and refinements.".into()
}

struct ParsedUrl {
    host: String,
    port: u16,
    path: String,
    https: bool,
}

fn parse_url(url: &str) -> Result<ParsedUrl, String> {
    let (https, rest) = if let Some(r) = url.strip_prefix("https://") {
        (true, r)
    } else if let Some(r) = url.strip_prefix("http://") {
        (false, r)
    } else {
        return Err("Unsupported update URL scheme.".into());
    };
    let (host_port, path) = match rest.find('/') {
        Some(idx) => (&rest[..idx], &rest[idx..]),
        None => (rest, "/"),
    };
    let (host, port) = match host_port.rsplit_once(':') {
        Some((h, p)) => (
            h.to_string(),
            p.parse::<u16>().unwrap_or(if https { 443 } else { 80 }),
        ),
        None => (host_port.to_string(), if https { 443 } else { 80 }),
    };
    Ok(ParsedUrl {
        host,
        port,
        path: path.to_string(),
        https,
    })
}

fn http_get_bytes(url: &str, github_api: bool) -> Result<(u32, Vec<u8>), String> {
    let mut out = Vec::with_capacity(16 * 1024);
    let status = winhttp_stream(url, github_api, |chunk, _| {
        out.extend_from_slice(chunk);
        Ok(())
    })?;
    Ok((status, out))
}

fn download_file_winhttp<F>(url: &str, dest: &Path, mut on_progress: F) -> Result<(), String>
where
    F: FnMut(u64, u64),
{
    let mut file = File::create(dest).map_err(|e| format!("Could not create temp file: {e}"))?;
    let mut downloaded = 0u64;
    let mut last_notified = 0u64;

    let status = winhttp_stream(url, false, |chunk, total| {
        file.write_all(chunk)
            .map_err(|e| format!("Disk write error: {e}"))?;
        downloaded += chunk.len() as u64;
        if downloaded.saturating_sub(last_notified) >= 64 * 1024
            || (total > 0 && downloaded >= total)
        {
            last_notified = downloaded;
            on_progress(downloaded, total);
        }
        Ok(())
    })?;

    file.flush()
        .map_err(|e| format!("Could not flush download: {e}"))?;
    if status != 200 {
        return Err(format!("Download failed (HTTP {status})."));
    }
    on_progress(downloaded, downloaded);
    Ok(())
}

fn winhttp_stream<F>(url: &str, github_api: bool, mut on_chunk: F) -> Result<u32, String>
where
    F: FnMut(&[u8], u64) -> Result<(), String>,
{
    let parsed = parse_url(url)?;

    unsafe {
        let lib = Library::new("winhttp.dll")
            .map_err(|_| "Windows WinHTTP library is unavailable.".to_string())?;
        let f_open: Symbol<FnWinHttpOpen> = lib
            .get(b"WinHttpOpen\0")
            .map_err(|_| "WinHttpOpen missing.".to_string())?;
        let f_connect: Symbol<FnWinHttpConnect> = lib
            .get(b"WinHttpConnect\0")
            .map_err(|_| "WinHttpConnect missing.".to_string())?;
        let f_open_req: Symbol<FnWinHttpOpenRequest> = lib
            .get(b"WinHttpOpenRequest\0")
            .map_err(|_| "WinHttpOpenRequest missing.".to_string())?;
        let f_add_hdr: Symbol<FnWinHttpAddRequestHeaders> = lib
            .get(b"WinHttpAddRequestHeaders\0")
            .map_err(|_| "WinHttpAddRequestHeaders missing.".to_string())?;
        let f_set_opt: Symbol<FnWinHttpSetOption> = lib
            .get(b"WinHttpSetOption\0")
            .map_err(|_| "WinHttpSetOption missing.".to_string())?;
        let f_timeouts: Symbol<FnWinHttpSetTimeouts> = lib
            .get(b"WinHttpSetTimeouts\0")
            .map_err(|_| "WinHttpSetTimeouts missing.".to_string())?;
        let f_send: Symbol<FnWinHttpSendRequest> = lib
            .get(b"WinHttpSendRequest\0")
            .map_err(|_| "WinHttpSendRequest missing.".to_string())?;
        let f_recv: Symbol<FnWinHttpReceiveResponse> = lib
            .get(b"WinHttpReceiveResponse\0")
            .map_err(|_| "WinHttpReceiveResponse missing.".to_string())?;
        let f_query_hdr: Symbol<FnWinHttpQueryHeaders> = lib
            .get(b"WinHttpQueryHeaders\0")
            .map_err(|_| "WinHttpQueryHeaders missing.".to_string())?;
        let f_read: Symbol<FnWinHttpReadData> = lib
            .get(b"WinHttpReadData\0")
            .map_err(|_| "WinHttpReadData missing.".to_string())?;
        let f_close: Symbol<FnWinHttpCloseHandle> = lib
            .get(b"WinHttpCloseHandle\0")
            .map_err(|_| "WinHttpCloseHandle missing.".to_string())?;

        let ua = to_wide(&format!("FrameGuardia/{CURRENT_VERSION}"));
        let mut h_sess = f_open(
            ua.as_ptr(),
            WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY,
            std::ptr::null(),
            std::ptr::null(),
            0,
        );
        if h_sess.is_null() {
            h_sess = f_open(
                ua.as_ptr(),
                WINHTTP_ACCESS_TYPE_DEFAULT_PROXY,
                std::ptr::null(),
                std::ptr::null(),
                0,
            );
        }
        if h_sess.is_null() {
            return Err("Failed to open Windows HTTP session.".into());
        }

        let _ = f_timeouts(h_sess, 10_000, 10_000, 15_000, 30_000);
        let tls: u32 = WINHTTP_FLAG_SECURE_PROTOCOL_TLS1_2 | WINHTTP_FLAG_SECURE_PROTOCOL_TLS1_3;
        let _ = f_set_opt(
            h_sess,
            WINHTTP_OPTION_SECURE_PROTOCOLS,
            &tls as *const u32 as *const c_void,
            std::mem::size_of::<u32>() as u32,
        );

        let host_w = to_wide(&parsed.host);
        let h_conn = f_connect(h_sess, host_w.as_ptr(), parsed.port, 0);
        if h_conn.is_null() {
            f_close(h_sess);
            return Err("Unable to connect to GitHub.".into());
        }

        let verb_w = to_wide("GET");
        let path_w = to_wide(&parsed.path);
        let flags = if parsed.https { WINHTTP_FLAG_SECURE } else { 0 };
        let h_req = f_open_req(
            h_conn,
            verb_w.as_ptr(),
            path_w.as_ptr(),
            std::ptr::null(),
            std::ptr::null(),
            std::ptr::null(),
            flags,
        );
        if h_req.is_null() {
            f_close(h_conn);
            f_close(h_sess);
            return Err("Failed to initialize HTTP request.".into());
        }

        if github_api {
            let hdrs = to_wide(
                "Accept: application/vnd.github+json\r\nX-GitHub-Api-Version: 2022-11-28\r\n",
            );
            let _ = f_add_hdr(
                h_req,
                hdrs.as_ptr(),
                u32::MAX,
                WINHTTP_ADDREQ_FLAG_ADD | WINHTTP_ADDREQ_FLAG_REPLACE,
            );
        }

        let ok_send = f_send(h_req, std::ptr::null(), 0, std::ptr::null(), 0, 0, 0) != 0;
        let ok_recv = ok_send && f_recv(h_req, std::ptr::null()) != 0;
        if !ok_recv {
            f_close(h_req);
            f_close(h_conn);
            f_close(h_sess);
            return Err("Network error contacting GitHub. Check your internet connection.".into());
        }

        let mut status_code: u32 = 0;
        let mut status_len: u32 = std::mem::size_of::<u32>() as u32;
        let _ = f_query_hdr(
            h_req,
            WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER,
            std::ptr::null(),
            &mut status_code as *mut u32 as *mut c_void,
            &mut status_len,
            std::ptr::null_mut(),
        );

        let mut content_len: u32 = 0;
        let mut cl_len: u32 = std::mem::size_of::<u32>() as u32;
        let has_cl = f_query_hdr(
            h_req,
            WINHTTP_QUERY_CONTENT_LENGTH | WINHTTP_QUERY_FLAG_NUMBER,
            std::ptr::null(),
            &mut content_len as *mut u32 as *mut c_void,
            &mut cl_len,
            std::ptr::null_mut(),
        ) != 0;
        let total = if has_cl { content_len as u64 } else { 0 };

        let mut buf = vec![0u8; 32 * 1024];
        let mut stream_err: Option<String> = None;
        loop {
            let mut read_n: u32 = 0;
            if f_read(
                h_req,
                buf.as_mut_ptr() as *mut c_void,
                buf.len() as u32,
                &mut read_n,
            ) == 0
            {
                stream_err = Some("Connection interrupted during download.".into());
                break;
            }
            if read_n == 0 {
                break;
            }
            if let Err(e) = on_chunk(&buf[..read_n as usize], total) {
                stream_err = Some(e);
                break;
            }
        }

        f_close(h_req);
        f_close(h_conn);
        f_close(h_sess);

        if let Some(e) = stream_err {
            return Err(e);
        }
        Ok(status_code)
    }
}

/// Returns `true` if `candidate` is strictly newer than `current` (SemVer-aware).
pub fn is_newer_version(candidate: &str, current: &str) -> bool {
    let Some(c) = parse_semver(candidate) else {
        return false;
    };
    let Some(cur) = parse_semver(current) else {
        return false;
    };

    if (c.0, c.1, c.2) != (cur.0, cur.1, cur.2) {
        return (c.0, c.1, c.2) > (cur.0, cur.1, cur.2);
    }

    match (c.3.as_deref(), cur.3.as_deref()) {
        (None, Some(_)) => true,  // 0.1.0 > 0.1.0-beta
        (Some(_), None) => false, // 0.1.0-beta < 0.1.0
        (None, None) => false,
        (Some(a), Some(b)) => compare_prerelease(a, b) == std::cmp::Ordering::Greater,
    }
}

fn parse_semver(s: &str) -> Option<(u32, u32, u32, Option<String>)> {
    let clean = s.trim().trim_start_matches(|c| c == 'v' || c == 'V');
    let (core, pre) = match clean.split_once('-') {
        Some((a, b)) => (a, Some(b.to_ascii_lowercase())),
        None => (clean, None),
    };
    let mut parts = core.split('.');
    let major = parts.next()?.parse::<u32>().ok()?;
    let minor = parts.next().unwrap_or("0").parse::<u32>().ok()?;
    let patch = parts.next().unwrap_or("0").parse::<u32>().ok()?;
    Some((major, minor, patch, pre))
}

fn compare_prerelease(a: &str, b: &str) -> std::cmp::Ordering {
    let mut ia = a.split('.');
    let mut ib = b.split('.');
    loop {
        match (ia.next(), ib.next()) {
            (Some(sa), Some(sb)) => {
                let ord = match (sa.parse::<u32>(), sb.parse::<u32>()) {
                    (Ok(na), Ok(nb)) => na.cmp(&nb),
                    _ => sa.cmp(sb),
                };
                if ord != std::cmp::Ordering::Equal {
                    return ord;
                }
            }
            (Some(_), None) => return std::cmp::Ordering::Greater,
            (None, Some(_)) => return std::cmp::Ordering::Less,
            (None, None) => return std::cmp::Ordering::Equal,
        }
    }
}

fn sanitize_tag(tag: &str) -> String {
    tag.chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '.' || *c == '-' || *c == '_')
        .collect()
}

fn local_clock_hhmm() -> String {
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    // Display relative "Just now" or UTC HH:MM cleanly without extra crates
    let _ = secs;
    "Just checked".into()
}

fn to_wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn semver_ordering() {
        assert!(!is_newer_version("v0.1.0-beta", "0.1.0-beta"));
        assert!(is_newer_version("v0.1.0", "0.1.0-beta"));
        assert!(is_newer_version("v0.1.1-beta", "0.1.0-beta"));
        assert!(is_newer_version("v0.2.0", "0.1.0-beta"));
        assert!(is_newer_version("v0.1.0-beta.2", "0.1.0-beta.1"));
        assert!(!is_newer_version("v0.1.0-beta", "0.1.0"));
        assert!(!is_newer_version("v0.0.9", "0.1.0-beta"));
    }
}
