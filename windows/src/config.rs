//! User settings, stored as TOML in `%APPDATA%\Dorso\config.toml`.

use crate::engine::Calibration;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

/// Dorso's five intensity presets (Gentle → Aggressive).
pub const INTENSITY_PRESETS: [(&str, f64); 5] =
    [("Gentle", 0.08), ("Easy", 0.15), ("Medium", 0.35), ("Firm", 0.65), ("Aggressive", 1.2)];

/// Dorso's five dead-zone presets (Strict → Loose).
pub const DEAD_ZONE_PRESETS: [(&str, f64); 5] =
    [("Strict", 0.0), ("Tight", 0.08), ("Medium", 0.15), ("Relaxed", 0.25), ("Loose", 0.40)];

/// "Pause for" choices, matching the Mac app's menu.
pub const PAUSE_PRESETS: [(&str, u64); 4] =
    [("5 minutes", 5 * 60), ("10 minutes", 10 * 60), ("30 minutes", 30 * 60), ("1 hour", 60 * 60)];

pub const WARNING_DELAY_PRESETS: [(&str, f64); 5] = [
    ("Immediately", 0.0),
    ("After 2 seconds", 2.0),
    ("After 5 seconds", 5.0),
    ("After 10 seconds", 10.0),
    ("After 30 seconds", 30.0),
];

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum WarningStyle {
    /// Blur the whole screen (Dorso's default).
    #[default]
    Blur,
    /// Coloured glow around the screen edges.
    Glow,
    /// Solid colour tint over the screen.
    Solid,
    /// No posture warning (away blur still works if enabled).
    None,
}

impl WarningStyle {
    pub const ALL: [WarningStyle; 4] =
        [WarningStyle::Blur, WarningStyle::Glow, WarningStyle::Solid, WarningStyle::None];
    pub fn label(self) -> &'static str {
        match self {
            WarningStyle::Blur => "Blur",
            WarningStyle::Glow => "Glow",
            WarningStyle::Solid => "Solid colour",
            WarningStyle::None => "None",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum DetectionMode {
    /// 10 fps, best accuracy (Dorso's default).
    #[default]
    Responsive,
    /// 4 fps.
    Balanced,
    /// 2 fps, best battery life.
    Performance,
}

impl DetectionMode {
    pub const ALL: [DetectionMode; 3] =
        [DetectionMode::Responsive, DetectionMode::Balanced, DetectionMode::Performance];
    pub fn fps(self) -> f64 {
        match self {
            DetectionMode::Responsive => 10.0,
            DetectionMode::Balanced => 4.0,
            DetectionMode::Performance => 2.0,
        }
    }
    pub fn label(self) -> &'static str {
        match self {
            DetectionMode::Responsive => "Responsive (10 fps)",
            DetectionMode::Balanced => "Balanced (4 fps)",
            DetectionMode::Performance => "Power saver (2 fps)",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    /// Master on/off switch.
    pub enabled: bool,
    pub warning_style: WarningStyle,
    /// Colour for the glow and solid styles, as `#RRGGBB`.
    pub warning_color: String,
    /// How hard the warning ramps up past the dead zone (see presets).
    pub intensity: f64,
    /// How far you can move before warning, as a fraction of the calibrated range.
    pub dead_zone: f64,
    pub detection_mode: DetectionMode,
    /// Seconds of continuous slouching before the warning starts.
    pub warning_delay_secs: f64,
    /// Blur the screen when nobody is in front of the camera.
    pub blur_when_away: bool,
    /// Pause while running on battery.
    pub pause_on_battery: bool,
    /// Pause when the laptop's built-in screen is the only display.
    pub pause_on_the_go: bool,
    /// Camera to use (Windows source-group id). Empty = first available.
    pub camera_id: String,
    /// Global hotkey toggling Dorso on/off, e.g. "Ctrl+Alt+P". Empty disables it.
    pub toggle_hotkey: String,
    /// Keep a button on the taskbar (like Dorso's "Show in Dock").
    pub show_in_taskbar: bool,
    pub calibration: Option<Calibration>,
}

impl Default for Config {
    fn default() -> Self {
        Config {
            enabled: true,
            warning_style: WarningStyle::Blur,
            warning_color: "#D90D0D".into(),
            intensity: 1.0,
            dead_zone: 0.03,
            detection_mode: DetectionMode::Responsive,
            warning_delay_secs: 0.0,
            blur_when_away: false,
            pause_on_battery: false,
            pause_on_the_go: false,
            camera_id: String::new(),
            toggle_hotkey: "Ctrl+Alt+P".into(),
            show_in_taskbar: true,
            calibration: None,
        }
    }
}

impl Config {
    pub fn default_path() -> PathBuf {
        let base = std::env::var_os("APPDATA")
            .map(PathBuf::from)
            .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")))
            .unwrap_or_else(|| PathBuf::from("."));
        base.join("Dorso").join("config.toml")
    }

    /// Loads the config; a missing file gives defaults. A broken file is
    /// reported as an error so the caller can tell the user instead of
    /// silently overwriting their edits.
    pub fn load(path: &Path) -> Result<Config, String> {
        match std::fs::read_to_string(path) {
            Ok(text) => Config::parse(&text),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Config::default()),
            Err(e) => Err(format!("Could not read {}: {e}", path.display())),
        }
    }

    pub fn parse(text: &str) -> Result<Config, String> {
        let mut c: Config = toml::from_str(text).map_err(|e| e.to_string())?;
        c.sanitize();
        Ok(c)
    }

    pub fn sanitize(&mut self) {
        if !self.intensity.is_finite() || self.intensity <= 0.0 {
            self.intensity = 1.0;
        }
        self.intensity = self.intensity.clamp(0.01, 5.0);
        if !self.dead_zone.is_finite() {
            self.dead_zone = 0.03;
        }
        self.dead_zone = self.dead_zone.clamp(0.0, 1.0);
        if !self.warning_delay_secs.is_finite() {
            self.warning_delay_secs = 0.0;
        }
        self.warning_delay_secs = self.warning_delay_secs.clamp(0.0, 600.0);
        if parse_color(&self.warning_color).is_none() {
            self.warning_color = Config::default().warning_color;
        }
    }

    pub fn to_toml(&self) -> String {
        let body = toml::to_string_pretty(self).unwrap_or_default();
        format!(
            "# Dorso for Windows settings. Most of these can be changed from the tray menu.\n\
             # warning_style: blur | glow | solid | none\n\
             # detection_mode: responsive | balanced | performance\n\
             # intensity presets: 0.08 gentle, 0.15 easy, 0.35 medium, 0.65 firm, 1.2 aggressive\n\
             # dead_zone presets: 0 strict, 0.08 tight, 0.15 medium, 0.25 relaxed, 0.4 loose\n\
             # toggle_hotkey: e.g. \"Ctrl+Alt+P\", \"Win+Shift+F9\", or \"\" to turn it off\n\n{body}"
        )
    }

    pub fn save(&self, path: &Path) -> Result<(), String> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
        }
        let tmp = path.with_extension("toml.tmp");
        std::fs::write(&tmp, self.to_toml()).map_err(|e| e.to_string())?;
        std::fs::rename(&tmp, path).map_err(|e| e.to_string())
    }

    pub fn warning_rgb(&self) -> (u8, u8, u8) {
        parse_color(&self.warning_color).unwrap_or((0xD9, 0x0D, 0x0D))
    }
}

/// Index of the preset closest to `value`.
pub fn nearest_preset(presets: &[(&str, f64)], value: f64) -> usize {
    presets
        .iter()
        .enumerate()
        .min_by(|a, b| {
            let da = (a.1 .1 - value).abs();
            let db = (b.1 .1 - value).abs();
            da.partial_cmp(&db).unwrap_or(std::cmp::Ordering::Equal)
        })
        .map(|(i, _)| i)
        .unwrap_or(0)
}

pub fn parse_color(s: &str) -> Option<(u8, u8, u8)> {
    let h = s.trim().trim_start_matches('#');
    if h.len() != 6 || !h.chars().all(|c| c.is_ascii_hexdigit()) {
        return None;
    }
    let v = u32::from_str_radix(h, 16).ok()?;
    Some(((v >> 16) as u8, (v >> 8) as u8, v as u8))
}

/// A parsed hotkey: modifier flags plus a Windows virtual-key code.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Hotkey {
    pub ctrl: bool,
    pub alt: bool,
    pub shift: bool,
    pub win: bool,
    pub vk: u32,
}

/// Parses "Ctrl+Alt+P", "Win+Shift+F9", "Ctrl+Alt+Space"... Requires at least
/// one modifier so a plain key can never be swallowed system-wide.
pub fn parse_hotkey(s: &str) -> Option<Hotkey> {
    let mut hk = Hotkey { ctrl: false, alt: false, shift: false, win: false, vk: 0 };
    let parts: Vec<&str> = s.split('+').map(|p| p.trim()).filter(|p| !p.is_empty()).collect();
    if parts.len() < 2 {
        return None;
    }
    for (i, p) in parts.iter().enumerate() {
        let lower = p.to_ascii_lowercase();
        let last = i == parts.len() - 1;
        match lower.as_str() {
            "ctrl" | "control" if !last => hk.ctrl = true,
            "alt" if !last => hk.alt = true,
            "shift" if !last => hk.shift = true,
            "win" | "windows" | "super" | "meta" if !last => hk.win = true,
            _ if last => hk.vk = key_code(&lower)?,
            _ => return None,
        }
    }
    if !(hk.ctrl || hk.alt || hk.shift || hk.win) {
        return None;
    }
    Some(hk)
}

fn key_code(k: &str) -> Option<u32> {
    let b = k.as_bytes();
    if b.len() == 1 && (b[0].is_ascii_alphabetic() || b[0].is_ascii_digit()) {
        return Some(b[0].to_ascii_uppercase() as u32);
    }
    if let Some(n) = k.strip_prefix('f').and_then(|n| n.parse::<u32>().ok()) {
        if (1..=24).contains(&n) {
            return Some(0x70 + n - 1);
        }
    }
    Some(match k {
        "space" => 0x20,
        "pause" => 0x13,
        "home" => 0x24,
        "end" => 0x23,
        "insert" | "ins" => 0x2D,
        "delete" | "del" => 0x2E,
        "pageup" => 0x21,
        "pagedown" => 0x22,
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roundtrip() {
        let c = Config {
            calibration: Some(Calibration {
                good_y: 0.6,
                bad_y: 0.5,
                neutral_y: 0.55,
                range: 0.1,
                neutral_face_width: 0.2,
                camera_id: "x".into(),
            }),
            warning_style: WarningStyle::Glow,
            ..Default::default()
        };
        let back = Config::parse(&c.to_toml()).unwrap();
        assert_eq!(back, c);
    }

    #[test]
    fn partial_file_uses_defaults_and_sanitizes() {
        let c = Config::parse("intensity = -3\nwarning_color = \"red\"\n").unwrap();
        assert_eq!(c.intensity, 1.0);
        assert_eq!(c.warning_color, "#D90D0D");
        assert!(c.enabled);
    }

    #[test]
    fn bad_toml_is_error() {
        assert!(Config::parse("enabled = = true").is_err());
    }

    #[test]
    fn presets() {
        assert_eq!(nearest_preset(&INTENSITY_PRESETS, 1.0), 4);
        assert_eq!(nearest_preset(&DEAD_ZONE_PRESETS, 0.03), 0);
        assert_eq!(nearest_preset(&DEAD_ZONE_PRESETS, 0.17), 2);
    }

    #[test]
    fn hotkeys() {
        assert_eq!(
            parse_hotkey("Ctrl+Alt+P"),
            Some(Hotkey { ctrl: true, alt: true, shift: false, win: false, vk: b'P' as u32 })
        );
        assert_eq!(parse_hotkey("win + shift + f9").unwrap().vk, 0x78);
        assert_eq!(parse_hotkey("Ctrl+Space").unwrap().vk, 0x20);
        assert!(parse_hotkey("P").is_none());
        assert!(parse_hotkey("").is_none());
        assert!(parse_hotkey("Ctrl+Bogus").is_none());
        assert!(parse_hotkey("P+Ctrl").is_none());
    }

    #[test]
    fn colors() {
        assert_eq!(parse_color("#D90D0D"), Some((0xD9, 0x0D, 0x0D)));
        assert_eq!(parse_color("00ff00"), Some((0, 255, 0)));
        assert_eq!(parse_color("#12345"), None);
    }
}
