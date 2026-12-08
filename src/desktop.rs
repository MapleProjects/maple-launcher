use crate::config::{LauncherConfig, xdg_data_home};
use crate::sqlite_db::AppDb;
use crate::svg_icon::{decode_raster_to_surface, render_svg_to_surface};
use pangocairo::cairo::ImageSurface;
use std::collections::{HashMap, HashSet};
use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::thread;

#[derive(Debug, Clone)]
pub struct AppEntry {
    pub id: String,
    pub name: String,
    pub generic_name: String,
    pub comment: String,
    pub categories: String,
    pub keywords: String,
    pub startup_wm_class: String,
    pub exec_raw: String,
    pub command: Vec<String>,
    pub working_dir: Option<String>,
    pub run_in_terminal: bool,
    pub icon_name: String,
    pub frequency: i64,
    pub is_favourite: bool,
}

pub struct AppRegistry {
    pub apps: Vec<AppEntry>,
    pub db: Option<AppDb>,
    icon_resolver: IconResolver,
    icon_surfaces: HashMap<String, Option<ImageSurface>>,
}

impl AppRegistry {
    pub fn load(cfg: &LauncherConfig, db_path: &Path) -> Self {
        let db = AppDb::open(db_path);
        let freqs = db.as_ref().map(|d| d.load_frequencies()).unwrap_or_default();
        let apps = scan_desktop_entries(cfg, &freqs);
        let icon_resolver = IconResolver::new(&cfg.icon_theme);
        Self {
            apps,
            db,
            icon_resolver,
            icon_surfaces: HashMap::new(),
        }
    }

    pub fn reload(&mut self, cfg: &LauncherConfig) {
        let freqs = self
            .db
            .as_ref()
            .map(|d| d.load_frequencies())
            .unwrap_or_default();
        self.apps = scan_desktop_entries(cfg, &freqs);
        self.icon_resolver = IconResolver::new(&cfg.icon_theme);
        self.icon_surfaces.clear();
    }

    pub fn get_icon_surface(&mut self, icon_name: &str, size: i32) -> Option<&ImageSurface> {
        if icon_name.is_empty() {
            return None;
        }
        let key = format!("{icon_name}@{size}");
        if !self.icon_surfaces.contains_key(&key) {
            if self.icon_surfaces.len() > 160 {
                self.icon_surfaces.clear();
            }
            let surf = self
                .icon_resolver
                .resolve(icon_name)
                .and_then(|path| load_icon_surface(&path, size));
            self.icon_surfaces.insert(key.clone(), surf);
        }
        self.icon_surfaces.get(&key).and_then(|o| o.as_ref())
    }

    pub fn launch(&mut self, app_idx: usize, cfg: &LauncherConfig) {
        let Some(app) = self.apps.get_mut(app_idx) else {
            return;
        };
        app.frequency += 1;
        let id = app.id.clone();
        let cmd = app.command.clone();
        let work_dir = app.working_dir.clone();
        let in_term = app.run_in_terminal;

        if let Some(db) = &self.db {
            db.increment_frequency(&id);
        }
        if cmd.is_empty() {
            return;
        }

        if in_term {
            let mut full = cfg.terminal.clone();
            if full.is_empty() {
                full.push("tilix".to_string());
            }
            full.push("-e".to_string());
            full.extend(cmd);
            launch_isolated(&full, work_dir.as_deref());
        } else {
            launch_isolated(&cmd, work_dir.as_deref());
        }
    }
}

pub fn launch_isolated(command: &[String], working_dir: Option<&str>) {
    if command.is_empty() {
        return;
    }
    let cmd = command.to_vec();
    let wd = working_dir
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned);

    thread::spawn(move || {
        let mut proc = Command::new("systemd-run");
        proc.args(["--user", "--collect", "--quiet", "--slice=app.slice"]);
        if let Some(ref dir) = wd {
            proc.arg(format!("--working-directory={dir}"));
        }
        proc.arg("--");
        proc.args(&cmd);
        proc.stdin(Stdio::null());
        proc.stdout(Stdio::null());
        proc.stderr(Stdio::null());

        if let Ok(mut child) = proc.spawn() {
            let _ = child.wait();
        } else {
            let mut fallback = Command::new(&cmd[0]);
            fallback.args(&cmd[1..]);
            if let Some(ref dir) = wd {
                fallback.current_dir(dir);
            }
            fallback.stdin(Stdio::null());
            fallback.stdout(Stdio::null());
            fallback.stderr(Stdio::null());
            if let Ok(mut child) = fallback.spawn() {
                let _ = child.wait();
            }
        }
    });
}

fn load_icon_surface(path: &Path, size: i32) -> Option<ImageSurface> {
    let ext = path
        .extension()
        .and_then(|s| s.to_str())
        .map(|s| s.to_ascii_lowercase())
        .unwrap_or_default();
    if ext == "svg" || ext == "svgz" {
        render_svg_to_surface(path, size)
    } else {
        decode_raster_to_surface(path, size, size)
    }
}

fn app_directories() -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    let data_home = xdg_data_home();
    dirs.push(data_home.join("applications"));
    dirs.push(data_home.join("flatpak/exports/share/applications"));

    let data_dirs = env::var("XDG_DATA_DIRS")
        .unwrap_or_else(|_| "/usr/local/share:/usr/share".to_string());
    for base in data_dirs.split(':').filter(|s| !s.is_empty()) {
        dirs.push(PathBuf::from(base).join("applications"));
    }
    dirs.push(PathBuf::from("/var/lib/flatpak/exports/share/applications"));
    dirs
}

fn scan_desktop_entries(cfg: &LauncherConfig, freqs: &HashMap<String, i64>) -> Vec<AppEntry> {
    let lang = env::var("LC_MESSAGES")
        .or_else(|_| env::var("LANG"))
        .unwrap_or_default();
    let lang_short = lang.split(['.', '_']).next().unwrap_or("").to_string();

    let mut seen_ids = HashSet::new();
    let mut entries = Vec::new();

    for dir in app_directories() {
        if !dir.is_dir() {
            continue;
        }
        let mut files = Vec::new();
        collect_desktop_files(&dir, &dir, &mut files);
        for (id, path) in files {
            if !seen_ids.insert(id.clone()) {
                continue;
            }
            if cfg.hidden_apps.iter().any(|h| h == &id) {
                continue;
            }
            if let Some(entry) = parse_desktop_file(&id, &path, &lang_short, freqs, &cfg.favourite_apps) {
                entries.push(entry);
            }
        }
    }

    entries.sort_by(|a, b| {
        b.frequency
            .cmp(&a.frequency)
            .then_with(|| b.is_favourite.cmp(&a.is_favourite))
            .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
    });
    entries
}

fn collect_desktop_files(root: &Path, dir: &Path, out: &mut Vec<(String, PathBuf)>) {
    let Ok(rd) = fs::read_dir(dir) else {
        return;
    };
    for item in rd.flatten() {
        let path = item.path();
        if path.is_dir() {
            collect_desktop_files(root, &path, out);
        } else if path.extension().and_then(|e| e.to_str()) == Some("desktop")
            && let Ok(rel) = path.strip_prefix(root)
        {
            let rel_str = rel.to_string_lossy();
            let id = rel_str
                .strip_suffix(".desktop")
                .unwrap_or(&rel_str)
                .replace('/', "-");
            out.push((id, path));
        }
    }
}

fn parse_desktop_file(
    id: &str,
    path: &Path,
    lang: &str,
    freqs: &HashMap<String, i64>,
    favourites: &[String],
) -> Option<AppEntry> {
    let content = fs::read_to_string(path).ok()?;
    let mut in_desktop_entry = false;

    let mut entry_type = String::new();
    let mut name = String::new();
    let mut name_loc = String::new();
    let mut generic_name = String::new();
    let mut generic_loc = String::new();
    let mut comment = String::new();
    let mut comment_loc = String::new();
    let mut categories = String::new();
    let mut keywords = String::new();
    let mut startup_wm_class = String::new();
    let mut exec_raw = String::new();
    let mut icon_name = String::new();
    let mut working_dir = None;
    let mut run_in_terminal = false;
    let mut no_display = false;
    let mut hidden = false;
    let mut only_show_in = String::new();
    let mut not_show_in = String::new();
    let mut try_exec = String::new();

    for raw_line in content.lines() {
        let line = raw_line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if line.starts_with('[') && line.ends_with(']') {
            if in_desktop_entry {
                break;
            }
            in_desktop_entry = line == "[Desktop Entry]";
            continue;
        }
        if !in_desktop_entry {
            continue;
        }
        let Some((key, val)) = line.split_once('=') else {
            continue;
        };
        let key = key.trim();
        let val = val.trim();

        match key {
            "Type" => entry_type = val.to_string(),
            "Name" => name = val.to_string(),
            "GenericName" => generic_name = val.to_string(),
            "Comment" => comment = val.to_string(),
            "Categories" => categories = val.replace(';', " "),
            "Keywords" => keywords = val.replace(';', " "),
            "StartupWMClass" => startup_wm_class = val.to_string(),
            "Exec" => exec_raw = val.to_string(),
            "Icon" => icon_name = val.to_string(),
            "Path" => {
                if !val.is_empty() {
                    working_dir = Some(val.to_string());
                }
            }
            "Terminal" => run_in_terminal = val.eq_ignore_ascii_case("true"),
            "NoDisplay" => no_display = val.eq_ignore_ascii_case("true"),
            "Hidden" => hidden = val.eq_ignore_ascii_case("true"),
            "OnlyShowIn" => only_show_in = val.to_string(),
            "NotShowIn" => not_show_in = val.to_string(),
            "TryExec" => try_exec = val.to_string(),
            k if !lang.is_empty() && k.starts_with("Name[") => {
                let loc = &k[5..k.len().saturating_sub(1)];
                if loc == lang || loc.starts_with(&format!("{lang}_")) {
                    name_loc = val.to_string();
                }
            }
            k if !lang.is_empty() && k.starts_with("GenericName[") => {
                let loc = &k[12..k.len().saturating_sub(1)];
                if loc == lang || loc.starts_with(&format!("{lang}_")) {
                    generic_loc = val.to_string();
                }
            }
            k if !lang.is_empty() && k.starts_with("Comment[") => {
                let loc = &k[8..k.len().saturating_sub(1)];
                if loc == lang || loc.starts_with(&format!("{lang}_")) {
                    comment_loc = val.to_string();
                }
            }
            _ => {}
        }
    }

    if entry_type != "Application" || no_display || hidden || name.is_empty() || exec_raw.is_empty() {
        return None;
    }
    if !only_show_in.is_empty()
        && !only_show_in
            .split(';')
            .any(|s| s.eq_ignore_ascii_case("Hyprland") || s.eq_ignore_ascii_case("wlroots"))
    {
        return None;
    }
    if !not_show_in.is_empty()
        && not_show_in
            .split(';')
            .any(|s| s.eq_ignore_ascii_case("Hyprland"))
    {
        return None;
    }
    if !try_exec.is_empty() && !command_exists(&try_exec) {
        return None;
    }

    let final_name = if !name_loc.is_empty() { name_loc } else { name };
    let final_generic = if !generic_loc.is_empty() {
        generic_loc
    } else {
        generic_name
    };
    let final_comment = if !comment_loc.is_empty() {
        comment_loc
    } else {
        comment
    };

    let command = parse_exec(&exec_raw, &final_name, &icon_name);
    if command.is_empty() {
        return None;
    }

    let frequency = freqs.get(id).copied().unwrap_or(0);
    let is_favourite = favourites.iter().any(|f| f == id);

    Some(AppEntry {
        id: id.to_string(),
        name: final_name,
        generic_name: final_generic,
        comment: final_comment,
        categories,
        keywords,
        startup_wm_class,
        exec_raw,
        command,
        working_dir,
        run_in_terminal,
        icon_name,
        frequency,
        is_favourite,
    })
}

fn command_exists(bin: &str) -> bool {
    let p = Path::new(bin);
    if p.is_absolute() {
        return p.exists();
    }
    let path_env = env::var("PATH").unwrap_or_default();
    path_env.split(':').any(|dir| Path::new(dir).join(bin).is_file())
}

fn parse_exec(raw: &str, app_name: &str, icon_name: &str) -> Vec<String> {
    let mut tokens = Vec::new();
    let mut cur = String::new();
    let mut quote: Option<char> = None;
    let mut chars = raw.chars().peekable();

    while let Some(c) = chars.next() {
        match quote {
            Some(q) => {
                if c == q {
                    quote = None;
                } else if c == '\\' && q == '"' {
                    if let Some(next) = chars.next() {
                        cur.push(next);
                    }
                } else {
                    cur.push(c);
                }
            }
            None => match c {
                '\'' | '"' => quote = Some(c),
                '\\' => {
                    if let Some(next) = chars.next() {
                        cur.push(next);
                    }
                }
                c if c.is_whitespace() => {
                    if !cur.is_empty() {
                        tokens.push(std::mem::take(&mut cur));
                    }
                }
                _ => cur.push(c),
            },
        }
    }
    if !cur.is_empty() {
        tokens.push(cur);
    }

    let mut out = Vec::with_capacity(tokens.len());
    for tok in tokens {
        match tok.as_str() {
            "%f" | "%F" | "%u" | "%U" | "%d" | "%D" | "%n" | "%N" | "%v" | "%m" | "%k" => {}
            "%c" => out.push(app_name.to_string()),
            "%i" => {
                if !icon_name.is_empty() {
                    out.push("--icon".to_string());
                    out.push(icon_name.to_string());
                }
            }
            _ => {
                let cleaned = tok
                    .replace("%%", "%")
                    .replace("%f", "")
                    .replace("%F", "")
                    .replace("%u", "")
                    .replace("%U", "");
                if !cleaned.is_empty() {
                    out.push(cleaned);
                }
            }
        }
    }
    out
}

struct IconResolver {
    search_roots: Vec<PathBuf>,
    path_cache: HashMap<String, Option<PathBuf>>,
}

impl IconResolver {
    fn new(theme_name: &str) -> Self {
        let mut bases = Vec::new();
        let data_home = xdg_data_home();
        bases.push(data_home.join("icons"));
        bases.push(crate::config::home_dir().join(".icons"));
        let data_dirs = env::var("XDG_DATA_DIRS")
            .unwrap_or_else(|_| "/usr/local/share:/usr/share".to_string());
        for d in data_dirs.split(':').filter(|s| !s.is_empty()) {
            bases.push(PathBuf::from(d).join("icons"));
        }

        let mut theme_order = vec![theme_name.to_string()];
        for fallback in ["Papirus", "Papirus-Dark", "Tela", "breeze", "Adwaita", "hicolor"] {
            if !theme_order.iter().any(|t| t.eq_ignore_ascii_case(fallback)) {
                theme_order.push(fallback.to_string());
            }
        }

        let subdirs = [
            "scalable/apps",
            "48x48/apps",
            "64x64/apps",
            "128x128/apps",
            "256x256/apps",
            "32x32/apps",
            "apps/scalable",
            "apps/48",
            "apps/64",
            "apps/128",
            "scalable/categories",
            "48x48/categories",
            "scalable/places",
            "48x48/places",
            "symbolic/apps",
        ];

        let mut search_roots = Vec::new();
        for theme in &theme_order {
            for base in &bases {
                let tdir = base.join(theme);
                if !tdir.is_dir() {
                    continue;
                }
                for sub in &subdirs {
                    let candidate = tdir.join(sub);
                    if candidate.is_dir() {
                        search_roots.push(candidate);
                    }
                }
            }
        }
        search_roots.push(PathBuf::from("/usr/share/pixmaps"));
        search_roots.push(data_home.join("pixmaps"));

        Self {
            search_roots,
            path_cache: HashMap::new(),
        }
    }

    fn resolve(&mut self, icon: &str) -> Option<PathBuf> {
        if let Some(cached) = self.path_cache.get(icon) {
            return cached.clone();
        }
        let found = self.resolve_uncached(icon);
        self.path_cache.insert(icon.to_string(), found.clone());
        found
    }

    fn resolve_uncached(&self, icon: &str) -> Option<PathBuf> {
        let trimmed = icon.strip_prefix("file://").unwrap_or(icon);
        let p = Path::new(trimmed);
        if p.is_absolute() && p.is_file() {
            return Some(p.to_path_buf());
        }
        let stem = trimmed
            .strip_suffix(".png")
            .or_else(|| trimmed.strip_suffix(".svg"))
            .or_else(|| trimmed.strip_suffix(".xpm"))
            .unwrap_or(trimmed);

        for root in &self.search_roots {
            for ext in ["svg", "png", "svgz"] {
                let cand = root.join(format!("{stem}.{ext}"));
                if cand.is_file() {
                    return Some(cand);
                }
            }
        }
        None
    }
}
