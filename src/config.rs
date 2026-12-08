use serde::Deserialize;
use std::collections::HashMap;
use std::env;
use std::fs;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Copy)]
pub struct Rgba {
    pub r: f64,
    pub g: f64,
    pub b: f64,
    pub a: f64,
}

impl Rgba {
    pub const fn from_rgb(r: u8, g: u8, b: u8) -> Self {
        Self {
            r: r as f64 / 255.0,
            g: g as f64 / 255.0,
            b: b as f64 / 255.0,
            a: 1.0,
        }
    }

    #[allow(dead_code)]
    pub fn with_alpha(self, a: f64) -> Self {
        Self { a, ..self }
    }

    pub fn from_hex(hex: &str) -> Option<Self> {
        let h = hex.trim().trim_start_matches('#');
        if h.len() != 6 {
            return None;
        }
        let r = u8::from_str_radix(&h[0..2], 16).ok()?;
        let g = u8::from_str_radix(&h[2..4], 16).ok()?;
        let b = u8::from_str_radix(&h[4..6], 16).ok()?;
        Some(Self::from_rgb(r, g, b))
    }
}

#[derive(Debug, Clone)]
pub struct Theme {
    pub surface_container: Rgba,
    pub surface_container_high: Rgba,
    pub primary: Rgba,
    pub on_surface: Rgba,
    pub on_surface_variant: Rgba,
    pub outline: Rgba,
    pub tertiary: Rgba,
    pub on_tertiary: Rgba,
    pub error: Rgba,
    pub bg_alpha: f64,
}

impl Default for Theme {
    fn default() -> Self {
        Self {
            surface_container: Rgba::from_rgb(0x1E, 0x1F, 0x25),
            surface_container_high: Rgba::from_rgb(0x28, 0x2A, 0x2F),
            primary: Rgba::from_rgb(0xB1, 0xC5, 0xFF),
            on_surface: Rgba::from_rgb(0xE2, 0xE2, 0xE9),
            on_surface_variant: Rgba::from_rgb(0xC5, 0xC6, 0xD0),
            outline: Rgba::from_rgb(0x8F, 0x90, 0x99),
            tertiary: Rgba::from_rgb(0xE0, 0xBB, 0xDD),
            on_tertiary: Rgba::from_rgb(0x41, 0x27, 0x42),
            error: Rgba::from_rgb(0xFF, 0xB4, 0xAB),
            bg_alpha: 0.65,
        }
    }
}

#[derive(Debug, Clone)]
pub struct CustomAction {
    pub name: String,
    pub description: String,
    pub icon: String,
    pub command: Vec<String>,
    pub enabled: bool,
    pub dangerous: bool,
}

#[derive(Debug, Clone)]
pub struct LauncherConfig {
    pub max_shown: usize,
    pub action_prefix: String,
    pub special_prefix: String,
    pub vim_keybinds: bool,
    pub enable_dangerous_actions: bool,
    pub terminal: Vec<String>,
    pub wallpaper_dir: PathBuf,
    pub favourite_apps: Vec<String>,
    pub hidden_apps: Vec<String>,
    pub custom_actions: Vec<CustomAction>,
    pub icon_theme: String,
    pub theme: Theme,
}

impl Default for LauncherConfig {
    fn default() -> Self {
        let home = home_dir();
        Self {
            max_shown: 10,
            action_prefix: ">".to_string(),
            special_prefix: "@".to_string(),
            vim_keybinds: false,
            enable_dangerous_actions: false,
            terminal: vec!["tilix".to_string()],
            wallpaper_dir: home.join("Imagenes/wallpapers"),
            favourite_apps: Vec::new(),
            hidden_apps: Vec::new(),
            custom_actions: Vec::new(),
            icon_theme: "Adwaita".to_string(),
            theme: Theme::default(),
        }
    }
}

#[derive(Deserialize, Default)]
struct ShellJson {
    launcher: Option<ShellLauncherJson>,
    general: Option<ShellGeneralJson>,
    paths: Option<ShellPathsJson>,
}

#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase")]
struct ShellLauncherJson {
    max_shown: Option<usize>,
    action_prefix: Option<String>,
    special_prefix: Option<String>,
    vim_keybinds: Option<bool>,
    enable_dangerous_actions: Option<bool>,
    favourite_apps: Option<Vec<String>>,
    hidden_apps: Option<Vec<String>>,
    actions: Option<Vec<ShellActionJson>>,
}

#[derive(Deserialize, Default)]
struct ShellActionJson {
    name: Option<String>,
    description: Option<String>,
    icon: Option<String>,
    command: Option<Vec<String>>,
    enabled: Option<bool>,
    dangerous: Option<bool>,
}

#[derive(Deserialize, Default)]
struct ShellGeneralJson {
    apps: Option<ShellAppsJson>,
}

#[derive(Deserialize, Default)]
struct ShellAppsJson {
    terminal: Option<Vec<String>>,
}

#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase")]
struct ShellPathsJson {
    wallpaper_dir: Option<String>,
}

#[derive(Deserialize, Default)]
struct End4ConfigJson {
    appearance: Option<End4AppearanceJson>,
}

#[derive(Deserialize, Default)]
struct End4AppearanceJson {
    transparency: Option<End4TransparencyJson>,
}

#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase")]
struct End4TransparencyJson {
    enable: Option<bool>,
    background_transparency: Option<f64>,
}

pub fn home_dir() -> PathBuf {
    env::var_os("HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("/home/maple"))
}

pub fn xdg_config_home() -> PathBuf {
    env::var_os("XDG_CONFIG_HOME")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| home_dir().join(".config"))
}

pub fn xdg_state_home() -> PathBuf {
    env::var_os("XDG_STATE_HOME")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| home_dir().join(".local/state"))
}

pub fn xdg_data_home() -> PathBuf {
    env::var_os("XDG_DATA_HOME")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| home_dir().join(".local/share"))
}

pub fn socket_path() -> PathBuf {
    let runtime = env::var_os("XDG_RUNTIME_DIR")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("/tmp"));
    runtime.join("maple-launcher.sock")
}

pub fn shell_json_path() -> PathBuf {
    xdg_config_home().join("caelestia/shell.json")
}

pub fn end4_config_path() -> PathBuf {
    xdg_config_home().join("illogical-impulse/config.json")
}

pub fn scss_colors_path() -> PathBuf {
    xdg_state_home().join("quickshell/user/generated/material_colors.scss")
}

pub fn apps_db_path() -> PathBuf {
    xdg_state_home().join("caelestia/apps.sqlite")
}

pub fn switchwall_script_path() -> PathBuf {
    xdg_config_home().join("quickshell/end4-pC/scripts/colors/switchwall.sh")
}

impl LauncherConfig {
    pub fn load() -> Self {
        let mut cfg = Self::default();
        cfg.load_shell_json(&shell_json_path());
        cfg.load_theme();
        cfg.icon_theme = detect_icon_theme();
        cfg
    }

    pub fn reload_theme(&mut self) {
        self.load_theme();
    }

    pub fn reload_shell(&mut self) {
        let mut fresh = Self::default();
        fresh.theme = self.theme.clone();
        fresh.icon_theme = detect_icon_theme();
        fresh.load_shell_json(&shell_json_path());
        *self = fresh;
        self.load_theme();
    }

    fn load_shell_json(&mut self, path: &Path) {
        let Ok(raw) = fs::read_to_string(path) else {
            return;
        };
        let Ok(parsed) = serde_json::from_str::<ShellJson>(&raw) else {
            return;
        };
        if let Some(l) = parsed.launcher {
            if let Some(m) = l.max_shown {
                self.max_shown = m.clamp(1, 20);
            }
            if let Some(p) = l.action_prefix.filter(|s| !s.is_empty()) {
                self.action_prefix = p;
            }
            if let Some(p) = l.special_prefix.filter(|s| !s.is_empty()) {
                self.special_prefix = p;
            }
            if let Some(v) = l.vim_keybinds {
                self.vim_keybinds = v;
            }
            if let Some(d) = l.enable_dangerous_actions {
                self.enable_dangerous_actions = d;
            }
            if let Some(favs) = l.favourite_apps {
                self.favourite_apps = favs;
            }
            if let Some(hidden) = l.hidden_apps {
                self.hidden_apps = hidden;
            }
            if let Some(actions) = l.actions {
                self.custom_actions = actions
                    .into_iter()
                    .filter_map(|a| {
                        Some(CustomAction {
                            name: a.name?,
                            description: a.description.unwrap_or_default(),
                            icon: a.icon.unwrap_or_else(|| "play_arrow".to_string()),
                            command: a.command.unwrap_or_default(),
                            enabled: a.enabled.unwrap_or(true),
                            dangerous: a.dangerous.unwrap_or(false),
                        })
                    })
                    .collect();
            }
        }
        if let Some(g) = parsed.general
            && let Some(apps) = g.apps
            && let Some(term) = apps.terminal.filter(|v| !v.is_empty())
        {
            self.terminal = term;
        }
        if let Some(p) = parsed.paths
            && let Some(wdir) = p.wallpaper_dir.filter(|s| !s.is_empty())
        {
            self.wallpaper_dir = PathBuf::from(expand_tilde(&wdir));
        }
    }

    fn load_theme(&mut self) {
        let mut theme = Theme::default();

        if let Ok(scss) = fs::read_to_string(scss_colors_path()) {
            let map = parse_scss_vars(&scss);
            if let Some(c) = map.get("surfaceContainer").and_then(|v| Rgba::from_hex(v)) {
                theme.surface_container = c;
            }
            if let Some(c) = map.get("surfaceContainerHigh").and_then(|v| Rgba::from_hex(v)) {
                theme.surface_container_high = c;
            }
            if let Some(c) = map.get("primary").and_then(|v| Rgba::from_hex(v)) {
                theme.primary = c;
            }
            if let Some(c) = map.get("onSurface").and_then(|v| Rgba::from_hex(v)) {
                theme.on_surface = c;
            }
            if let Some(c) = map.get("onSurfaceVariant").and_then(|v| Rgba::from_hex(v)) {
                theme.on_surface_variant = c;
            }
            if let Some(c) = map.get("outline").and_then(|v| Rgba::from_hex(v)) {
                theme.outline = c;
            }
            if let Some(c) = map.get("tertiary").and_then(|v| Rgba::from_hex(v)) {
                theme.tertiary = c;
            }
            if let Some(c) = map.get("onTertiary").and_then(|v| Rgba::from_hex(v)) {
                theme.on_tertiary = c;
            }
            if let Some(c) = map.get("error").and_then(|v| Rgba::from_hex(v)) {
                theme.error = c;
            }
        }

        if let Ok(raw) = fs::read_to_string(end4_config_path())
            && let Ok(cfg) = serde_json::from_str::<End4ConfigJson>(&raw)
            && let Some(app) = cfg.appearance
            && let Some(tr) = app.transparency
        {
            if tr.enable == Some(false) {
                theme.bg_alpha = 1.0;
            } else if let Some(bt) = tr.background_transparency {
                theme.bg_alpha = (1.0 - bt).clamp(0.82, 1.0);
            }
        }

        self.theme = theme;
    }
}

fn parse_scss_vars(content: &str) -> HashMap<String, String> {
    let mut map = HashMap::new();
    for line in content.lines() {
        let line = line.trim();
        if !line.starts_with('$') {
            continue;
        }
        if let Some((k, v)) = line[1..].split_once(':') {
            let val = v.trim().trim_end_matches(';').trim();
            map.insert(k.trim().to_string(), val.to_string());
        }
    }
    map
}

fn detect_icon_theme() -> String {
    let cfg_home = xdg_config_home();
    for rel in ["gtk-4.0/settings.ini", "gtk-3.0/settings.ini"] {
        if let Ok(content) = fs::read_to_string(cfg_home.join(rel)) {
            for line in content.lines() {
                let line = line.trim();
                if let Some(rest) = line.strip_prefix("gtk-icon-theme-name")
                    && let Some((_, val)) = rest.split_once('=')
                {
                    let name = val.trim().trim_matches('"');
                    if !name.is_empty() {
                        return name.to_string();
                    }
                }
            }
        }
    }
    "Papirus".to_string()
}

pub fn expand_tilde(path: &str) -> String {
    if let Some(rest) = path.strip_prefix("~/") {
        home_dir().join(rest).to_string_lossy().into_owned()
    } else if path == "~" {
        home_dir().to_string_lossy().into_owned()
    } else {
        path.to_string()
    }
}
