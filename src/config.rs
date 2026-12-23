use serde::{Deserialize, Serialize};
use std::fs;
use std::path::PathBuf;

fn default_true() -> bool {
    true
}
fn default_false() -> bool {
    false
}
fn default_overlay_vis() -> OverlayVisibility {
    OverlayVisibility::GamingOnly
}
fn default_off_vis() -> OverlayVisibility {
    OverlayVisibility::Off
}
fn default_overlay_layout() -> OverlayLayout {
    OverlayLayout::HorizontalBar
}
fn default_overlay_anchor() -> OverlayAnchor {
    OverlayAnchor::TopLeft
}
fn default_margin() -> i32 {
    16
}
fn default_custom_pos() -> i32 {
    24
}
fn default_opacity() -> u8 {
    82
}
fn default_master_opacity() -> u8 {
    100
}
fn default_font_size() -> u8 {
    13
}
fn default_corner_radius() -> u8 {
    10
}
fn default_accent_hex() -> String {
    "#16c784".into()
}
fn default_text_hex() -> String {
    "#f4f5f7".into()
}
fn default_warn_hex() -> String {
    "#f59e0b".into()
}
fn default_refresh_ms() -> u32 {
    1000
}
fn default_hotkey() -> String {
    "Alt+Shift+O".into()
}
fn default_ping_host() -> String {
    "1.1.1.1".into()
}
fn default_spike_guard_thresh() -> u32 {
    6
}
fn default_xhair_mode() -> CrosshairMode {
    CrosshairMode::Vector
}
fn default_xhair_shape() -> CrosshairShape {
    CrosshairShape::Cross
}
fn default_xhair_len() -> u8 {
    8
}
fn default_xhair_thick() -> u8 {
    2
}
fn default_xhair_gap() -> u8 {
    4
}
fn default_xhair_dot_r() -> u8 {
    2
}
fn default_xhair_circle_r() -> u8 {
    10
}
fn default_xhair_outline_t() -> u8 {
    1
}
fn default_xhair_color() -> String {
    "#00ff66".into()
}
fn default_xhair_opacity() -> u8 {
    95
}
fn default_xhair_png_size() -> u16 {
    40
}
fn default_xhair_hotkey() -> String {
    "Alt+Shift+C".into()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OverlayVisibility {
    Off,
    GamingOnly,
    AlwaysOn,
}

impl OverlayVisibility {
    pub fn label(self) -> &'static str {
        match self {
            Self::Off => "Off",
            Self::GamingOnly => "Gaming Only",
            Self::AlwaysOn => "Always On",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OverlayLayout {
    HorizontalBar,
    VerticalHud,
    CompactPill,
}

impl OverlayLayout {
    pub fn label(self) -> &'static str {
        match self {
            Self::HorizontalBar => "Horizontal Bar",
            Self::VerticalHud => "Vertical HUD",
            Self::CompactPill => "Compact Pill",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OverlayAnchor {
    TopLeft,
    TopCenter,
    TopRight,
    BottomLeft,
    BottomRight,
    Custom,
}

impl OverlayAnchor {
    pub fn label(self) -> &'static str {
        match self {
            Self::TopLeft => "Top-Left",
            Self::TopCenter => "Top-Center",
            Self::TopRight => "Top-Right",
            Self::BottomLeft => "Bottom-Left",
            Self::BottomRight => "Bottom-Right",
            Self::Custom => "Custom",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CrosshairMode {
    Vector,
    Png,
}

impl CrosshairMode {
    pub fn label(self) -> &'static str {
        match self {
            Self::Vector => "Vector",
            Self::Png => "Custom PNG",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CrosshairShape {
    Cross,
    Dot,
    CircleDot,
    TShape,
    DiagonalX,
}

impl CrosshairShape {
    pub fn label(self) -> &'static str {
        match self {
            Self::Cross => "Classic Cross",
            Self::Dot => "Center Dot",
            Self::CircleDot => "Circle + Dot",
            Self::TShape => "T-Shape",
            Self::DiagonalX => "Diagonal X",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CrosshairConfig {
    #[serde(default = "default_off_vis")]
    pub visibility: OverlayVisibility,
    #[serde(default = "default_xhair_mode")]
    pub mode: CrosshairMode,
    #[serde(default = "default_xhair_shape")]
    pub shape: CrosshairShape,
    #[serde(default = "default_xhair_len")]
    pub length: u8,
    #[serde(default = "default_xhair_thick")]
    pub thickness: u8,
    #[serde(default = "default_xhair_gap")]
    pub gap: u8,
    #[serde(default = "default_true")]
    pub center_dot: bool,
    #[serde(default = "default_xhair_dot_r")]
    pub dot_radius: u8,
    #[serde(default = "default_xhair_circle_r")]
    pub circle_radius: u8,
    #[serde(default = "default_true")]
    pub outline: bool,
    #[serde(default = "default_xhair_outline_t")]
    pub outline_thickness: u8,
    #[serde(default = "default_xhair_color")]
    pub color_hex: String,
    #[serde(default = "default_xhair_opacity")]
    pub opacity: u8,
    #[serde(default)]
    pub offset_x: i32,
    #[serde(default)]
    pub offset_y: i32,
    #[serde(default)]
    pub png_path: String,
    #[serde(default = "default_xhair_png_size")]
    pub png_size: u16,
    #[serde(default = "default_xhair_hotkey")]
    pub hotkey: String,
    /// Automatically hide external crosshair while holding Right Mouse Button (ADS) via Raw Input
    #[serde(default = "default_false")]
    pub hide_on_ads: bool,
    /// Target monitor index (0 = Primary monitor, 1+ = secondary displays)
    #[serde(default)]
    pub monitor_index: u8,
}

impl Default for CrosshairConfig {
    fn default() -> Self {
        Self {
            visibility: default_off_vis(),
            mode: default_xhair_mode(),
            shape: default_xhair_shape(),
            length: default_xhair_len(),
            thickness: default_xhair_thick(),
            gap: default_xhair_gap(),
            center_dot: true,
            dot_radius: default_xhair_dot_r(),
            circle_radius: default_xhair_circle_r(),
            outline: true,
            outline_thickness: default_xhair_outline_t(),
            color_hex: default_xhair_color(),
            opacity: default_xhair_opacity(),
            offset_x: 0,
            offset_y: 0,
            png_path: String::new(),
            png_size: default_xhair_png_size(),
            hotkey: default_xhair_hotkey(),
            hide_on_ads: false,
            monitor_index: 0,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CoreMode {
    #[default]
    Auto,
    PreferredCores,
    AllCores,
}

impl CoreMode {
    pub fn label(self) -> &'static str {
        match self {
            Self::Auto => "Auto",
            Self::PreferredCores => "P-Core / V-Cache",
            Self::AllCores => "All Cores",
        }
    }

    pub fn next(self) -> Self {
        match self {
            Self::Auto => Self::PreferredCores,
            Self::PreferredCores => Self::AllCores,
            Self::AllCores => Self::Auto,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OverlayMetrics {
    #[serde(default = "default_true")]
    pub fps: bool,
    #[serde(default = "default_true")]
    pub fps_1_low: bool,
    #[serde(default = "default_false")]
    pub fps_0_1_low: bool,
    #[serde(default = "default_true")]
    pub frametime: bool,
    #[serde(default = "default_false")]
    pub frametime_graph: bool,
    #[serde(default = "default_false")]
    pub present_mode: bool,
    #[serde(default = "default_true")]
    pub render_latency: bool,
    #[serde(default = "default_true")]
    pub input_latency: bool,
    #[serde(default = "default_false")]
    pub network_ping: bool,
    #[serde(default = "default_true")]
    pub cpu_mhz: bool,
    #[serde(default = "default_true")]
    pub cpu_pct: bool,
    #[serde(default = "default_true")]
    pub cpu_cap: bool,
    #[serde(default = "default_true")]
    pub gpu_temp: bool,
    #[serde(default = "default_true")]
    pub gpu_util: bool,
    #[serde(default = "default_false")]
    pub gpu_clock: bool,
    #[serde(default = "default_true")]
    pub gpu_power: bool,
    #[serde(default = "default_false")]
    pub gpu_vram: bool,
    #[serde(default = "default_true")]
    pub ram: bool,
    #[serde(default = "default_true")]
    pub game_name: bool,
    #[serde(default = "default_false")]
    pub session_time: bool,
    #[serde(default = "default_true")]
    pub thermal_status: bool,
    #[serde(default = "default_false")]
    pub clock_time: bool,
}

impl Default for OverlayMetrics {
    fn default() -> Self {
        Self {
            fps: true,
            fps_1_low: true,
            fps_0_1_low: false,
            frametime: true,
            frametime_graph: false,
            present_mode: false,
            render_latency: true,
            input_latency: true,
            network_ping: false,
            cpu_mhz: true,
            cpu_pct: true,
            cpu_cap: true,
            gpu_temp: true,
            gpu_util: true,
            gpu_clock: false,
            gpu_power: true,
            gpu_vram: false,
            ram: true,
            game_name: true,
            session_time: false,
            thermal_status: true,
            clock_time: false,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OverlayConfig {
    #[serde(default = "default_overlay_vis")]
    pub visibility: OverlayVisibility,
    #[serde(default = "default_overlay_layout")]
    pub layout: OverlayLayout,
    #[serde(default = "default_overlay_anchor")]
    pub anchor: OverlayAnchor,
    #[serde(default = "default_margin")]
    pub margin_x: i32,
    #[serde(default = "default_margin")]
    pub margin_y: i32,
    #[serde(default = "default_custom_pos")]
    pub custom_x: i32,
    #[serde(default = "default_custom_pos")]
    pub custom_y: i32,
    #[serde(default = "default_opacity")]
    pub bg_opacity: u8,
    #[serde(default = "default_master_opacity")]
    pub master_opacity: u8,
    #[serde(default = "default_font_size")]
    pub font_size: u8,
    #[serde(default = "default_true")]
    pub monospace: bool,
    #[serde(default = "default_corner_radius")]
    pub corner_radius: u8,
    #[serde(default = "default_true")]
    pub show_border: bool,
    #[serde(default = "default_true")]
    pub show_labels: bool,
    #[serde(default = "default_accent_hex")]
    pub accent_hex: String,
    #[serde(default = "default_text_hex")]
    pub text_hex: String,
    #[serde(default = "default_warn_hex")]
    pub warn_hex: String,
    #[serde(default = "default_refresh_ms")]
    pub refresh_ms: u32,
    #[serde(default = "default_hotkey")]
    pub hotkey: String,
    #[serde(default = "default_ping_host")]
    pub ping_host: String,
    #[serde(default)]
    pub metrics: OverlayMetrics,
}

impl Default for OverlayConfig {
    fn default() -> Self {
        Self {
            visibility: default_overlay_vis(),
            layout: default_overlay_layout(),
            anchor: default_overlay_anchor(),
            margin_x: default_margin(),
            margin_y: default_margin(),
            custom_x: default_custom_pos(),
            custom_y: default_custom_pos(),
            bg_opacity: default_opacity(),
            master_opacity: default_master_opacity(),
            font_size: default_font_size(),
            monospace: true,
            corner_radius: default_corner_radius(),
            show_border: true,
            show_labels: true,
            accent_hex: default_accent_hex(),
            text_hex: default_text_hex(),
            warn_hex: default_warn_hex(),
            refresh_ms: default_refresh_ms(),
            hotkey: default_hotkey(),
            ping_host: default_ping_host(),
            metrics: OverlayMetrics::default(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GameProfile {
    pub id: String,
    pub name: String,
    /// Match patterns against process exe name (case-insensitive, supports `*` wildcard)
    pub executables: Vec<String>,
    /// Optional per-game CPU frequency ceiling in MHz (None = inherit global target_cpu_mhz)
    pub target_cpu_mhz: Option<u32>,
    /// Optional per-game GPU hot threshold in °C (None = inherit global)
    pub gpu_hot_threshold_c: Option<u32>,
    /// Optional per-game CPU Sets / Core steering mode (Auto inherits global pcore_pin_game)
    #[serde(default)]
    pub core_mode: CoreMode,
    pub enabled: bool,
    pub builtin: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AppConfig {
    pub target_cpu_mhz: u32,
    pub auto_switch_power_plan: bool,
    pub auto_tame_background: bool,
    pub auto_cool_step_down: bool,
    pub auto_purge_standby_ram: bool,
    /// Automatically delete Windows Temp and %TEMP% files when a game launches
    #[serde(default = "default_true")]
    pub auto_clean_temp: bool,
    /// Show animated non-focus-stealing optimization toast when a game starts
    #[serde(default = "default_true")]
    pub show_optimization_toast: bool,
    /// Elevate active game to HIGH_PRIORITY_CLASS during gameplay
    #[serde(default = "default_true")]
    pub auto_boost_game_priority: bool,
    /// Dynamic Spike Guard: restrain any background process spiking CPU during play
    #[serde(default = "default_true")]
    pub spike_guard_enabled: bool,
    #[serde(default = "default_spike_guard_thresh")]
    pub spike_guard_cpu_threshold: u32,
    /// Windows 11 EcoQoS + Low I/O Priority for background hogs (E-core steering)
    #[serde(default = "default_true")]
    pub eco_qos_background: bool,
    /// Unpark all cores (AC & DC) + Prefer P-Cores for foreground/short threads
    #[serde(default = "default_true")]
    pub pcore_scheduling: bool,
    /// Pin non-protected games to P-Cores on hybrid CPUs
    #[serde(default = "default_true")]
    pub pcore_pin_game: bool,
    /// Boost Windows Timer Resolution to 0.5ms / 1ms during gaming for tighter frame pacing
    #[serde(default = "default_true")]
    pub timer_resolution_boost: bool,
    /// Windows IFEO High-Priority registry profile for anti-cheat protected exes
    #[serde(default = "default_true")]
    pub ifeo_high_priority: bool,
    /// Automatically check GitHub Releases for new FrameGuardia versions on startup
    #[serde(default = "default_true")]
    pub auto_check_updates: bool,
    /// Automatically detect ANY game running from Steam/Epic/Riot/Xbox/GOG/Ubisoft/EA/FiveM folders
    pub auto_detect_library_games: bool,
    pub gpu_hot_threshold_c: u32,
    pub cpu_throttle_mhz_threshold: u32,
    pub step_down_floor_mhz: u32,
    pub games: Vec<GameProfile>,
    pub background_hogs: Vec<String>,
    #[serde(default)]
    pub overlay: OverlayConfig,
    #[serde(default)]
    pub crosshair: CrosshairConfig,
}

impl AppConfig {
    pub fn config_path() -> PathBuf {
        let base = std::env::var("LOCALAPPDATA").unwrap_or_else(|_| ".".to_string());
        PathBuf::from(base).join("FrameGuardia").join("config.json")
    }

    pub fn load() -> Self {
        let path = Self::config_path();
        if let Ok(raw) = fs::read_to_string(&path) {
            if let Ok(cfg) = serde_json::from_str::<AppConfig>(&raw) {
                return cfg;
            }
        }
        // Seamless one-time migration from legacy %LOCALAPPDATA%\FrameGuard\config.json
        if let Ok(base) = std::env::var("LOCALAPPDATA") {
            let legacy = PathBuf::from(base).join("FrameGuard").join("config.json");
            if let Ok(raw) = fs::read_to_string(&legacy) {
                if let Ok(cfg) = serde_json::from_str::<AppConfig>(&raw) {
                    let _ = cfg.save();
                    return cfg;
                }
            }
        }
        let cfg = Self::default();
        let _ = cfg.save();
        cfg
    }

    pub fn save(&self) -> Result<(), String> {
        let path = Self::config_path();
        if let Some(dir) = path.parent() {
            fs::create_dir_all(dir).map_err(|e| e.to_string())?;
        }
        let json = serde_json::to_string_pretty(self).map_err(|e| e.to_string())?;
        fs::write(&path, json).map_err(|e| e.to_string())
    }

    pub fn match_profile(&self, exe_name: &str) -> Option<&GameProfile> {
        let exe_lower = exe_name.to_ascii_lowercase();
        for g in &self.games {
            if !g.enabled {
                continue;
            }
            for pat in &g.executables {
                if wildcard_match(&pat.to_ascii_lowercase(), &exe_lower) {
                    return Some(g);
                }
            }
        }
        None
    }

    pub fn effective_cpu_mhz(&self, profile: Option<&GameProfile>) -> u32 {
        profile
            .and_then(|p| p.target_cpu_mhz)
            .unwrap_or(self.target_cpu_mhz)
    }

    pub fn effective_gpu_hot_c(&self, profile: Option<&GameProfile>) -> u32 {
        profile
            .and_then(|p| p.gpu_hot_threshold_c)
            .unwrap_or(self.gpu_hot_threshold_c)
    }
}

pub fn parse_hex_rgb(hex: &str, fallback: [u8; 3]) -> [u8; 3] {
    let s = hex.trim().trim_start_matches('#');
    if s.len() == 6 {
        if let (Ok(r), Ok(g), Ok(b)) = (
            u8::from_str_radix(&s[0..2], 16),
            u8::from_str_radix(&s[2..4], 16),
            u8::from_str_radix(&s[4..6], 16),
        ) {
            return [r, g, b];
        }
    }
    fallback
}

pub fn wildcard_match(pattern: &str, text: &str) -> bool {
    if !pattern.contains('*') {
        return pattern == text;
    }
    let parts: Vec<&str> = pattern.split('*').collect();
    let mut pos = 0usize;
    for (i, part) in parts.iter().enumerate() {
        if part.is_empty() {
            continue;
        }
        if i == 0 {
            if !text.starts_with(part) {
                return false;
            }
            pos = part.len();
        } else if i == parts.len() - 1 {
            if !text[pos..].ends_with(part) {
                return false;
            }
            pos = text.len();
        } else if let Some(found) = text[pos..].find(part) {
            pos += found + part.len();
        } else {
            return false;
        }
    }
    true
}

impl Default for AppConfig {
    fn default() -> Self {
        Self {
            target_cpu_mhz: 3100,
            auto_switch_power_plan: true,
            auto_tame_background: true,
            auto_cool_step_down: true,
            auto_purge_standby_ram: true,
            auto_clean_temp: true,
            show_optimization_toast: true,
            auto_boost_game_priority: true,
            spike_guard_enabled: true,
            spike_guard_cpu_threshold: default_spike_guard_thresh(),
            eco_qos_background: true,
            pcore_scheduling: true,
            pcore_pin_game: true,
            timer_resolution_boost: true,
            ifeo_high_priority: true,
            auto_check_updates: true,
            auto_detect_library_games: true,
            gpu_hot_threshold_c: 83,
            cpu_throttle_mhz_threshold: 2450,
            step_down_floor_mhz: 2600,
            games: default_games(),
            background_hogs: vec![
                "Discord.exe".into(),
                "DiscordDevelopment.exe".into(),
                "DiscordPTB.exe".into(),
                "DiscordCanary.exe".into(),
                "steamwebhelper.exe".into(),
                "SearchIndexer.exe".into(),
                "SearchHost.exe".into(),
                "msedge.exe".into(),
                "msedgewebview2.exe".into(),
                "chrome.exe".into(),
                "opera.exe".into(),
                "brave.exe".into(),
                "firefox.exe".into(),
                "OneDrive.exe".into(),
                "Spotify.exe".into(),
                "NVIDIA Overlay.exe".into(),
            ],
            overlay: OverlayConfig::default(),
            crosshair: CrosshairConfig::default(),
        }
    }
}

fn game(id: &str, name: &str, exes: &[&str]) -> GameProfile {
    GameProfile {
        id: id.into(),
        name: name.into(),
        executables: exes.iter().map(|s| (*s).into()).collect(),
        target_cpu_mhz: None,
        gpu_hot_threshold_c: None,
        core_mode: CoreMode::Auto,
        enabled: true,
        builtin: true,
    }
}

fn default_games() -> Vec<GameProfile> {
    vec![
        game("valorant", "VALORANT", &["VALORANT-Win64-Shipping.exe"]),
        game("apex", "Apex Legends", &["r5apex.exe", "r5apex_dx12.exe"]),
        game("gtav", "Grand Theft Auto V", &["GTA5.exe", "GTA5_Enhanced.exe"]),
        game("fivem", "FiveM", &["FiveM_GTAProcess.exe", "FiveM_b*GTAProcess.exe"]),
        game("cs2", "Counter-Strike 2", &["cs2.exe"]),
        game("fortnite", "Fortnite", &["FortniteClient-Win64-Shipping.exe"]),
        game("lol", "League of Legends", &["League of Legends.exe"]),
        game("overwatch2", "Overwatch 2", &["Overwatch.exe"]),
        game("dota2", "Dota 2", &["dota2.exe"]),
        game("pubg", "PUBG: Battlegrounds", &["TslGame.exe"]),
        game("r6", "Rainbow Six Siege", &["RainbowSix.exe", "RainbowSix_Vulkan.exe", "RainbowSix_BE.exe"]),
        game("cod", "Call of Duty / Warzone", &["cod.exe", "ModernWarfare.exe"]),
        game("rocketleague", "Rocket League", &["RocketLeague.exe"]),
        game("marvelrivals", "Marvel Rivals", &["Marvel-Win64-Shipping.exe"]),
        game("deadlock", "Deadlock", &["project8.exe"]),
        game("eldenring", "Elden Ring", &["eldenring.exe"]),
        game("cyberpunk", "Cyberpunk 2077", &["Cyberpunk2077.exe"]),
        game("helldivers2", "Helldivers 2", &["helldivers2.exe"]),
        game("rust", "Rust", &["RustClient.exe"]),
        game("tarkov", "Escape from Tarkov", &["EscapeFromTarkov.exe"]),
        game("destiny2", "Destiny 2", &["destiny2.exe"]),
        game("genshin", "Genshin Impact", &["GenshinImpact.exe"]),
        game("roblox", "Roblox", &["RobloxPlayerBeta.exe"]),
        game("minecraft", "Minecraft", &["Minecraft.Windows.exe"]),
    ]
}
