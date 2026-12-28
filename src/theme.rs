use notify::{Event, EventKind, RecursiveMode, Watcher};
use ratatui::style::Color;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use tokio::sync::broadcast;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ThemePalette {
    pub name: String,
    pub mode: String, // "dark" | "light" | "high-contrast"
    pub background: String,
    pub dark_background: String,
    pub darker_background: String,
    pub lighter_background: String,
    pub foreground: String,
    pub dark_foreground: String,
    pub light_foreground: String,
    pub bright_foreground: String,
    pub accent: String,
    pub selection: String,
    pub muted: String,
    pub red: String,
    pub yellow: String,
    pub orange: String,
    pub green: String,
    pub cyan: String,
    pub blue: String,
    pub magenta: String,
    pub brown: String,
    pub source: String,
}

impl ThemePalette {
    pub fn tokyo_night() -> Self {
        Self {
            name: "omarchy-tokyo-night".into(),
            mode: "dark".into(),
            background: "#1a1b26".into(),
            dark_background: "#16161e".into(),
            darker_background: "#13141c".into(),
            lighter_background: "#24283b".into(),
            foreground: "#c0caf5".into(),
            dark_foreground: "#565f89".into(),
            light_foreground: "#a9b1d6".into(),
            bright_foreground: "#ffffff".into(),
            accent: "#7aa2f7".into(),
            selection: "#283457".into(),
            muted: "#565f89".into(),
            red: "#f7768e".into(),
            yellow: "#e0af68".into(),
            orange: "#ff9e64".into(),
            green: "#9ece6a".into(),
            cyan: "#7dcfff".into(),
            blue: "#7aa2f7".into(),
            magenta: "#bb9af7".into(),
            brown: "#cfc9c2".into(),
            source: "preset:omarchy-tokyo-night".into(),
        }
    }

    pub fn gruvbox() -> Self {
        Self {
            name: "omarchy-gruvbox".into(),
            mode: "dark".into(),
            background: "#282828".into(),
            dark_background: "#1d2021".into(),
            darker_background: "#141617".into(),
            lighter_background: "#3c3836".into(),
            foreground: "#ebdbb2".into(),
            dark_foreground: "#928374".into(),
            light_foreground: "#d5c4a1".into(),
            bright_foreground: "#fbf1c7".into(),
            accent: "#83a598".into(),
            selection: "#504945".into(),
            muted: "#928374".into(),
            red: "#fb4934".into(),
            yellow: "#fabd2f".into(),
            orange: "#fe8019".into(),
            green: "#b8bb26".into(),
            cyan: "#8ec07c".into(),
            blue: "#83a598".into(),
            magenta: "#d3869b".into(),
            brown: "#d65d0e".into(),
            source: "preset:omarchy-gruvbox".into(),
        }
    }

    pub fn catppuccin() -> Self {
        Self {
            name: "omarchy-catppuccin".into(),
            mode: "dark".into(),
            background: "#1e1e2e".into(),
            dark_background: "#181825".into(),
            darker_background: "#11111b".into(),
            lighter_background: "#313244".into(),
            foreground: "#cdd6f4".into(),
            dark_foreground: "#6c7086".into(),
            light_foreground: "#bac2de".into(),
            bright_foreground: "#ffffff".into(),
            accent: "#89b4fa".into(),
            selection: "#45475a".into(),
            muted: "#6c7086".into(),
            red: "#f38ba8".into(),
            yellow: "#f9e2af".into(),
            orange: "#fab387".into(),
            green: "#a6e3a1".into(),
            cyan: "#89dceb".into(),
            blue: "#89b4fa".into(),
            magenta: "#cba6f7".into(),
            brown: "#f2cdcd".into(),
            source: "preset:omarchy-catppuccin".into(),
        }
    }

    pub fn dark() -> Self {
        Self {
            name: "dark".into(),
            mode: "dark".into(),
            background: "#111418".into(),
            dark_background: "#0b0e11".into(),
            darker_background: "#080a0d".into(),
            lighter_background: "#1b2028".into(),
            foreground: "#e6edf3".into(),
            dark_foreground: "#8b949e".into(),
            light_foreground: "#c9d1d9".into(),
            bright_foreground: "#ffffff".into(),
            accent: "#58a6ff".into(),
            selection: "#263344".into(),
            muted: "#8b949e".into(),
            red: "#f85149".into(),
            yellow: "#d29922".into(),
            orange: "#f0883e".into(),
            green: "#3fb950".into(),
            cyan: "#39c5cf".into(),
            blue: "#58a6ff".into(),
            magenta: "#bc8cff".into(),
            brown: "#a371f7".into(),
            source: "preset:dark".into(),
        }
    }

    pub fn light() -> Self {
        Self {
            name: "light".into(),
            mode: "light".into(),
            background: "#f6f3ee".into(),
            dark_background: "#ede8e0".into(),
            darker_background: "#e3ddd3".into(),
            lighter_background: "#ffffff".into(),
            foreground: "#1c1917".into(),
            dark_foreground: "#57534e".into(),
            light_foreground: "#44403c".into(),
            bright_foreground: "#000000".into(),
            accent: "#1d4ed8".into(),
            selection: "#dbeafe".into(),
            muted: "#6b6560".into(),
            red: "#b91c1c".into(),
            yellow: "#a16207".into(),
            orange: "#c2410c".into(),
            green: "#15803d".into(),
            cyan: "#0e7490".into(),
            blue: "#1d4ed8".into(),
            magenta: "#7e22ce".into(),
            brown: "#78350f".into(),
            source: "preset:light".into(),
        }
    }

    pub fn high_contrast() -> Self {
        Self {
            name: "high-contrast".into(),
            mode: "high-contrast".into(),
            background: "#000000".into(),
            dark_background: "#000000".into(),
            darker_background: "#000000".into(),
            lighter_background: "#121212".into(),
            foreground: "#ffffff".into(),
            dark_foreground: "#d4d4d4".into(),
            light_foreground: "#f5f5f5".into(),
            bright_foreground: "#ffffff".into(),
            accent: "#ffd400".into(),
            selection: "#333300".into(),
            muted: "#cccccc".into(),
            red: "#ff5555".into(),
            yellow: "#ffff55".into(),
            orange: "#ffaa00".into(),
            green: "#55ff55".into(),
            cyan: "#55ffff".into(),
            blue: "#55aaff".into(),
            magenta: "#ff55ff".into(),
            brown: "#ffaa55".into(),
            source: "preset:high-contrast".into(),
        }
    }

    /// Terminal ANSI fallback palette used by the TUI on non-Omarchy systems when
    /// "Follow Omarchy Theme" is selected and no colors.toml is present.
    pub fn terminal_ansi() -> Self {
        Self {
            name: "terminal-ansi".into(),
            mode: "dark".into(),
            background: "ansi:reset".into(),
            dark_background: "ansi:reset".into(),
            darker_background: "ansi:reset".into(),
            lighter_background: "ansi:dark_gray".into(),
            foreground: "ansi:reset".into(),
            dark_foreground: "ansi:dark_gray".into(),
            light_foreground: "ansi:gray".into(),
            bright_foreground: "ansi:white".into(),
            accent: "ansi:blue".into(),
            selection: "ansi:dark_gray".into(),
            muted: "ansi:dark_gray".into(),
            red: "ansi:red".into(),
            yellow: "ansi:yellow".into(),
            orange: "ansi:yellow".into(),
            green: "ansi:green".into(),
            cyan: "ansi:cyan".into(),
            blue: "ansi:blue".into(),
            magenta: "ansi:magenta".into(),
            brown: "ansi:yellow".into(),
            source: "terminal:ansi".into(),
        }
    }

    /// Parses Omarchy `quattro` named keys directly from `colors.toml`.
    pub fn from_omarchy_toml(toml_str: &str, theme_name: Option<String>, source: String) -> Self {
        let mut p = Self::tokyo_night();
        p.name = theme_name.unwrap_or_else(|| "omarchy".into());
        p.source = source;

        let parsed: toml::Value = match toml::from_str(toml_str) {
            Ok(v) => v,
            Err(_) => return p,
        };
        let mut flat: HashMap<String, String> = HashMap::new();
        if let Some(tbl) = parsed.as_table() {
            for (k, v) in tbl {
                if let Some(s) = v.as_str() {
                    flat.insert(k.to_ascii_lowercase(), s.to_string());
                } else if let Some(sub) = v.as_table() {
                    for (sk, sv) in sub {
                        if let Some(s) = sv.as_str() {
                            flat.insert(sk.to_ascii_lowercase(), s.to_string());
                        }
                    }
                }
            }
        }

        let pick = |keys: &[&str], fallback: &str| -> String {
            for k in keys {
                if let Some(v) = flat.get(*k) {
                    return v.clone();
                }
            }
            fallback.to_string()
        };

        p.mode = pick(&["mode"], &p.mode);
        p.background = pick(&["background", "color0"], &p.background);
        p.dark_background = pick(&["dark_background", "background"], &p.dark_background);
        p.darker_background = pick(&["darker_background", "dark_background", "background"], &p.darker_background);
        p.lighter_background = pick(&["lighter_background", "selection", "background"], &p.lighter_background);
        p.foreground = pick(&["foreground", "color7"], &p.foreground);
        p.dark_foreground = pick(&["dark_foreground", "muted"], &p.dark_foreground);
        p.light_foreground = pick(&["light_foreground", "foreground"], &p.light_foreground);
        p.bright_foreground = pick(&["bright_foreground", "color15", "cursor", "foreground"], &p.bright_foreground);
        p.accent = pick(&["accent", "blue", "color4"], &p.accent);
        p.selection = pick(&["selection", "lighter_background"], &p.selection);
        p.muted = pick(&["muted", "color8", "dark_foreground"], &p.muted);
        p.red = pick(&["red", "color1"], &p.red);
        p.yellow = pick(&["yellow", "color3"], &p.yellow);
        p.orange = pick(&["orange", "yellow", "color3"], &p.orange);
        p.green = pick(&["green", "color2"], &p.green);
        p.cyan = pick(&["cyan", "color6"], &p.cyan);
        p.blue = pick(&["blue", "color4", "accent"], &p.blue);
        p.magenta = pick(&["magenta", "color5"], &p.magenta);
        p.brown = pick(&["brown", "orange"], &p.brown);
        p
    }

    pub fn load_for_mode(mode: &str, omarchy_dir: &Path) -> Self {
        match mode.to_ascii_lowercase().as_str() {
            "omarchy-tokyo-night" | "tokyo-night" => Self::tokyo_night(),
            "omarchy-gruvbox" | "gruvbox" => Self::gruvbox(),
            "omarchy-catppuccin" | "catppuccin" => Self::catppuccin(),
            "dark" => Self::dark(),
            "light" => Self::light(),
            "high-contrast" | "hc" => Self::high_contrast(),
            _ => {
                let colors_path = omarchy_dir.join("theme/colors.toml");
                if let Ok(text) = std::fs::read_to_string(&colors_path) {
                    let name = std::fs::read_to_string(omarchy_dir.join("theme.name"))
                        .ok()
                        .map(|s| s.trim().to_string())
                        .filter(|s| !s.is_empty());
                    Self::from_omarchy_toml(&text, name, colors_path.to_string_lossy().to_string())
                } else {
                    Self::tokyo_night()
                }
            }
        }
    }

    /// Generates CSS custom properties mapping Omarchy quattro named keys + legacy --omarchy-color* aliases
    /// AND semantic --omog-* variables for both :root and :root[data-theme="omarchy"].
    pub fn to_css(&self) -> String {
        format!(
            r#":root, :root[data-theme="omarchy"] {{
  --omarchy-background: {bg};
  --omarchy-dark-background: {dbg};
  --omarchy-darker-background: {ddbg};
  --omarchy-lighter-background: {lbg};
  --omarchy-foreground: {fg};
  --omarchy-dark-foreground: {dfg};
  --omarchy-light-foreground: {lfg};
  --omarchy-bright-foreground: {bfg};
  --omarchy-accent: {accent};
  --omarchy-selection: {sel};
  --omarchy-muted: {muted};
  --omarchy-red: {red};
  --omarchy-yellow: {yellow};
  --omarchy-orange: {orange};
  --omarchy-green: {green};
  --omarchy-cyan: {cyan};
  --omarchy-blue: {blue};
  --omarchy-magenta: {magenta};
  --omarchy-brown: {brown};

  /* Legacy ANSI alias derivations per DESIGN-SPEC §2.1 */
  --omarchy-color0: {bg};
  --omarchy-color1: {red};
  --omarchy-color2: {green};
  --omarchy-color3: {yellow};
  --omarchy-color4: {blue};
  --omarchy-color5: {magenta};
  --omarchy-color6: {cyan};
  --omarchy-color7: {fg};
  --omarchy-color8: {muted};
  --omarchy-color15: {bfg};
  --omarchy-cursor: {bfg};

  /* Semantic Omog roles */
  --omog-bg: {bg};
  --omog-bg-deep: {dbg};
  --omog-surface: {lbg};
  --omog-surface-2: {sel};
  --omog-fg: {fg};
  --omog-fg-bright: {bfg};
  --omog-muted: {muted};
  --omog-accent: {accent};
  --omog-ok: {green};
  --omog-warn: {yellow};
  --omog-endangered: {orange};
  --omog-danger: {red};
  --omog-info: {cyan};
  --omog-tool: {magenta};
}}
/* active theme: {name} ({source}) */
"#,
            bg = self.background,
            dbg = self.dark_background,
            ddbg = self.darker_background,
            lbg = self.lighter_background,
            fg = self.foreground,
            dfg = self.dark_foreground,
            lfg = self.light_foreground,
            bfg = self.bright_foreground,
            accent = self.accent,
            sel = self.selection,
            muted = self.muted,
            red = self.red,
            yellow = self.yellow,
            orange = self.orange,
            green = self.green,
            cyan = self.cyan,
            blue = self.blue,
            magenta = self.magenta,
            brown = self.brown,
            name = self.name,
            source = self.source,
        )
    }

    pub fn color_rgb(hex_str: &str) -> Color {
        let raw = hex_str.trim();
        if let Some(ansi) = raw.strip_prefix("ansi:") {
            return match ansi {
                "black" => Color::Black,
                "red" => Color::Red,
                "green" => Color::Green,
                "yellow" => Color::Yellow,
                "blue" => Color::Blue,
                "magenta" => Color::Magenta,
                "cyan" => Color::Cyan,
                "gray" => Color::Gray,
                "dark_gray" => Color::DarkGray,
                "white" => Color::White,
                _ => Color::Reset,
            };
        }
        let s = raw.trim_start_matches('#');
        if s.len() == 6
            && let (Ok(r), Ok(g), Ok(b)) = (
                u8::from_str_radix(&s[0..2], 16),
                u8::from_str_radix(&s[2..4], 16),
                u8::from_str_radix(&s[4..6], 16),
            )
        {
            return Color::Rgb(r, g, b);
        }
        Color::Reset
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct ActiveThemeSnapshot {
    colors: Option<Vec<u8>>,
    name: Option<Vec<u8>>,
}

fn active_theme_snapshot(dir: &Path) -> ActiveThemeSnapshot {
    ActiveThemeSnapshot {
        colors: std::fs::read(dir.join("theme/colors.toml")).ok(),
        name: std::fs::read(dir.join("theme.name")).ok(),
    }
}

#[cfg(unix)]
fn theme_dir_identity(path: &Path) -> Option<(u64, u64)> {
    use std::os::unix::fs::MetadataExt;
    std::fs::metadata(path).ok().map(|m| (m.dev(), m.ino()))
}

#[cfg(not(unix))]
fn theme_dir_identity(path: &Path) -> Option<PathBuf> {
    std::fs::canonicalize(path).ok()
}

enum ThemeWatchSignal {
    Changed { replaced: bool },
    Stop,
}

/// Keeps the theme watcher alive; dropping it stops the worker and releases its watches.
pub struct ThemeWatcher {
    signals: std::sync::mpsc::Sender<ThemeWatchSignal>,
    worker: Option<std::thread::JoinHandle<()>>,
}

impl Drop for ThemeWatcher {
    fn drop(&mut self) {
        let _ = self.signals.send(ThemeWatchSignal::Stop);
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

/// Watches Omarchy's stable parent directory and its active theme directory.
/// Omarchy replaces the active theme directory whenever the system theme changes,
/// so the active-directory watch must be reattached after each replacement.
pub fn spawn_theme_watcher(
    omarchy_dir: PathBuf,
    events_tx: broadcast::Sender<String>,
) -> Option<ThemeWatcher> {
    use std::sync::mpsc::{self, RecvTimeoutError};
    use std::time::{Duration, Instant};

    let theme_dir = omarchy_dir.join("theme");
    if !theme_dir.exists() && !omarchy_dir.exists() {
        return None;
    }

    let (signal_tx, signal_rx) = mpsc::channel();
    let callback_tx = signal_tx.clone();
    let callback_theme = theme_dir.clone();
    let callback_parent = omarchy_dir.clone();
    let mut watcher = notify::recommended_watcher(move |res: notify::Result<Event>| {
        if let Ok(ev) = res {
            // Reading colors.toml (every /v1/theme.css or /v1/themes request) raises
            // OPEN/ACCESS/CLOSE_NOWRITE events. Those are not theme changes; reacting to
            // them made the Web UI reload themes -> re-read colors.toml -> loop forever.
            if matches!(ev.kind, EventKind::Access(_)) {
                return;
            }
            let replaced = ev
                .paths
                .iter()
                .any(|p| p == &callback_theme || p == &callback_parent);
            let relevant = replaced
                || ev.paths.is_empty()
                || ev.paths.iter().any(|p| {
                    p.file_name()
                        .and_then(|n| n.to_str())
                        .map(|n| n == "colors.toml" || n == "theme.name")
                        .unwrap_or(false)
                });
            if relevant {
                let _ = callback_tx.send(ThemeWatchSignal::Changed { replaced });
            }
        }
    })
    .ok()?;

    // The parent survives Omarchy's rm + mv replacement of the active theme.
    let _ = watcher.watch(&omarchy_dir, RecursiveMode::NonRecursive);
    let _ = watcher.watch(&theme_dir, RecursiveMode::NonRecursive);
    let mut watched_identity = theme_dir_identity(&theme_dir);
    let mut previous = active_theme_snapshot(&omarchy_dir);

    let worker = std::thread::Builder::new()
        .name("omog-theme-watcher".into())
        .spawn(move || {
            let quiet = Duration::from_millis(100);
            let reconcile = Duration::from_secs(1);
            loop {
                let mut replaced = false;
                let mut triggered = false;
                match signal_rx.recv_timeout(reconcile) {
                    Ok(ThemeWatchSignal::Changed { replaced: r }) => {
                        replaced = r;
                        triggered = true;
                    }
                    Ok(ThemeWatchSignal::Stop) | Err(RecvTimeoutError::Disconnected) => break,
                    Err(RecvTimeoutError::Timeout) => {}
                }

                if triggered {
                    // Coalesce the delete/move/name-write sequence and avoid publishing
                    // the transient fallback theme while Omarchy swaps directories.
                    let started = Instant::now();
                    loop {
                        let missing = !theme_dir.join("colors.toml").is_file();
                        let limit = if missing {
                            Duration::from_millis(1000)
                        } else {
                            Duration::from_millis(500)
                        };
                        if started.elapsed() >= limit {
                            break;
                        }
                        match signal_rx.recv_timeout(quiet) {
                            Ok(ThemeWatchSignal::Changed { replaced: r }) => replaced |= r,
                            Ok(ThemeWatchSignal::Stop) | Err(RecvTimeoutError::Disconnected) => {
                                return;
                            }
                            Err(RecvTimeoutError::Timeout) => {
                                if !missing {
                                    break;
                                }
                            }
                        }
                    }
                }

                let identity = theme_dir_identity(&theme_dir);
                if replaced || identity != watched_identity {
                    let same_as_parent =
                        identity.is_some() && identity == theme_dir_identity(&omarchy_dir);
                    if !same_as_parent {
                        let _ = watcher.unwatch(&theme_dir);
                        if identity.is_some() {
                            let _ = watcher.watch(&theme_dir, RecursiveMode::NonRecursive);
                        }
                    }
                    watched_identity = identity;
                }

                let current = active_theme_snapshot(&omarchy_dir);
                if current != previous {
                    previous = current;
                    let _ = events_tx.send("theme.changed".to_string());
                    // Legacy alias kept for the v1 Web UI listener.
                    let _ = events_tx.send("theme:changed".to_string());
                }
            }
        })
        .ok()?;

    Some(ThemeWatcher {
        signals: signal_tx,
        worker: Some(worker),
    })
}


// ---------------------------------------------------------------------------
// Omog v2 dynamic theme discovery & selection (DESIGN-SPEC v2 section3)
// ---------------------------------------------------------------------------

/// Theme source ids returned by GET /v1/themes.
pub const SOURCE_ACTIVE: &str = "active_omarchy";
pub const SOURCE_OMARCHY_BUILTIN: &str = "omarchy_builtin";
pub const SOURCE_OMARCHY_USER: &str = "omarchy_user";
pub const SOURCE_OMOG_USER: &str = "omog_user";
pub const SOURCE_BUILTIN: &str = "builtin";

/// Where themes are discovered from. Injectable so tests can use mock directories.
#[derive(Debug, Clone)]
pub struct ThemeDirs {
    /// ~/.local/state/omarchy/current (contains theme/colors.toml and theme.name)
    pub active_omarchy: PathBuf,
    /// /usr/share/omarchy/themes
    pub omarchy_builtin: PathBuf,
    /// ~/.config/omarchy/themes (overrides built-in on name collision)
    pub omarchy_user: PathBuf,
    /// ~/.config/omog/themes (custom themes, e.g. on non-Omarchy Linux hosts)
    pub omog_user: PathBuf,
}

impl ThemeDirs {
    pub fn for_config(cfg: &crate::config::OmogConfig) -> Self {
        let home = std::env::var_os("HOME")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from("/tmp"));
        let config_home = std::env::var_os("XDG_CONFIG_HOME")
            .map(PathBuf::from)
            .unwrap_or_else(|| home.join(".config"));
        Self {
            active_omarchy: cfg.omarchy_theme_dir.clone(),
            omarchy_builtin: PathBuf::from("/usr/share/omarchy/themes"),
            omarchy_user: config_home.join("omarchy/themes"),
            omog_user: config_home.join("omog/themes"),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ThemeEntry {
    pub id: String,
    pub name: String,
    /// active_omarchy | omarchy_builtin | omarchy_user | omog_user | builtin
    pub source: String,
    /// dark | light | high-contrast
    pub mode: String,
    /// 4 swatch preview colors: [background, accent, ok, warn]
    pub swatch: [String; 4],
    /// Filesystem path of colors.toml (absent for built-in presets and, on non-Omarchy hosts, the auto entry)
    #[serde(skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    /// For the pinned "auto" entry: the active Omarchy theme name it currently follows.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub follows: Option<String>,
    /// Full palette tokens so the Web UI Settings 01 Live Preview Panel can render any
    /// discovered Omarchy/user theme accurately without mutating :root.
    pub palette: ThemePalette,
}

#[derive(Debug, Clone)]
pub struct ResolvedTheme {
    pub id: String,
    pub name: String,
    pub source: String,
    pub palette: ThemePalette,
    /// True when "auto" was requested but no active Omarchy theme exists (non-Omarchy host).
    pub fallback: bool,
}

fn slugify(name: &str) -> String {
    let mut out = String::new();
    let mut dash = false;
    for c in name.trim().chars() {
        if c.is_ascii_alphanumeric() {
            out.push(c.to_ascii_lowercase());
            dash = false;
        } else if !dash && !out.is_empty() {
            out.push('-');
            dash = true;
        }
    }
    out.trim_end_matches('-').to_string()
}

fn display_name(slug: &str) -> String {
    slug.split('-')
        .filter(|w| !w.is_empty())
        .map(|w| {
            let mut cs = w.chars();
            match cs.next() {
                Some(f) => f.to_ascii_uppercase().to_string() + cs.as_str(),
                None => String::new(),
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

fn normalize_mode(mode: &str, slug: &str) -> String {
    let m = mode.trim().to_ascii_lowercase();
    if slug.contains("high-contrast") {
        return "high-contrast".into();
    }
    if m == "light" { "light".into() } else { "dark".into() }
}

fn read_palette(colors: &Path, name: &str, source: &str) -> Option<ThemePalette> {
    let text = std::fs::read_to_string(colors).ok()?;
    let mut p = ThemePalette::from_omarchy_toml(&text, Some(name.to_string()), source.to_string());
    p.mode = normalize_mode(&p.mode, name);
    Some(p)
}

fn swatch_of(p: &ThemePalette) -> [String; 4] {
    [p.background.clone(), p.accent.clone(), p.green.clone(), p.yellow.clone()]
}

fn scan_theme_dir(dir: &Path) -> Vec<(String, PathBuf)> {
    let mut out = Vec::new();
    let Ok(rd) = std::fs::read_dir(dir) else {
        return out;
    };
    for e in rd.flatten() {
        let path = e.path();
        let colors = path.join("colors.toml");
        if !colors.is_file() {
            continue;
        }
        let Some(raw) = path.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        let slug = slugify(raw);
        if slug.is_empty() {
            continue;
        }
        out.push((slug, colors));
    }
    out.sort_by(|a, b| a.0.cmp(&b.0));
    out
}

/// Reads the active Omarchy theme (colors.toml + theme.name), if present.
pub fn load_active_omarchy(dirs: &ThemeDirs) -> Option<(String, ThemePalette)> {
    let colors = dirs.active_omarchy.join("theme/colors.toml");
    if !colors.is_file() {
        return None;
    }
    let name = std::fs::read_to_string(dirs.active_omarchy.join("theme.name"))
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "omarchy".into());
    let slug = slugify(&name);
    let p = read_palette(&colors, &slug, SOURCE_ACTIVE)?;
    Some((slug, p))
}

/// True when an active Omarchy theme is readable.
/// Resolves the TUI's active palette according to Settings 01 -> TUI THEME:
/// - theme_follow_omarchy == true: Follow Omarchy Theme (live colors.toml, or terminal ANSI fallback on non-Omarchy hosts).
/// - theme_follow_omarchy == false: Follow Selected Omog Theme (mirrors cfg.web_theme).
pub fn resolve_tui_palette(cfg: &crate::config::OmogConfig) -> ThemePalette {
    let dirs = ThemeDirs::for_config(cfg);
    if cfg.theme_follow_omarchy {
        if omarchy_active_present(&dirs) {
            ThemePalette::load_for_mode("omarchy", &cfg.omarchy_theme_dir)
        } else if !cfg.default_theme_mode.eq_ignore_ascii_case("omarchy")
            && !cfg.default_theme_mode.trim().is_empty()
        {
            ThemePalette::load_for_mode(&cfg.default_theme_mode, &cfg.omarchy_theme_dir)
        } else {
            ThemePalette::terminal_ansi()
        }
    } else {
        resolve_theme(&cfg.web_theme, &dirs).palette
    }
}

pub fn omarchy_active_present(dirs: &ThemeDirs) -> bool {
    dirs.active_omarchy.join("theme/colors.toml").is_file()
}

struct Discovered {
    entry: ThemeEntry,
    palette: ThemePalette,
}

fn discover(dirs: &ThemeDirs) -> Vec<Discovered> {
    let mut out: Vec<Discovered> = Vec::new();
    let mut push = |id: String, name: String, source: &str, path: Option<&Path>, palette: ThemePalette, follows: Option<String>| {
        let entry = ThemeEntry {
            id,
            name,
            source: source.to_string(),
            mode: palette.mode.clone(),
            swatch: swatch_of(&palette),
            path: path.map(|p| p.to_string_lossy().to_string()),
            follows,
            palette: palette.clone(),
        };
        out.push(Discovered { entry, palette });
    };

    // 1. Pinned "Follow Active Omarchy Theme".
    match load_active_omarchy(dirs) {
        Some((slug, p)) => {
            let colors = dirs.active_omarchy.join("theme/colors.toml");
            push("auto".into(), "Follow Active Omarchy Theme".into(), SOURCE_ACTIVE, Some(&colors), p, Some(slug));
        }
        None => {
            let p = ThemePalette::dark();
            push("auto".into(), "Follow Active Omarchy Theme".into(), SOURCE_ACTIVE, None, p, None);
        }
    }

    // 2 + 3. Built-in Omarchy themes, overridden by user Omarchy themes with the same name.
    let mut omarchy: Vec<(String, PathBuf, &'static str)> = scan_theme_dir(&dirs.omarchy_builtin)
        .into_iter()
        .map(|(s, p)| (s, p, SOURCE_OMARCHY_BUILTIN))
        .collect();
    for (slug, path) in scan_theme_dir(&dirs.omarchy_user) {
        if let Some(existing) = omarchy.iter_mut().find(|(s, _, _)| *s == slug) {
            existing.1 = path;
            existing.2 = SOURCE_OMARCHY_USER;
        } else {
            omarchy.push((slug, path, SOURCE_OMARCHY_USER));
        }
    }
    omarchy.sort_by(|a, b| a.0.cmp(&b.0));
    for (slug, path, source) in omarchy {
        if let Some(p) = read_palette(&path, &slug, source) {
            push(format!("omarchy-{slug}"), display_name(&slug), source, Some(&path), p, None);
        }
    }

    // 4. User Omog themes (non-Omarchy hosts or custom palettes).
    for (slug, path) in scan_theme_dir(&dirs.omog_user) {
        if let Some(p) = read_palette(&path, &slug, SOURCE_OMOG_USER) {
            push(format!("omog-{slug}"), display_name(&slug), SOURCE_OMOG_USER, Some(&path), p, None);
        }
    }

    // 5. Built-in fallback presets.
    for (id, name, p) in [
        ("dark", "Dark", ThemePalette::dark()),
        ("light", "Light", ThemePalette::light()),
        ("high-contrast", "High-Contrast", ThemePalette::high_contrast()),
    ] {
        let mut p = p;
        p.mode = id.to_string();
        push(id.into(), name.into(), SOURCE_BUILTIN, None, p, None);
    }
    out
}

/// Lists every selectable theme for GET /v1/themes.
pub fn discover_themes(dirs: &ThemeDirs) -> Vec<ThemeEntry> {
    discover(dirs).into_iter().map(|d| d.entry).collect()
}

/// Resolves a web_theme selection (or explicit override) to a palette.
/// "auto" follows the live active Omarchy theme and falls back to the built-in Dark preset
/// on non-Omarchy hosts. Unknown ids also fall back to the active theme / Dark.
pub fn resolve_theme(selection: &str, dirs: &ThemeDirs) -> ResolvedTheme {
    let sel = selection.trim().to_ascii_lowercase();
    let all = discover(dirs);

    let auto = |all: &[Discovered]| -> ResolvedTheme {
        let d = all.iter().find(|d| d.entry.id == "auto").expect("auto entry");
        let present = d.entry.follows.is_some();
        ResolvedTheme {
            id: "auto".into(),
            name: d.entry.follows.clone().unwrap_or_else(|| "dark".into()),
            source: if present { SOURCE_ACTIVE.into() } else { SOURCE_BUILTIN.into() },
            palette: d.palette.clone(),
            fallback: !present,
        }
    };

    if sel.is_empty() || sel == "auto" || sel == "omarchy" || sel == "follow" {
        return auto(&all);
    }
    // Legacy preset aliases kept working.
    let sel = match sel.as_str() {
        "hc" => "high-contrast".to_string(),
        "tokyo-night" => "omarchy-tokyo-night".to_string(),
        "gruvbox" => "omarchy-gruvbox".to_string(),
        "catppuccin" => "omarchy-catppuccin".to_string(),
        other => other.to_string(),
    };
    if let Some(d) = all.iter().find(|d| d.entry.id == sel) {
        return ResolvedTheme {
            id: d.entry.id.clone(),
            name: d.entry.name.clone(),
            source: d.entry.source.clone(),
            palette: d.palette.clone(),
            fallback: false,
        };
    }
    // Legacy compiled-in Omarchy presets when the theme isn't installed on disk.
    let legacy = match sel.as_str() {
        "omarchy-tokyo-night" => Some(ThemePalette::tokyo_night()),
        "omarchy-gruvbox" => Some(ThemePalette::gruvbox()),
        "omarchy-catppuccin" => Some(ThemePalette::catppuccin()),
        _ => None,
    };
    if let Some(p) = legacy {
        return ResolvedTheme {
            id: sel.clone(),
            name: display_name(sel.trim_start_matches("omarchy-")),
            source: SOURCE_BUILTIN.into(),
            palette: p,
            fallback: false,
        };
    }
    let mut r = auto(&all);
    r.fallback = true;
    r
}

/// True when the selection names a known theme id (or "auto").
pub fn is_known_theme(selection: &str, dirs: &ThemeDirs) -> bool {
    let sel = selection.trim().to_ascii_lowercase();
    if matches!(sel.as_str(), "auto" | "omarchy" | "follow" | "hc" | "tokyo-night" | "gruvbox" | "catppuccin") {
        return true;
    }
    discover(dirs).iter().any(|d| d.entry.id == sel)
        || matches!(sel.as_str(), "omarchy-tokyo-night" | "omarchy-gruvbox" | "omarchy-catppuccin")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_omarchy_quattro_named_keys_and_aliases() {
        let toml = r##"
mode = "dark"
background = "#1a1b26"
dark_background = "#16161e"
lighter_background = "#24283b"
foreground = "#c0caf5"
bright_foreground = "#ffffff"
accent = "#7aa2f7"
muted = "#565f89"
red = "#f7768e"
green = "#9ece6a"
yellow = "#e0af68"
orange = "#ff9e64"
cyan = "#7dcfff"
blue = "#7aa2f7"
magenta = "#bb9af7"
"##;
        let p = ThemePalette::from_omarchy_toml(toml, Some("tokyo-night".into()), "test".into());
        assert_eq!(p.accent, "#7aa2f7");
        let css = p.to_css();
        assert!(css.contains("--omarchy-accent: #7aa2f7;"));
        assert!(css.contains("--omarchy-color4: #7aa2f7;"));
        assert!(css.contains("--omarchy-cursor: #ffffff;"));
        assert!(css.contains("--omog-endangered: #ff9e64;"));
    }

    #[test]
    fn theme_watcher_emits_sse_event_on_colors_change() {
        let dir = tempfile::tempdir().unwrap();
        let theme_dir = dir.path().join("theme");
        std::fs::create_dir_all(&theme_dir).unwrap();
        let colors = theme_dir.join("colors.toml");
        std::fs::write(&colors, "accent = '#112233'
").unwrap();

        let (tx, mut rx) = broadcast::channel(8);
        let _watcher = spawn_theme_watcher(dir.path().to_path_buf(), tx).expect("watcher");
        std::thread::sleep(std::time::Duration::from_millis(60));
        std::fs::write(&colors, "accent = '#445566'
").unwrap();

        let mut got = false;
        for _ in 0..20 {
            if let Ok(msg) = rx.try_recv()
                && msg == "theme:changed"
            {
                got = true;
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(30));
        }
        assert!(got, "expected theme:changed event from inotify watcher");
    }

    #[test]
    fn theme_watcher_follows_repeated_omarchy_directory_replacements() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let theme_dir = root.join("theme");
        std::fs::create_dir_all(&theme_dir).unwrap();
        std::fs::write(theme_dir.join("colors.toml"), "background = '#112233'").unwrap();
        std::fs::write(root.join("theme.name"), "initial").unwrap();

        let (tx, mut rx) = broadcast::channel(32);
        let _watcher = spawn_theme_watcher(root.to_path_buf(), tx).expect("watcher");

        let wait_for_change = |rx: &mut broadcast::Receiver<String>| {
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(4);
            while std::time::Instant::now() < deadline {
                if let Ok(msg) = rx.try_recv()
                    && msg == "theme.changed"
                {
                    return;
                }
                std::thread::sleep(std::time::Duration::from_millis(20));
            }
            panic!("expected theme.changed event");
        };
        let drain = |rx: &mut broadcast::Receiver<String>| {
            std::thread::sleep(std::time::Duration::from_millis(200));
            while rx.try_recv().is_ok() {}
        };

        for (name, bg) in [("first", "#445566"), ("second", "#778899"), ("third", "#aabbcc")] {
            let next = root.join("next-theme");
            std::fs::create_dir_all(&next).unwrap();
            std::fs::write(next.join("colors.toml"), format!("background = '{bg}'")).unwrap();
            std::fs::remove_dir_all(&theme_dir).unwrap();
            std::thread::sleep(std::time::Duration::from_millis(30));
            std::fs::rename(&next, &theme_dir).unwrap();
            std::fs::write(root.join("theme.name"), name).unwrap();

            wait_for_change(&mut rx);
            drain(&mut rx);

            // In-place edits must still be detected in the replacement directory.
            std::fs::write(
                theme_dir.join("colors.toml"),
                format!("background = '{bg}'\naccent = '#123456'"),
            )
            .unwrap();
            wait_for_change(&mut rx);
            drain(&mut rx);
        }

        // Reading the theme must not generate a feedback loop.
        let _ = active_theme_snapshot(root);
        std::thread::sleep(std::time::Duration::from_millis(250));
        assert!(rx.try_recv().is_err(), "reading theme files emitted a change event");
    }

    fn write_theme(root: &std::path::Path, name: &str, mode: &str, bg: &str, accent: &str) {
        let d = root.join(name);
        std::fs::create_dir_all(&d).unwrap();
        std::fs::write(
            d.join("colors.toml"),
            format!("mode = \"{mode}\"\nbackground = \"{bg}\"\naccent = \"{accent}\"\ngreen = \"#00ff00\"\nyellow = \"#ffff00\"\n"),
        )
        .unwrap();
    }

    fn mock_dirs(root: &std::path::Path) -> ThemeDirs {
        ThemeDirs {
            active_omarchy: root.join("state/current"),
            omarchy_builtin: root.join("usr/themes"),
            omarchy_user: root.join("config/omarchy/themes"),
            omog_user: root.join("config/omog/themes"),
        }
    }

    #[test]
    fn discovers_all_sources_with_user_override_and_four_color_swatches() {
        let tmp = tempfile::tempdir().unwrap();
        let dirs = mock_dirs(tmp.path());
        let active = dirs.active_omarchy.join("theme");
        std::fs::create_dir_all(&active).unwrap();
        std::fs::write(active.join("colors.toml"), "mode = \"light\"\nbackground = \"#ffffff\"\naccent = \"#3b6ea5\"\ngreen = \"#2e7d32\"\nyellow = \"#a16207\"\n").unwrap();
        std::fs::write(dirs.active_omarchy.join("theme.name"), "slate-light\n").unwrap();
        write_theme(&dirs.omarchy_builtin, "tokyo-night", "dark", "#1a1b26", "#7aa2f7");
        write_theme(&dirs.omarchy_builtin, "gruvbox", "dark", "#282828", "#83a598");
        write_theme(&dirs.omarchy_user, "gruvbox", "dark", "#111111", "#abcdef");
        write_theme(&dirs.omarchy_user, "my-theme", "dark", "#101010", "#123456");
        write_theme(&dirs.omog_user, "mine", "light", "#fafafa", "#654321");

        let themes = discover_themes(&dirs);
        let ids: Vec<&str> = themes.iter().map(|t| t.id.as_str()).collect();
        assert_eq!(ids[0], "auto");
        assert_eq!(themes[0].source, "active_omarchy");
        assert_eq!(themes[0].follows.as_deref(), Some("slate-light"));
        assert_eq!(themes[0].mode, "light");
        assert_eq!(themes[0].swatch, ["#ffffff", "#3b6ea5", "#2e7d32", "#a16207"]);

        let gruv = themes.iter().find(|t| t.id == "omarchy-gruvbox").unwrap();
        assert_eq!(gruv.source, "omarchy_user", "user theme overrides built-in on name collision");
        assert_eq!(gruv.swatch[0], "#111111");
        assert_eq!(gruv.swatch[1], "#abcdef");
        assert_eq!(themes.iter().filter(|t| t.id == "omarchy-gruvbox").count(), 1);

        let tn = themes.iter().find(|t| t.id == "omarchy-tokyo-night").unwrap();
        assert_eq!(tn.source, "omarchy_builtin");
        assert_eq!(tn.name, "Tokyo Night");
        assert_eq!(tn.swatch.len(), 4);

        assert_eq!(themes.iter().find(|t| t.id == "omarchy-my-theme").unwrap().source, "omarchy_user");
        assert_eq!(themes.iter().find(|t| t.id == "omog-mine").unwrap().source, "omog_user");
        for id in ["dark", "light", "high-contrast"] {
            let t = themes.iter().find(|t| t.id == id).unwrap();
            assert_eq!(t.source, "builtin");
            assert_eq!(t.mode, id);
            assert_eq!(t.swatch.len(), 4);
        }

        // Resolution
        let r = resolve_theme("auto", &dirs);
        assert_eq!(r.palette.background, "#ffffff");
        assert!(!r.fallback);
        let r = resolve_theme("omarchy-gruvbox", &dirs);
        assert_eq!(r.palette.background, "#111111");
        let r = resolve_theme("omog-mine", &dirs);
        assert_eq!(r.palette.accent, "#654321");
        let r = resolve_theme("high-contrast", &dirs);
        assert_eq!(r.palette.background, "#000000");
        assert!(is_known_theme("omarchy-tokyo-night", &dirs));
        assert!(!is_known_theme("nope", &dirs));
    }

    #[test]
    fn non_omarchy_host_falls_back_to_builtin_presets() {
        let tmp = tempfile::tempdir().unwrap();
        let dirs = mock_dirs(tmp.path());
        let themes = discover_themes(&dirs);
        let ids: Vec<&str> = themes.iter().map(|t| t.id.as_str()).collect();
        assert_eq!(ids, vec!["auto", "dark", "light", "high-contrast"]);
        assert!(themes[0].follows.is_none());
        let r = resolve_theme("auto", &dirs);
        assert!(r.fallback);
        assert_eq!(r.palette.background, ThemePalette::dark().background);
        assert_eq!(r.source, "builtin");
        // Unknown selection also falls back safely.
        assert!(resolve_theme("does-not-exist", &dirs).fallback);
    }

    #[test]
    fn resolve_tui_palette_respects_follow_omarchy_vs_selected_omog_theme() {
        let mut cfg = crate::config::OmogConfig {
            omarchy_theme_dir: PathBuf::from("/nonexistent-omog-test-dir-for-ansi"),
            default_theme_mode: "omarchy".into(),
            theme_follow_omarchy: true,
            web_theme: "light".into(),
            ..crate::config::OmogConfig::default()
        };

        // Non-Omarchy host with Follow Omarchy Theme falls back to terminal ANSI palette.
        let p_ansi = resolve_tui_palette(&cfg);
        assert_eq!(p_ansi.name, "terminal-ansi");
        assert_eq!(ThemePalette::color_rgb(&p_ansi.accent), Color::Blue);
        assert_eq!(ThemePalette::color_rgb(&p_ansi.background), Color::Reset);

        // Switching to Follow Selected Omog Theme mirrors cfg.web_theme ("light").
        cfg.theme_follow_omarchy = false;
        let p_omog = resolve_tui_palette(&cfg);
        assert_eq!(p_omog.name, "light");
        assert_eq!(p_omog.mode, "light");
    }
}
