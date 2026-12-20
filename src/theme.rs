use notify::{Event, RecommendedWatcher, RecursiveMode, Watcher};
use ratatui::style::Color;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use tokio::sync::broadcast;

#[derive(Debug, Clone, Serialize, Deserialize)]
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
        let s = hex_str.trim().trim_start_matches('#');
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

/// Spawns an inotify-backed file watcher on `~/.local/state/omarchy/current/theme/`
/// that emits `theme:changed` SSE events whenever Omarchy's active theme changes.
pub fn spawn_theme_watcher(
    omarchy_dir: PathBuf,
    events_tx: broadcast::Sender<String>,
) -> Option<RecommendedWatcher> {
    let watch_target = if omarchy_dir.join("theme").exists() {
        omarchy_dir.join("theme")
    } else if omarchy_dir.exists() {
        omarchy_dir.clone()
    } else {
        return None;
    };

    let tx = events_tx;
    let mut watcher = notify::recommended_watcher(move |res: notify::Result<Event>| {
        if let Ok(ev) = res {
            let relevant = ev.paths.iter().any(|p| {
                p.file_name()
                    .and_then(|n| n.to_str())
                    .map(|n| n == "colors.toml" || n == "theme.name")
                    .unwrap_or(false)
            }) || ev.paths.is_empty();
            if relevant {
                let _ = tx.send("theme:changed".to_string());
            }
        }
    })
    .ok()?;

    let _ = watcher.watch(&watch_target, RecursiveMode::NonRecursive);
    Some(watcher)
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
}
