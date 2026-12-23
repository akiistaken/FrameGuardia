<p align="center">
  <img src="assets/frameguard-banner.png" alt="FrameGuard — Universal Anti-Cheat-Safe Thermal & CPU Bottleneck Controller" width="100%" />
</p>

<p align="center">
  <a href="https://akiistaken.github.io/FrameGuard/"><img src="https://img.shields.io/badge/Website-akiistaken.github.io%2FFrameGuard-16C784?style=flat-square&logo=googlechrome&logoColor=white&labelColor=131417" alt="FrameGuard Website" /></a>
  <a href="https://www.rust-lang.org/"><img src="https://img.shields.io/badge/Rust-Edition%202024-16C784?style=flat-square&logo=rust&logoColor=white&labelColor=131417" alt="Rust Edition 2024" /></a>
  <img src="https://img.shields.io/badge/Platform-Windows%2010%20%2F%2011-38BDF8?style=flat-square&logo=windows&logoColor=white&labelColor=131417" alt="Windows 10 / 11" />
  <img src="https://img.shields.io/badge/Version-v0.2.0-16C784?style=flat-square&labelColor=131417" alt="Version v0.2.0" />
  <img src="https://img.shields.io/badge/Idle%20RAM-%3C%201%20MB-16C784?style=flat-square&labelColor=131417" alt="Idle RAM under 1 MB" />
  <img src="https://img.shields.io/badge/Anti--Cheat-Zero%20Injection-10B981?style=flat-square&labelColor=131417" alt="Anti-Cheat Safe" />
</p>

<p align="center">
  <strong>Universal, anti-cheat-safe Rust thermal &amp; CPU bottleneck controller for PC gaming.</strong><br />
  Stabilize frametimes, eliminate thermal throttling spikes, tame background hogs, and monitor live ETW DXGI metrics — all in a zero-bloat native Win32 app that idles at <code>&lt; 1 MB</code> RAM in your system tray.<br />
  <a href="https://akiistaken.github.io/FrameGuard/"><strong>Website &amp; Downloads</strong></a> ·
  <a href="https://akiistaken.github.io/FrameGuard/anti-cheat-safety/">Anti-Cheat Safety</a> ·
  <a href="https://akiistaken.github.io/FrameGuard/supported-games/">Supported Games</a> ·
  <a href="https://akiistaken.github.io/FrameGuard/guides/cpu-thermal-throttling/">Thermal Guide</a>
</p>

---

## Why FrameGuard?

Modern gaming laptops and desktops frequently suffer from **CPU boost spikes stealing thermal headroom from the GPU**, aggressive background apps interrupting frame pacing, and bloated Electron/WebView optimizers that burn hundreds of megabytes of RAM just to stay open.

**FrameGuard** is engineered in pure Rust directly against Win32 APIs (zero Electron, zero WebView2 runtime, zero heavy GUI frameworks):

- **Ultra-lightweight**: `< 1 MB` RAM and `< 0.1%` CPU in silent tray mode. Closing the dashboard tears down its GDI/DIB buffers completely (`0 MB` UI RAM while gaming).
- **100% Anti-Cheat Safe**: No DLL injection, no game memory reads, no Present hooks, and no custom kernel drivers.
- **Reversible by Design**: Exiting FrameGuard (or running its built-in Uninstaller) cleanly restores your original Windows power plan, CPU ceilings, and background process priorities.

---

## Key Features

### Thermal Ceiling & Dynamic Step-Down
- **Live CPU Frequency Ceiling**: Applies per-game or global MHz ceilings (`2700` / `2900` / `3100` / `3400 MHz` or `Uncapped`) via official Windows Power Plan GUIDs so your CPU stops starving the GPU thermal budget.
- **Automatic Thermal Guard**: Continuously monitors GPU temperatures and dynamically steps down CPU boost clocks if your GPU crosses your hot threshold (default `83 °C`), then smoothly recovers once temps stabilize.
- **Dedicated Gaming Power Plan**: Switches automatically to **`FrameGuard Cool & Steady`** when a game starts and restores your previous plan when you exit.

### Hybrid CPU & Background Optimization
- **P-Core Scheduling & Core Unparking**: Unparks CPU cores (AC & DC) and configures Windows heterogeneous scheduling to prefer P-Cores for foreground game threads on hybrid architectures.
- **Dynamic Spike Guard**: Automatically restrains background processes that spike CPU usage while a game is active.
- **Windows 11 EcoQoS & Background Hog Taming**: Pushes configured background apps (Discord, browsers, Steam WebHelper, OneDrive, Spotify, Search Indexer, etc.) to EcoQoS and low I/O priority while you play.
- **Game Priority & Timer Resolution**: Elevates active game priority (with optional Windows IFEO registry profiles for anti-cheat-protected titles) and boosts Windows timer resolution for tighter frame pacing.
- **Memory & Temp Hygiene**: Optional automatic Standby RAM purge and `%TEMP%` cleanup on game launch or on demand from the tray.

### Anti-Cheat-Safe Performance Overlay (`Alt+Shift+O`)
- **ETW DXGI Telemetry**: Measures real-time **FPS**, **1% Low FPS**, **Frametime (ms)**, **Render Latency**, and **Input-to-Frame Latency** using the official `Microsoft-Windows-DXGI` ETW provider and Win32 Raw Input — zero game hooks.
- **System & Network Metrics**: GPU Temp / Utilization / Clock / Power / VRAM, CPU MHz / Load / Active Cap, RAM usage, configurable ICMP Ping (`1.1.1.1`), session duration, and thermal status.
- **Customizable Layouts**: Choose **Horizontal Bar**, **Vertical HUD**, or **Compact Pill**, snap to any screen anchor or drag-to-place freely, and tune opacity, font size, corner radius, and Neo's Noir accent colors.

### Zero-Overhead External Crosshair (`Alt+Shift+C`)
- Renders crisp customizable **vector crosshairs** (Cross, Dot, Circle, T-Cross, and more) or custom **32-bit transparent PNGs** via native Windows GDI+.
- Drawn once per settings change onto a click-through layered window — **`0.000%` steady-state CPU** during gameplay.

### Automatic Game Detection & Live Tray
- **24 Built-In Profiles** including VALORANT, Counter-Strike 2, Apex Legends, Fortnite, FiveM, GTA V, League of Legends, Overwatch 2, Dota 2, PUBG, Rainbow Six Siege, Call of Duty, Marvel Rivals, Deadlock, Elden Ring, Cyberpunk 2077, Helldivers 2, Rust, and Escape from Tarkov.
- **Universal Library Detection**: Automatically recognizes games launched from Steam, Epic Games, Riot, Xbox, GOG, Ubisoft, EA, and FiveM directories.
- **3-State Silicon Frame-Lock Tray Icon**:
  - **Cyan** — Standby (watching library)
  - **Emerald** — Active Cool (Gaming Mode engaged)
  - **Amber** — Thermal Guard (active step-down protecting GPU headroom)
- **Non-Focus-Stealing Optimization Toast**: Brief animated Neo's Noir notification when Gaming Mode engages.
- **In-App GitHub Auto-Updater**: Quietly checks GitHub Releases on startup and lets you download and install new releases with live progress right inside **Settings → Software Updates**.

---

## Anti-Cheat Safety

| Technique | Used by FrameGuard? | Mechanism |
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

### Option 1 — Self-Contained Native Installer (Recommended)
Download and run `FrameGuard-Setup-0.2.0.exe` from [GitHub Releases](https://github.com/akiistaken/FrameGuard/releases) (or the local `dist/` folder). The native Setup Wizard can automatically:
1. Install FrameGuard to `C:\Program Files\FrameGuard`
2. Create the **`FrameGuard Cool & Steady`** Windows power plan
3. Register a zero-UAC silent Admin logon task (`FrameGuard_AutoStart`)
4. Add Start Menu & Desktop shortcuts and register a clean Windows **Add/Remove Programs** Uninstaller

### Option 2 — Build from Source

**Prerequisites**
- Windows 10 / 11 (x64)
- [Rust toolchain](https://rustup.rs/) (Edition 2024)
- `windres` (MinGW-w64 / GNU toolchain) on `PATH` for compiling `assets/app.rc` and `assets/setup.rc`

**Build the main application:**
```powershell
cargo build --release --bin frameguard
```

**Build both the release binary and the self-contained Setup Wizard (`dist/FrameGuard-Setup-0.2.0.exe`):**
```powershell
.\scripts\build-installer.ps1
```

---

## Shortcuts & Configuration

| Shortcut / Action | Description |
| :--- | :--- |
| `Alt + Shift + O` | Toggle the Performance Overlay |
| `Alt + Shift + C` | Toggle the Crosshair Overlay |
| **Tray Left-Click / Double-Click** | Open or focus the FrameGuard Dashboard |
| **Tray Right-Click** | Quick toggle Gaming Mode, Overlays, CPU Thermal Ceiling presets, Standby RAM purge, Temp clean, or Exit & Restore |

All settings, game profiles, overlay presets, and background hog lists are stored as human-readable JSON at:
```text
%LOCALAPPDATA%\FrameGuard\config.json
```

---

## Architecture

```text
FrameGuard/
├── assets/
│   ├── frameguard-logo.svg        # Master vector mark (Silicon Frame-Lock Monogram)
│   ├── frameguard-icon.png        # 512x512 Neo's Noir app icon tile
│   ├── frameguard-banner.png      # GitHub README hero banner
│   ├── frameguard.ico             # Multi-resolution Windows icon (16px–256px)
│   ├── app.rc / app.manifest      # Main binary icon, version metadata & DPI manifest
│   └── setup.rc / setup.manifest  # Installer binary icon & elevation manifest
├── scripts/
│   ├── build-installer.ps1        # Builds release frameguard.exe + embedded setup wizard
│   └── benchmark.ps1              # Memory & CPU footprint verification script
└── src/
    ├── main.rs                    # Win32 host loop, hotkeys, Raw Input & engine tick
    ├── engine.rs                  # Thermal state machine, auto-detect & step-down logic
    ├── power.rs                   # Windows Power Plan GUIDs, MHz ceiling & P-Core scheduling
    ├── system.rs                  # Spike Guard, EcoQoS, IFEO, Standby RAM purge & autostart
    ├── updater.rs                 # Native WinHTTP GitHub Releases in-app auto-updater
    ├── telemetry.rs               # CPU/GPU/RAM sensors (PDH & NVML) + game detection
    ├── fps.rs                     # Anti-cheat-safe ETW DXGI FPS & latency monitor
    ├── ping.rs                    # Low-overhead background ICMP ping monitor
    ├── overlay.rs                 # Click-through layered Performance HUD
    ├── crosshair.rs               # Zero-CPU vector & transparent PNG Crosshair overlay
    ├── ui.rs                      # Native Neo's Noir Win32 Dashboard (transient DIB)
    ├── canvas.rs                  # Zero-dependency AA/SDF 2D renderer + brand logo engine
    ├── theme.rs                   # Neo's Noir color tokens & presets
    ├── toast.rs                   # Animated cubic-eased Win32 optimization toast
    ├── tray.rs                    # Native 3-state Win32 System Tray & context menu
    ├── config.rs                  # Persistent JSON configuration & game profiles
    └── bin/
        └── frameguard_setup.rs    # Self-contained native Windows Installer & Uninstaller
```

---

## Brand Identity

<p align="center">
  <img src="assets/frameguard-icon.png" alt="FrameGuard Silicon Frame-Lock App Icon" width="128" />
</p>

FrameGuard uses the **Silicon Frame-Lock Monogram** — an octagonal chamfered frame enclosing an interlocking `F` and emerald `G` — paired with the **Neo's Noir** palette (`#0B0C0E` obsidian, `#131417` slate surface, `#16C784` emerald, `#38BDF8` standby cyan, `#F59E0B` thermal amber).

---

<p align="center">
  <sub>Built with Rust &amp; native Win32 for zero-compromise PC gaming performance.</sub>
</p>
