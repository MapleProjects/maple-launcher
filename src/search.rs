use crate::config::{LauncherConfig, switchwall_script_path};
use crate::desktop::{AppEntry, launch_isolated};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

#[derive(Debug, Clone)]
pub struct BuiltinAction {
    #[allow(dead_code)]
    pub id: String,
    pub name: String,
    pub desc: String,
    pub icon: String,
    pub kind: ActionKind,
    pub dangerous: bool,
}

#[derive(Debug, Clone)]
pub enum ActionKind {
    Autocomplete(String),
    Command(Vec<String>),
}

#[derive(Debug, Clone)]
pub enum ResultItem {
    App {
        app_idx: usize,
        name: String,
        sub: String,
        icon_name: String,
        is_fav: bool,
    },
    Action(BuiltinAction),
    Calc {
        expr: String,
        result: String,
    },
    Wallpaper {
        name: String,
        path: PathBuf,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SearchMode {
    Apps,
    Actions,
    Calc,
    Wallpaper,
}

pub fn detect_mode(query: &str, cfg: &LauncherConfig) -> SearchMode {
    let ap = &cfg.action_prefix;
    if let Some(rest) = query.strip_prefix(ap.as_str()) {
        if rest.starts_with("calc ") || rest == "calc" {
            SearchMode::Calc
        } else if rest.starts_with("wallpaper ") || rest == "wallpaper" {
            SearchMode::Wallpaper
        } else {
            SearchMode::Actions
        }
    } else {
        SearchMode::Apps
    }
}

pub fn default_actions(cfg: &LauncherConfig) -> Vec<BuiltinAction> {
    let mut list = vec![
        BuiltinAction {
            id: "calc".into(),
            name: "Calculator".into(),
            desc: "Do simple math equations (powered by Qalculate)".into(),
            icon: "calculate".into(),
            kind: ActionKind::Autocomplete("calc".into()),
            dangerous: false,
        },
        BuiltinAction {
            id: "wallpaper".into(),
            name: "Wallpaper".into(),
            desc: "Change the current wallpaper".into(),
            icon: "image".into(),
            kind: ActionKind::Autocomplete("wallpaper".into()),
            dangerous: false,
        },
        BuiltinAction {
            id: "lock".into(),
            name: "Lock".into(),
            desc: "Lock the current session".into(),
            icon: "lock".into(),
            kind: ActionKind::Command(vec!["loginctl".into(), "lock-session".into()]),
            dangerous: false,
        },
        BuiltinAction {
            id: "suspend".into(),
            name: "Suspend".into(),
            desc: "Suspend the computer".into(),
            icon: "bedtime".into(),
            kind: ActionKind::Command(vec!["systemctl".into(), "suspend".into()]),
            dangerous: true,
        },
        BuiltinAction {
            id: "logout".into(),
            name: "Logout".into(),
            desc: "Log out of the current session".into(),
            icon: "logout".into(),
            kind: ActionKind::Command(vec!["hyprctl".into(), "dispatch".into(), "exit".into()]),
            dangerous: true,
        },
        BuiltinAction {
            id: "reboot".into(),
            name: "Reboot".into(),
            desc: "Restart the computer".into(),
            icon: "restart_alt".into(),
            kind: ActionKind::Command(vec!["systemctl".into(), "reboot".into()]),
            dangerous: true,
        },
        BuiltinAction {
            id: "shutdown".into(),
            name: "Shutdown".into(),
            desc: "Shut down the computer".into(),
            icon: "power_settings_new".into(),
            kind: ActionKind::Command(vec!["systemctl".into(), "poweroff".into()]),
            dangerous: true,
        },
    ];

    for custom in &cfg.custom_actions {
        if !custom.enabled {
            continue;
        }
        let kind = if custom.command.first().map(|s| s.as_str()) == Some("autocomplete")
            && custom.command.len() > 1
        {
            ActionKind::Autocomplete(custom.command[1].clone())
        } else {
            ActionKind::Command(custom.command.clone())
        };
        list.push(BuiltinAction {
            id: custom.name.to_lowercase(),
            name: custom.name.clone(),
            desc: custom.description.clone(),
            icon: custom.icon.clone(),
            kind,
            dangerous: custom.dangerous,
        });
    }

    list
        .into_iter()
        .filter(|a| cfg.enable_dangerous_actions || !a.dangerous)
        .collect()
}

pub fn scan_wallpapers(dir: &Path) -> Vec<(String, PathBuf)> {
    let mut out = Vec::new();
    let Ok(rd) = fs::read_dir(dir) else {
        return out;
    };
    for entry in rd.flatten() {
        let p = entry.path();
        if p.is_file() {
            let ext = p
                .extension()
                .and_then(|e| e.to_str())
                .map(|s| s.to_ascii_lowercase())
                .unwrap_or_default();
            if matches!(ext.as_str(), "jpg" | "jpeg" | "png" | "webp")
                && let Some(name) = p.file_name().and_then(|n| n.to_str())
            {
                out.push((name.to_string(), p));
            }
        }
    }
    out.sort_by(|a, b| a.0.to_lowercase().cmp(&b.0.to_lowercase()));
    out
}

pub fn search_apps(query: &str, apps: &[AppEntry], cfg: &LauncherConfig) -> Vec<ResultItem> {
    let sp = &cfg.special_prefix;
    let alt = ":";

    let (field, needle) = parse_special_query(query, sp)
        .or_else(|| parse_special_query(query, alt))
        .unwrap_or((FieldKind::Name, query.trim()));

    let mut scored: Vec<(i64, usize)> = Vec::new();
    let needle_low = needle.to_lowercase();

    for (idx, app) in apps.iter().enumerate() {
        if matches!(field, FieldKind::Terminal) && !app.run_in_terminal {
            continue;
        }
        let target = match field {
            FieldKind::Name | FieldKind::Terminal => &app.name,
            FieldKind::Id => &app.id,
            FieldKind::Categories => &app.categories,
            FieldKind::Comment => &app.comment,
            FieldKind::Exec => &app.exec_raw,
            FieldKind::WmClass => &app.startup_wm_class,
            FieldKind::Generic => &app.generic_name,
            FieldKind::Keywords => &app.keywords,
        };

        if needle_low.is_empty() {
            let base = app.frequency * 50 + if app.is_favourite { 10_000 } else { 0 };
            scored.push((base, idx));
            continue;
        }

        let mut score = fuzzy_score(&needle_low, &target.to_lowercase());
        // Also allow matching app name as secondary signal for special field queries
        if score == i64::MIN && !matches!(field, FieldKind::Name) {
            score = fuzzy_score(&needle_low, &app.name.to_lowercase()).saturating_sub(200);
        }
        if score != i64::MIN {
            let total = score + app.frequency.min(500) * 8 + if app.is_favourite { 400 } else { 0 };
            scored.push((total, idx));
        }
    }

    scored.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));

    scored
        .into_iter()
        .map(|(_, idx)| {
            let a = &apps[idx];
            let sub = if !a.comment.is_empty() {
                a.comment.clone()
            } else if !a.generic_name.is_empty() {
                a.generic_name.clone()
            } else {
                a.id.clone()
            };
            ResultItem::App {
                app_idx: idx,
                name: a.name.clone(),
                sub,
                icon_name: a.icon_name.clone(),
                is_fav: a.is_favourite,
            }
        })
        .collect()
}

pub fn search_actions(query: &str, actions: &[BuiltinAction], cfg: &LauncherConfig) -> Vec<ResultItem> {
    let needle = query
        .strip_prefix(cfg.action_prefix.as_str())
        .unwrap_or(query)
        .trim()
        .to_lowercase();

    let mut scored: Vec<(i64, usize)> = Vec::new();
    for (idx, a) in actions.iter().enumerate() {
        if needle.is_empty() {
            scored.push((0, idx));
            continue;
        }
        let s1 = fuzzy_score(&needle, &a.name.to_lowercase());
        let s2 = fuzzy_score(&needle, &a.desc.to_lowercase()).saturating_sub(100);
        let best = s1.max(s2);
        if best != i64::MIN {
            scored.push((best, idx));
        }
    }
    scored.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
    scored
        .into_iter()
        .map(|(_, i)| ResultItem::Action(actions[i].clone()))
        .collect()
}

pub fn search_wallpapers(
    query: &str,
    wallpapers: &[(String, PathBuf)],
    cfg: &LauncherConfig,
) -> Vec<ResultItem> {
    let rest = query
        .strip_prefix(cfg.action_prefix.as_str())
        .unwrap_or(query);
    let needle = rest
        .strip_prefix("wallpaper")
        .unwrap_or(rest)
        .trim()
        .to_lowercase();

    let mut out = Vec::new();
    for (name, path) in wallpapers {
        if needle.is_empty() || fuzzy_score(&needle, &name.to_lowercase()) != i64::MIN {
            out.push(ResultItem::Wallpaper {
                name: name.clone(),
                path: path.clone(),
            });
        }
    }
    out
}

pub fn eval_qalc(expr: &str) -> String {
    let expr = expr.trim();
    if expr.is_empty() {
        return String::new();
    }
    let Ok(output) = Command::new("qalc")
        .args(["-t", expr])
        .stdin(Stdio::null())
        .output()
    else {
        return "qalc unavailable".to_string();
    };
    String::from_utf8_lossy(&output.stdout).trim().to_string()
}

pub fn copy_to_clipboard(text: &str) {
    if text.is_empty() {
        return;
    }
    let txt = text.to_string();
    std::thread::spawn(move || {
        if let Ok(mut child) = Command::new("wl-copy").arg(&txt).spawn() {
            let _ = child.wait();
        }
    });
}

pub fn apply_wallpaper(path: &Path) {
    let script = switchwall_script_path();
    let img = path.to_string_lossy().into_owned();
    if script.is_file() {
        launch_isolated(
            &[
                script.to_string_lossy().into_owned(),
                "--image".to_string(),
                img,
            ],
            None,
        );
    }
}

#[derive(Copy, Clone)]
enum FieldKind {
    Name,
    Id,
    Categories,
    Comment,
    Exec,
    WmClass,
    Generic,
    Keywords,
    Terminal,
}

fn parse_special_query<'a>(query: &'a str, prefix: &str) -> Option<(FieldKind, &'a str)> {
    let rest = query.strip_prefix(prefix)?;
    if let Some(q) = rest.strip_prefix("i ") {
        Some((FieldKind::Id, q.trim()))
    } else if let Some(q) = rest.strip_prefix("c ") {
        Some((FieldKind::Categories, q.trim()))
    } else if let Some(q) = rest.strip_prefix("d ") {
        Some((FieldKind::Comment, q.trim()))
    } else if let Some(q) = rest.strip_prefix("e ") {
        Some((FieldKind::Exec, q.trim()))
    } else if let Some(q) = rest.strip_prefix("w ") {
        Some((FieldKind::WmClass, q.trim()))
    } else if let Some(q) = rest.strip_prefix("g ") {
        Some((FieldKind::Generic, q.trim()))
    } else if let Some(q) = rest.strip_prefix("k ") {
        Some((FieldKind::Keywords, q.trim()))
    } else if let Some(q) = rest.strip_prefix("t ") {
        Some((FieldKind::Terminal, q.trim()))
    } else {
        None
    }
}

pub fn fuzzy_score(needle: &str, haystack: &str) -> i64 {
    if needle.is_empty() {
        return 0;
    }
    if haystack == needle {
        return 10_000;
    }
    if haystack.starts_with(needle) {
        return 7_500 - (haystack.len() as i64);
    }
    if let Some(pos) = haystack.find(needle) {
        let boundary = pos == 0
            || haystack
                .as_bytes()
                .get(pos.wrapping_sub(1))
                .is_some_and(|b| !b.is_ascii_alphanumeric());
        return (if boundary { 5_500 } else { 3_500 }) - (pos as i64 * 10);
    }

    // Subsequence fuzzy match
    let mut n_chars = needle.chars().peekable();
    let mut score: i64 = 0;
    let mut consecutive = 0i64;
    let mut prev_boundary = true;

    for h_ch in haystack.chars() {
        if let Some(&n_ch) = n_chars.peek()
            && h_ch == n_ch
        {
            n_chars.next();
            consecutive += 1;
            score += 40 + consecutive * 25 + if prev_boundary { 50 } else { 0 };
        } else {
            consecutive = 0;
            score -= 2;
        }
        prev_boundary = !h_ch.is_alphanumeric();
    }

    if n_chars.peek().is_none() {
        score
    } else {
        i64::MIN
    }
}
