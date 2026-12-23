<p align="center">
  <img src="assets/frameguardia-banner.png" alt="FrameGuardia — Universal Anti-Cheat-Safe Thermal & CPU Bottleneck Controller" width="100%" />
</p>

<p align="center">
  <a href="https://akiistaken.github.io/FrameGuardia/"><img src="https://img.shields.io/badge/Website-akiistaken.github.io%2FFrameGuardia-16C784?style=flat-square&logo=googlechrome&logoColor=white&labelColor=131417" alt="FrameGuardia Website" /></a>
  <a href="https://www.rust-lang.org/"><img src="https://img.shields.io/badge/Rust-Edition%202024-16C784?style=flat-square&logo=rust&logoColor=white&labelColor=131417" alt="Rust Edition 2024" /></a>
  <img src="https://img.shields.io/badge/Platform-Windows%2010%20%2F%2011-38BDF8?style=flat-square&logo=windows&logoColor=white&labelColor=131417" alt="Windows 10 / 11" />
  <img src="https://img.shields.io/badge/Version-v1.1.0-16C784?style=flat-square&labelColor=131417" alt="Version v1.1.0" />
  <img src="https://img.shields.io/badge/Tray%20RAM-~2%20MB-16C784?style=flat-square&labelColor=131417" alt="Tray RAM ~2 MB" />
  <img src="https://img.shields.io/badge/Anti--Cheat-Zero%20Injection-10B981?style=flat-square&labelColor=131417" alt="Anti-Cheat Safe" />
</p>

<p align="center">
  <strong>Universal, anti-cheat-safe Rust thermal &amp; CPU bottleneck controller for PC gaming.</strong><br />
  Stabilize frametimes, eliminate thermal throttling spikes, tame background hogs, and monitor live ETW DXGI metrics — all in a zero-bloat native Win32 app that idles at <code>&lt; 1 MB</code> RAM in your system tray.<br />
  <a href="https://akiistaken.github.io/FrameGuardia/"><strong>Website &amp; Downloads</strong></a> ·
  <a href="https://akiistaken.github.io/FrameGuardia/anti-cheat-safety/">Anti-Cheat Safety</a> ·
  <a href="https://akiistaken.github.io/FrameGuardia/supported-games/">Supported Games</a> ·
  <a href="https://akiistaken.github.io/FrameGuardia/guides/cpu-thermal-throttling/">Thermal Guide</a>
</p>

---

## Why FrameGuardia?

Modern gaming laptops and desktops frequently suffer from **CPU boost spikes stealing thermal headroom from the GPU**, aggressive background apps interrupting frame pacing, and bloated Electron/WebView optimizers that burn hundreds of megabytes of RAM just to stay open.

**FrameGuardia** is engineered in pure Rust directly against Win32 APIs (zero Electron, zero WebView2 runtime, zero heavy GUI frameworks):

- **Ultra-lightweight**: `~2 MB` Private Working Set (`< 0.2%` CPU) in silent tray mode, compiled as a `~1.2 MB` single native binary. Closing the dashboard tears down its GDI/DIB buffers completely (`0 MB` UI RAM while gaming).
- **Zero-Injection & Driverless Anti-Cheat Design**: No DLL injection, no game memory reads, no Present hooks, and no custom kernel drivers (`WinRing0` / `PawnIO`). *(Anti-cheat policies are controlled by game publishers and may change—use external overlays and crosshairs at your own discretion and in accordance with each game's Terms of Service.)*
- **Crash-Safe & Reversible by Design**: Atomically commits pre-gaming power state to `%LOCALAPPDATA%\FrameGuardia\session_journal.json` before engaging Gaming Mode. Cleanly restores on exit, auto-recovers after a BSOD/power loss on next launch, or restores on demand via `frameguardia.exe --restore`.

---

## Key Features

### Thermal Ceiling, Universal GPU Telemetry & Dynamic Step-Down
- **CPU-Aware Frequency Ceiling**: Automatically scales presets and slider bounds to your CPU (mobile laptops `2400–3800 MHz`, mid-high `2600–4600 MHz`, high-clock desktops `3000–5400 MHz`, up to `6400 MHz` or `Uncapped`) via official Windows Power Plan GUIDs.
- **Universal Multi-Vendor GPU Telemetry (Zero Drivers)**: Reads live GPU metrics across **NVIDIA (NVML)**, **AMD Radeon (ADL2 Overdrive8/OverdriveN)**, and **Intel Arc / Iris Xe / Core Ultra & APUs (Windows WDDM D3DKMT + DXGI + PDH)**.
- **Automatic Thermal Guard**: Continuously monitors GPU temperatures and dynamically steps down CPU boost clocks if your GPU crosses your hot threshold (default `83 °C`), then smoothly recovers once temps stabilize.
- **Dedicated Gaming Power Plan**: Switches automatically to **`FrameGuardia Cool & Steady`** when a game starts and restores your previous plan when you exit.

### Hybrid CPU Sets, AMD 3D V-Cache & Background Optimization
- **Windows CPU Sets (`SetProcessDefaultCpuSets`)**: Automatically detects both **Intel Hybrid P/E cores** and **AMD Dual-CCD 3D V-Cache (X3D)** asymmetric L3 cache topology, with per-game Core Mode (`Auto`, `P-Core / V-Cache`, `All Cores`).
- **Core Unparking & Dynamic Spike Guard**: Unparks CPU cores (AC & DC) and automatically restrains any background process spiking CPU usage during gameplay.
- **Windows 11 EcoQoS & Background Hog Taming**: Pushes configured background apps (Discord, browsers, Steam WebHelper, OneDrive, Spotify, Search Indexer, etc.) to EcoQoS and low I/O priority while you play.
- **Game Priority, Timer Resolution & Safe Health Audit**: Elevates active game priority (with optional Windows IFEO profiles), boosts Windows timer resolution to `0.5 ms` (Win11 background-throttling aware), includes a read-only/reversible **Windows Gaming Health Audit** (Game Mode, 1:1 raw mouse precision, HAGS, Windowed Flip Optimizations), and optional Standby RAM purge + `%TEMP%` cleanup.

### Anti-Cheat-Safe Performance Overlay (`Alt+Shift+O`) & A/B Session Benchmarks
- **ETW DXGI / D3D9 / DxgKrnl Telemetry**: Measures real-time **FPS**, **1% Low**, **0.1% Low**, **Frametime (ms)**, **Live Frametime Sparkline**, **PresentMode Badge (`iFLIP` / `hFLIP` / `cFLIP` / `COPY`)**, **Render Latency**, and **Input-to-Frame Latency** — zero game hooks.
- **Sessions & A/B Comparator**: Automatically logs gaming sessions ($\ge 15\text{ s}$) so you can compare any two runs (e.g., Stock vs. FrameGuardia) side-by-side for Avg FPS, 1%/0.1% lows, frametime, Peak GPU °C, and stutters.
- **System & Network Metrics**: GPU Temp / Utilization / Clock / Power / VRAM, CPU MHz / Load / Active Cap, RAM usage, configurable ICMP Ping (`1.1.1.1`), session duration, and thermal status.
- **Customizable Layouts**: Choose **Horizontal Bar**, **Vertical HUD**, or **Compact Pill**, snap to any screen anchor or drag-to-place freely, and tune opacity, font size, corner radius, and FrameGuardia Obsidian accent colors.

### Zero-Overhead External Crosshair (`Alt+Shift+C`)
- Renders crisp customizable **vector crosshairs** (Cross, Dot, Circle, T-Cross, Diagonal X) or custom **32-bit transparent PNGs** via native Windows GDI+.
- Supports **Hide on ADS (Right Mouse Button)** via event-driven Raw Input and **Multi-Monitor Display Selection** — **`0.000%` steady-state CPU** during gameplay.

### Automatic Game Detection & Live Tray
- **24 Built-In Profiles** including VALORANT, Counter-Strike 2, Apex Legends, Fortnite, FiveM, GTA V, League of Legends, Overwatch 2, Dota 2, PUBG, Rainbow Six Siege, Call of Duty, Marvel Rivals, Deadlock, Elden Ring, Cyberpunk 2077, Helldivers 2, Rust, and Escape from Tarkov.
- **Universal Library Detection**: Automatically recognizes games launched from Steam, Epic Games, Riot, Xbox, GOG, Ubisoft, EA, and FiveM directories.
- **3-State Silicon Frame-Lock Tray Icon**:
  - **Cyan** — Standby (watching library)
  - **Emerald** — Active Cool (Gaming Mode engaged)
  - **Amber** — Thermal Guard (active step-down protecting GPU headroom)
- **Non-Focus-Stealing Optimization Toast**: Brief animated FrameGuardia notification when Gaming Mode engages.
- **In-App GitHub Auto-Updater**: Quietly checks GitHub Releases on startup and lets you download and install new releases with live progress right inside **Settings → Software Updates**.

---

## Anti-Cheat Safety

| Technique | Used by FrameGuardia? | Mechanism |
| :--- | :---: | :--- |
| DLL Injection / API Hooking | **Never** | — |
| Game Process Memory Read/Write | **Never** | — |
| Custom / Unsigned Kernel Drivers | **Never** | — |
| FPS & Latency Measurement | **Safe** | Official Windows `Microsoft-Windows-DXGI` ETW + Win32 Raw Input |
| Overlays (HUD & Crosshair) | **Safe** | External `WS_EX_LAYERED \| WS_EX_TRANSPARENT` Win32 windows |
| CPU Ceiling & Core Scheduling | **Safe** | Official Windows Power Management (`powrprof` GUIDs) |
| Priority & Background Taming | **Safe** | Standard Win32 Process Priority, EcoQoS & Windows IFEO |

---

## Quick Start

### Option 1 — Self-Contained Native Installer or Portable Zip (Recommended)
Download `FrameGuardia-Setup-1.1.0.exe` (or `FrameGuardia-Portable-1.1.0.zip` + `SHA256SUMS.txt`) from [GitHub Releases](https://github.com/akiistaken/FrameGuardia/releases) (or the local `dist/` folder). Package manifests for **WinGet** and **Scoop** are included in `packaging/`. The native Setup Wizard can automatically:
1. Install FrameGuardia to `C:\Program Files\FrameGuardia`
2. Create the **`FrameGuardia Cool & Steady`** Windows power plan
3. Register a zero-UAC silent Admin logon task (`FrameGuardia_AutoStart`)
4. Add Start Menu & Desktop shortcuts and register a clean Windows **Add/Remove Programs** Uninstaller

### Option 2 — Build from Source

**Prerequisites**
- Windows 10 / 11 (x64)
- [Rust toolchain](https://rustup.rs/) (Edition 2024)
- `windres` (MinGW-w64 / GNU toolchain) on `PATH` for compiling `assets/app.rc` and `assets/setup.rc`

**Run unit tests & build the main application:**
```powershell
cargo test --bin frameguardia
cargo build --release --bin frameguardia
```

**Build the full release suite (`frameguardia.exe`, `FrameGuardia-Setup-1.1.0.exe`, `FrameGuardia-Portable-1.1.0.zip` & `SHA256SUMS.txt`):**
```powershell
.\scripts\build-installer.ps1
```

**Standalone CLI options:**
```powershell
frameguardia.exe --minimized    # Start silently in the system tray
frameguardia.exe --restore      # Replay crash-safe journal & restore Windows power plan, then exit
```

---

## Shortcuts & Configuration

| Shortcut / Action | Description |
| :--- | :--- |
| `Alt + Shift + O` | Toggle the Performance Overlay |
| `Alt + Shift + C` | Toggle the Crosshair Overlay |
| **Tray Left-Click / Double-Click** | Open or focus the FrameGuardia Dashboard |
| **Tray Right-Click** | Quick toggle Gaming Mode, Overlays, CPU Thermal Ceiling presets, Standby RAM purge, Temp clean, or Exit & Restore |

All settings, game profiles, overlay presets, and background hog lists are stored as human-readable JSON at:
```text
%LOCALAPPDATA%\FrameGuardia\config.json
```

---

## Architecture

```text
FrameGuardia/
├── assets/
│   ├── frameguardia-logo.svg        # Master vector mark (Silicon Frame-Lock Monogram)
│   ├── frameguardia-icon.png        # 512x512 FrameGuardia Obsidian app icon tile
│   ├── frameguardia-banner.png      # GitHub README hero banner
│   ├── frameguardia.ico             # Multi-resolution Windows icon (16px–256px)
│   ├── app.rc / app.manifest      # Main binary icon, version metadata & DPI manifest
│   └── setup.rc / setup.manifest  # Installer binary icon & elevation manifest
├── .github/workflows/
│   ├── ci.yml                       # Windows CI: tests, -D warnings, release build & footprint gate
│   ├── release.yml                  # Tagged GitHub Release publisher (Setup + Portable + SHA256SUMS)
│   └── pages.yml                    # GitHub Pages documentation site deployment
├── packaging/
│   ├── scoop/frameguardia.json      # Scoop portable package manifest with autoupdate
│   └── winget/                      # WinGet 1.6.0 manifest trio for winget-pkgs
├── scripts/
│   ├── build-installer.ps1          # Builds release app, Setup Wizard, Portable ZIP & SHA256SUMS
│   └── benchmark.ps1                # Live RAM & CPU footprint regression gate (-FailOnRegression)
└── src/
    ├── main.rs                      # Win32 host loop, --restore CLI, hotkeys, Raw Input & tick
    ├── engine.rs                    # Thermal state machine, auto-detect, sessions & step-down
    ├── journal.rs                   # Crash-safe atomic write-ahead session rollback journal
    ├── sessions.rs                  # Gaming session history & A/B benchmark comparator
    ├── power.rs                     # Windows Power Plan GUIDs, CPU-aware scaling & 0.5ms timer
    ├── system.rs                    # CPU Sets (P-Core/X3D), Spike Guard, EcoQoS, IFEO & Health Audit
    ├── updater.rs                   # Native WinHTTP GitHub Releases in-app auto-updater
    ├── telemetry.rs                 # Universal GPU (NVML / AMD ADL2 / WDDM D3DKMT+PDH) & CPU sensors
    ├── fps.rs                       # Anti-cheat-safe ETW FPS, 1%/0.1% Lows, PresentMode & sparkline
    ├── ping.rs                      # Low-overhead background ICMP ping monitor
    ├── overlay.rs                   # Click-through layered Performance HUD + frametime graph
    ├── crosshair.rs                 # Zero-CPU vector/PNG Crosshair + Hide-on-ADS + multi-monitor
    ├── ui.rs                        # Native FrameGuardia Obsidian Win32 Dashboard (transient DIB)
    ├── canvas.rs                  # Zero-dependency AA/SDF 2D renderer + brand logo engine
    ├── theme.rs                   # FrameGuardia Obsidian color tokens & presets
    ├── toast.rs                   # Animated cubic-eased Win32 optimization toast
    ├── tray.rs                    # Native 3-state Win32 System Tray & context menu
    ├── config.rs                  # Persistent JSON configuration & game profiles
    └── bin/
        └── frameguardia_setup.rs    # Self-contained native Windows Installer & Uninstaller
```

---

## Brand Identity

<p align="center">
  <img src="assets/frameguardia-icon.png" alt="FrameGuardia Silicon Frame-Lock App Icon" width="128" />
</p>

FrameGuardia uses the **Silicon Frame-Lock Monogram** — an octagonal chamfered frame enclosing an interlocking `F` and emerald `G` — paired with the **FrameGuardia Obsidian** palette (`#0B0C0E` obsidian, `#131417` slate surface, `#16C784` emerald, `#38BDF8` standby cyan, `#F59E0B` thermal amber).

---

## Privacy, License & Trademarks

- **License**: Released under the [MIT License](LICENSE). Third-party Rust crate and font attributions are listed in [THIRD_PARTY_LICENSES.txt](THIRD_PARTY_LICENSES.txt). Software is provided *"as is"*, without warranty of any kind.
- **Privacy**: FrameGuardia collects **no user telemetry, analytics, or personal data**. The desktop app only makes optional outbound network requests to check GitHub Releases for updates (`api.github.com`) and, if enabled by the user, sends ICMP pings to `1.1.1.1` (or a user-configured IP).
- **Anti-Cheat & Overlay Notice**: FrameGuardia performs zero DLL injection, zero game memory reads/writes, and installs no kernel drivers. However, anti-cheat policies are controlled by game publishers and may change—use external overlays and custom crosshairs at your own discretion and in compliance with each game's Terms of Service.
- **Trademark Disclaimer**: All third-party product names, game titles, launcher names, hardware names, and anti-cheat names mentioned in this repository are trademarks or registered trademarks of their respective owners. FrameGuardia is an independent open-source project and is not affiliated with, endorsed by, or sponsored by Riot Games, Valve, Epic Games, Microsoft, NVIDIA, AMD, Intel, or any listed publisher.

---

<p align="center">
  <sub>Built with Rust &amp; native Win32 for zero-compromise PC gaming performance.</sub>
</p>
