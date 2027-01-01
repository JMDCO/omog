use crate::config::{DISABLE_VETTING_PHRASE, OmogConfig, VITALS_WIDGETS, validate_vetting_override};
use crate::db::{
    AgentQueueItem, CatalogItem, Database, InspectView, LibraryEntry, NewsItem, NewsQuery, SeedRule,
    TransferRecord,
};
use crate::engine::TorrentEngine;
use crate::error::Result;
use crate::theme::ThemePalette;
use ratatui::crossterm::event::{self, Event, KeyCode, KeyEventKind, KeyModifiers};
use ratatui::crossterm::execute;
use ratatui::crossterm::terminal::{
    EnterAlternateScreen, LeaveAlternateScreen, disable_raw_mode, enable_raw_mode,
};
use ratatui::layout::{Alignment, Constraint, Direction, Layout, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{
    Block, BorderType, Borders, Cell, Clear, Paragraph, Row, Table, TableState, Wrap,
};
use ratatui::{Frame, Terminal};
use std::collections::HashMap;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

/// Rows jumped by PageUp / PageDown.
pub const PAGE_STEP: usize = 10;
/// Seconds between automatic ticker steps (stepped rotation, never a scrolling marquee).
pub const TICKER_STEP_SECS: u64 = 7;
/// How long a refresh confirmation stays in the bottom STATUS line.
pub const FLASH_SECS: u64 = 4;
/// Soft cooldown for upstream News polling (same as the daemon's /v1/news/refresh).
pub const NEWS_COOLDOWN_SECS: u64 = 90;
/// Terminals narrower than this stack NEED ATTN. above Vitals on the Dashboard.
pub const NARROW_COLS: u16 = 100;

// ---------------------------------------------------------------------------
// Shared keybind table: drives the ? Keybinds modal (Settings has sections 01–07 only).
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy)]
pub struct Keybind {
    pub group: &'static str,
    pub keys: &'static str,
    pub action: &'static str,
}

pub const KEYBINDS: &[Keybind] = &[
    Keybind { group: "Navigation", keys: "1 2 3 4 5", action: "Switch main tabs (Dashboard, Search, Traffic, Library, News)" },
    Keybind { group: "Navigation", keys: "6 / S", action: "Open Settings" },
    Keybind { group: "Navigation", keys: "[ ] / Tab", action: "Previous / next sub-tab or section (Traffic, Library, Search, Settings)" },
    Keybind { group: "Navigation", keys: "↑ ↓ / j k", action: "Move selection in the active list (or settings rows) and content navigation" },
    Keybind { group: "Navigation", keys: "← → / h l", action: "Switch sub-tabs / settings sections" },
    Keybind { group: "Navigation", keys: "PgUp PgDn", action: "Jump 10 rows" },
    Keybind { group: "Navigation", keys: "Home End", action: "Jump to first / last row" },
    Keybind { group: "Actions", keys: "/", action: "Search: Search tab input; Library / News filter that tab; elsewhere jumps to Search" },
    Keybind { group: "Actions", keys: "Enter", action: "Keep search filter · open Inspect · read News article · toggle setting / seed" },
    Keybind { group: "Actions", keys: "Esc", action: "Close modal or Inspect · clear active search / kept filter · back out" },
    Keybind { group: "Actions", keys: "f", action: "Cycle category: All · Models · Tools · Datasets (Search)" },
    Keybind { group: "Actions", keys: "v", action: "Cycle vetting filter: V · NV · A (default V)" },
    Keybind { group: "Actions", keys: "a", action: "Search: switch between Results and Agent Queue" },
    Keybind { group: "Actions", keys: "y / n", action: "Approve / reject the selected Agent Queue request (Search, Dashboard Need Attn.)" },
    Keybind { group: "Actions", keys: "s / Enter", action: "Library: Seed / Stop seeding (runs pre-seed auto-vetting)" },
    Keybind { group: "Actions", keys: "Space", action: "News: toggle category checkbox · Settings: toggle selected option" },
    Keybind { group: "Actions", keys: "u", action: "Pull: queue selected Search result · News article Pull (queues match or searches catalog)" },
    Keybind { group: "Actions", keys: "r", action: "Context-aware refresh for the active tab" },
    Keybind { group: "Actions", keys: "Shift+R", action: "Global refresh across all tabs (honors cooldowns & single-flight locks)" },
    Keybind { group: "Actions", keys: "n / , · < >", action: "Dashboard ticker: next / previous story" },
    Keybind { group: "Actions", keys: "p", action: "Dashboard ticker: pause / resume rotation" },
    Keybind { group: "Help", keys: "?", action: "Open or close the Keybinds modal (ignored while typing)" },
    Keybind { group: "Help", keys: "i", action: "Open or close the About Omog modal (ignored while typing)" },
    Keybind { group: "Help", keys: "q", action: "Quit the TUI" },
];

pub const KEYBINDS_READONLY_NOTE: &str = "Read-only for beta — custom remapping planned for post-beta";

// ---------------------------------------------------------------------------
// Tabs
// ---------------------------------------------------------------------------

/// True when a Library item is held by vetting (`quarantined`; `held` accepted defensively)
/// and must never be seeded (spec 7.4).
fn is_held_status(status: &str) -> bool {
    status == "quarantined" || status == "held"
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tab {
    Dashboard,
    Search,
    Traffic,
    Library,
    News,
    Settings,
}

impl Tab {
    pub const ALL: [Tab; 6] = [
        Tab::Dashboard,
        Tab::Search,
        Tab::Traffic,
        Tab::Library,
        Tab::News,
        Tab::Settings,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Tab::Dashboard => "1 DASHBOARD",
            Tab::Search => "2 SEARCH",
            Tab::Traffic => "3 TRAFFIC",
            Tab::Library => "4 LIBRARY",
            Tab::News => "5 NEWS",
            Tab::Settings => "6 SETTINGS",
        }
    }

    /// Compact label for narrow terminals.
    pub fn short_label(self) -> &'static str {
        match self {
            Tab::Dashboard => "1 DASH",
            Tab::Search => "2 SRCH",
            Tab::Traffic => "3 TRAF",
            Tab::Library => "4 LIB",
            Tab::News => "5 NEWS",
            Tab::Settings => "6 SET",
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Tab::Dashboard => "Dashboard",
            Tab::Search => "Search",
            Tab::Traffic => "Traffic",
            Tab::Library => "Library",
            Tab::News => "News",
            Tab::Settings => "Settings",
        }
    }

    fn index(self) -> usize {
        Tab::ALL.iter().position(|t| *t == self).unwrap_or(0)
    }
}

/// Scrollable lists (kept for the persistent-scroll regression tests).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Pane {
    Drops,
    Inspect,
    Swarm,
    Queue,
    Library,
}

impl Pane {
    pub const ALL: [Pane; 5] = [Pane::Drops, Pane::Inspect, Pane::Swarm, Pane::Queue, Pane::Library];
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum InputTarget {
    Search,
    Library,
    News,
}

pub const TRAFFIC_SUBS: [&str; 5] = ["Models", "Tools", "Datasets", "Quarantine", "Give-Back"];
pub const LIBRARY_SUBS: [&str; 3] = ["Models", "Tools", "Datasets"];
pub const SETTINGS_SECTIONS: [&str; 7] = [
    "01 Appearance & Themes",
    "02 Dashboard & Vitals",
    "03 Storage & Paths",
    "04 Safety & Vetting",
    "05 Give-Back Seeding",
    "06 News & Feeds",
    "07 Daemon & Setup Wizard",
];

fn type_letter(item_type: &str) -> &'static str {
    match item_type {
        "model" | "weight" => "M",
        "tool" => "T",
        "dataset" => "D",
        _ => "·",
    }
}

fn sub_item_type(sub: usize) -> &'static str {
    match sub {
        0 => "model",
        1 => "tool",
        _ => "dataset",
    }
}

fn vetting_short(filter: &str) -> &'static str {
    match filter {
        "vetted" => "V",
        "unvetted" => "NV",
        _ => "A",
    }
}

fn kind_label(kind: &str) -> &'static str {
    match kind {
        "models" => "MODELS",
        "tools" => "TOOLS",
        "datasets" => "DATASETS",
        "policy" => "POLICY",
        _ => "NEWS",
    }
}

type DiskUsage = Option<(u64, u64)>;

fn fmt_bytes(b: u64) -> String {
    const GB: f64 = 1_073_741_824.0;
    const MB: f64 = 1_048_576.0;
    let b = b as f64;
    if b >= GB {
        format!("{:.1} GB", b / GB)
    } else if b >= MB {
        format!("{:.1} MB", b / MB)
    } else {
        format!("{:.0} KB", b / 1024.0)
    }
}

fn progress_bar(frac: f64, width: usize) -> String {
    let frac = frac.clamp(0.0, 1.0);
    let filled = (frac * width as f64).round() as usize;
    let mut s = String::new();
    for i in 0..width {
        s.push(if i < filled { '█' } else { '░' });
    }
    format!("{s} {:>3.0}%", frac * 100.0)
}

/// Runs an async future from the synchronous TUI loop, whether or not we are inside a tokio runtime.
fn block_on<F: std::future::Future + Send>(fut: F) -> F::Output
where
    F::Output: Send,
{
    std::thread::scope(|s| {
        s.spawn(|| {
            tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .expect("tokio runtime")
                .block_on(fut)
        })
        .join()
        .expect("async worker thread")
    })
}

/// Read-only free/total bytes for the filesystem holding path (walks up to the nearest existing parent).
fn disk_usage(path: &Path) -> Option<(u64, u64)> {
    let mut p = path.to_path_buf();
    while !p.exists() {
        p = p.parent()?.to_path_buf();
    }
    let out = std::process::Command::new("df")
        .args(["-B1", "--output=size,avail"])
        .arg(&p)
        .output()
        .ok()?;
    let text = String::from_utf8_lossy(&out.stdout);
    let line = text.lines().nth(1)?;
    let mut it = line.split_whitespace();
    let total: u64 = it.next()?.parse().ok()?;
    let avail: u64 = it.next()?.parse().ok()?;
    Some((total.saturating_sub(avail), total))
}

fn truncate(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        s.to_string()
    } else {
        let mut t: String = s.chars().take(max.saturating_sub(1)).collect();
        t.push('…');
        t
    }
}

// ---------------------------------------------------------------------------
// State
// ---------------------------------------------------------------------------

struct LiveSearchDone {
    seq: u64,
    ok: bool,
    err: Option<String>,
}

pub struct TuiState {
    pub tab: Tab,
    pub scope_filter: String,   // "all" | "model" | "tool" | "dataset"
    pub vetting_filter: String, // "all" | "vetted" | "unvetted"
    /// Search-tab vetting filter (Tools defaults to "all"; other categories "vetted").
    pub search_vetting: String,
    /// Manual v-cycle choice made while Search is on Tools.
    pub search_tools_override: Option<String>,
    /// A text input is capturing keystrokes (Search, Library or News search).
    pub search_mode: bool,
    input_target: InputTarget,
    pub search_query: String,
    pub library_query: String,
    pub library_search_mode: bool,
    pub news_query: String,
    pub news_search_mode: bool,
    /// Drops rows matching the current scope + vetting filters, ignoring the search query.
    pub drops_total: usize,
    pub selected_drop: usize,
    pub selected_transfer: usize,
    pub selected_queue: usize,
    pub selected_inspect: usize,
    pub selected_library: usize,
    pub selected_traffic: usize,
    pub selected_news: usize,
    pub focused_pane: Pane,
    pub search_queue_focus: bool,
    pub inspect_open: bool,
    pub keybinds_open: bool,
    pub keybinds_scroll: u16,
    pub about_open: bool,
    pub about_scroll: u16,
    pub drops_state: TableState,
    pub inspect_state: TableState,
    pub swarm_state: TableState,
    pub queue_state: TableState,
    pub library_state: TableState,
    pub traffic_state: TableState,
    pub news_state: TableState,
    pub quarantine_expanded: bool,
    pub drops: Vec<CatalogItem>,
    pub drop_match_reasons: Vec<Option<String>>,
    pub inspected: Option<InspectView>,
    /// All transfers (vetting filter applied), used by Dashboard + Traffic.
    pub transfers: Vec<TransferRecord>,
    /// Dashboard combined list (active transfers).
    pub dashboard_transfers: Vec<TransferRecord>,
    pub transfer_types: HashMap<String, String>,
    pub seed_rules: Vec<SeedRule>,
    /// Full Agent Queue.
    pub queue: Vec<AgentQueueItem>,
    pub pending_queue: Vec<AgentQueueItem>,
    pub selected_attn: usize,
    /// Dashboard: arrows act on the NEED ATTN. queue (Tab toggles) instead of transfers.
    pub dash_attn_focus: bool,
    /// Library rows for the Library tab (section + vetting + archive search).
    pub library: Vec<LibraryEntry>,
    pub library_all: Vec<LibraryEntry>,
    pub lib_sub: usize,
    pub traffic_sub: usize,
    pub traffic_rows: Vec<TransferRecord>,
    pub traffic_quarantine: Vec<(String, String, String, String)>, // id, file/path, check, reason
    pub news: Vec<NewsItem>,
    pub news_kinds: [bool; 3], // models, tools, datasets
    pub ticker: Vec<NewsItem>,
    pub ticker_idx: usize,
    pub ticker_paused: bool,
    ticker_last: Instant,
    pub vetting_enabled: bool,
    pub give_back_enabled: bool,
    pub status_msg: String,
    flash: Option<(String, Instant)>,
    pub palette: ThemePalette,
    pub cfg: OmogConfig,
    /// Where Settings changes are saved. None = never write a config file (tests).
    pub config_path: Option<PathBuf>,
    /// Allow upstream News polling on refresh. False = cache-only (tests, offline).
    pub news_network: bool,
    news_fetcher: Arc<dyn crate::news::FeedFetcher>,
    engine: Arc<dyn TorrentEngine>,
    news_last_poll: Option<Instant>,
    library_scanning: bool,
    pub settings_section: usize,
    pub settings_row: usize,
    pub disable_vetting_prompt: Option<String>,
    pub theme_count: usize,
    pub vitals_disks: (DiskUsage, DiskUsage),
    pub last_refresh: Instant,
    pub quarantine_count: usize,
    pub live_search_enabled: bool,
    pub search_loading: bool,
    pub search_live_ready: bool,
    search_seq: u64,
    search_spinner: usize,
    live_search_rx: Option<std::sync::mpsc::Receiver<LiveSearchDone>>,
}

impl TuiState {
    pub fn load(cfg: &OmogConfig, db: &Database) -> Result<Self> {
        let palette = crate::theme::resolve_tui_palette(cfg);
        let mut st = Self {
            tab: Tab::Dashboard,
            scope_filter: "all".into(),
            vetting_filter: crate::db::DEFAULT_VETTING_FILTER.into(),
            search_vetting: crate::db::DEFAULT_VETTING_FILTER.into(),
            search_tools_override: None,
            search_mode: false,
            input_target: InputTarget::Search,
            search_query: String::new(),
            library_query: String::new(),
            library_search_mode: false,
            news_query: String::new(),
            news_search_mode: false,
            drops_total: 0,
            selected_drop: 0,
            selected_transfer: 0,
            selected_queue: 0,
            selected_inspect: 0,
            selected_library: 0,
            selected_traffic: 0,
            selected_news: 0,
            focused_pane: Pane::Drops,
            search_queue_focus: false,
            inspect_open: false,
            keybinds_open: false,
            keybinds_scroll: 0,
            about_open: false,
            about_scroll: 0,
            drops_state: TableState::default(),
            inspect_state: TableState::default(),
            swarm_state: TableState::default(),
            queue_state: TableState::default(),
            library_state: TableState::default(),
            traffic_state: TableState::default(),
            news_state: TableState::default(),
            quarantine_expanded: false,
            drops: vec![],
            drop_match_reasons: vec![],
            inspected: None,
            transfers: vec![],
            dashboard_transfers: vec![],
            transfer_types: HashMap::new(),
            seed_rules: vec![],
            queue: vec![],
            pending_queue: vec![],
            selected_attn: 0,
            dash_attn_focus: false,
            library: vec![],
            library_all: vec![],
            lib_sub: 0,
            traffic_sub: 0,
            traffic_rows: vec![],
            traffic_quarantine: vec![],
            news: vec![],
            news_kinds: [true, true, true],
            ticker: vec![],
            ticker_idx: 0,
            ticker_paused: false,
            ticker_last: Instant::now(),
            vetting_enabled: cfg.vetting_enabled,
            give_back_enabled: cfg.give_back_enabled,
            status_msg: String::new(),
            flash: None,
            palette,
            cfg: cfg.clone(),
            config_path: None,
            news_network: false,
            news_fetcher: Arc::new(crate::news::HttpFeedFetcher::new()),
            engine: Arc::new(crate::engine::mock::MockEngine::new()),
            news_last_poll: None,
            library_scanning: false,
            settings_section: 1,
            settings_row: 0,
            disable_vetting_prompt: None,
            theme_count: 0,
            vitals_disks: (None, None),
            last_refresh: Instant::now(),
            quarantine_count: 0,
            live_search_enabled: false,
            search_loading: false,
            search_live_ready: false,
            search_seq: 0,
            search_spinner: 0,
            live_search_rx: None,
        };
        st.refresh(db)?;
        st.refresh_disks();
        st.theme_count = crate::theme::discover_themes(&crate::theme::ThemeDirs::for_config(cfg)).len();
        Ok(st)
    }

    fn refresh_disks(&mut self) {
        self.vitals_disks = (
            disk_usage(&self.cfg.staging_dir),
            disk_usage(&self.cfg.weights_library_dir),
        );
    }

    pub fn refresh(&mut self, db: &Database) -> Result<()> {
        let q = if self.search_query.trim().is_empty() {
            None
        } else {
            Some(self.search_query.as_str())
        };
        let prev_drop_id = self.drops.get(self.selected_drop).map(|d| d.id.clone());
        self.drops_total = db
            .list_catalog_filtered(Some(&self.scope_filter), None, Some(&self.search_vetting))?
            .len();
        let show_results = q.is_some() && (!self.live_search_enabled || self.search_live_ready);
        if show_results {
            // Same shared search + relevance ranking as the Web UI /v1/drops endpoint.
            let hits = db.search_catalog_filtered(Some(&self.scope_filter), q, Some(&self.search_vetting))?;
            self.drop_match_reasons = hits.iter().map(|h| h.match_reason.clone()).collect();
            self.drops = hits.into_iter().map(|h| h.item).collect();
        } else {
            // Search tab starts cleanly idle/empty until the user searches.
            self.drops.clear();
            self.drop_match_reasons.clear();
            self.selected_drop = 0;
            self.drops_state.select(None);
            *self.drops_state.offset_mut() = 0;
        }
        if self.selected_drop >= self.drops.len() {
            self.selected_drop = self.drops.len().saturating_sub(1);
        }
        let new_drop_id = self.drops.get(self.selected_drop).map(|d| d.id.clone());
        if prev_drop_id != new_drop_id {
            self.selected_inspect = 0;
            *self.inspect_state.offset_mut() = 0;
        }
        self.inspected = self
            .drops
            .get(self.selected_drop)
            .and_then(|item| db.inspect_item(&item.id).ok());

        self.transfers = db.list_transfers_filtered(Some(&self.vetting_filter))?;
        self.dashboard_transfers = self
            .transfers
            .iter()
            .filter(|t| t.stage != "quarantined")
            .cloned()
            .collect();
        if self.selected_transfer >= self.dashboard_transfers.len() {
            self.selected_transfer = self.dashboard_transfers.len().saturating_sub(1);
        }

        // variant -> item type (for M / T / D markers)
        let mut types = HashMap::new();
        for item in db.list_catalog(None, None)? {
            if let Ok(view) = db.inspect_item(&item.id) {
                for v in view.variants {
                    types.insert(v.id, item.item_type.clone());
                }
            }
        }
        self.transfer_types = types;

        self.seed_rules = db.list_seed_rules()?;
        if let Some(gb) = self.seed_rules.iter().find(|r| r.id == "give-back-endangered") {
            self.give_back_enabled = gb.enabled;
        }
        self.queue = db.list_queue()?;
        let _ = self.yolo_mode_now();
        self.pending_queue = self
            .queue
            .iter()
            .filter(|q| q.status == "pending")
            .cloned()
            .collect();
        if self.selected_queue >= self.queue.len() {
            self.selected_queue = self.queue.len().saturating_sub(1);
        }
        if self.selected_attn >= self.pending_queue.len() {
            self.selected_attn = self.pending_queue.len().saturating_sub(1);
        }

        self.library_all = db.list_library(None)?;
        self.rebuild_library();
        self.rebuild_traffic(db)?;
        self.rebuild_news(db)?;
        self.clamp_selections();
        Ok(())
    }

    fn rebuild_library(&mut self) {
        let want = sub_item_type(self.lib_sub);
        let q = self.library_query.trim().to_lowercase();
        self.library = self
            .library_all
            .iter()
            .filter(|e| e.item_type == want || (want == "model" && e.item_type == "weight"))
            .filter(|e| match self.vetting_filter.as_str() {
                "all" => true,
                vf => e.vetting_status == vf,
            })
            .filter(|e| {
                q.is_empty()
                    || e.id.to_lowercase().contains(&q)
                    || e.dest_path.to_lowercase().contains(&q)
                    || e.header_check.to_lowercase().contains(&q)
                    || e.category.to_lowercase().contains(&q)
                    || e.ready_for_json.to_lowercase().contains(&q)
            })
            .cloned()
            .collect();
        if self.selected_library >= self.library.len() {
            self.selected_library = self.library.len().saturating_sub(1);
        }
    }

    fn transfer_type(&self, t: &TransferRecord) -> String {
        self.transfer_types
            .get(&t.variant_id)
            .cloned()
            .unwrap_or_else(|| "model".into())
    }

    fn rebuild_traffic(&mut self, db: &Database) -> Result<()> {
        let all = db.list_transfers_filtered(Some(&self.vetting_filter))?;
        self.traffic_rows = if self.traffic_sub < 3 {
            let want = sub_item_type(self.traffic_sub);
            all.into_iter()
                .filter(|t| t.stage != "quarantined")
                .filter(|t| {
                    let ty = self.transfer_type(t);
                    ty == want || (want == "model" && ty == "weight")
                })
                .collect()
        } else {
            vec![]
        };
        let mut quar = Vec::new();
        for t in db.list_transfers()? {
            if t.stage == "quarantined" || t.quarantine_report.is_some() {
                let (file, check, reason) = match &t.quarantine_report {
                    Some(r) => (r.failing_file.clone(), r.check_name.clone(), r.reason.clone()),
                    None => (t.variant_id.clone(), "held".into(), "Quarantined by vetting gate".into()),
                };
                quar.push((t.id.clone(), file, check, reason));
            }
        }
        for e in &self.library_all {
            if e.vetting_status == "quarantined" || e.quarantine_report.is_some() {
                let (check, reason) = match &e.quarantine_report {
                    Some(r) => (r.check_name.clone(), r.reason.clone()),
                    None => ("held".into(), "Library item held by vetting".into()),
                };
                quar.push((e.id.clone(), e.dest_path.clone(), check, reason));
            }
        }
        self.quarantine_count = quar.len();
        self.traffic_quarantine = quar;
        let len = self.traffic_len();
        if self.selected_traffic >= len {
            self.selected_traffic = len.saturating_sub(1);
        }
        Ok(())
    }

    fn allowed_news_kinds(&self) -> Vec<String> {
        let mut k = Vec::new();
        for (i, name) in ["models", "tools", "datasets"].iter().enumerate() {
            if self.news_kinds[i] {
                k.push(name.to_string());
            }
        }
        if self.cfg.news_policy_enabled {
            k.push("policy".into());
        }
        k
    }

    fn rebuild_news(&mut self, db: &Database) -> Result<()> {
        let q = self.news_query.trim();
        self.news = db.list_news(&NewsQuery {
            q: if q.is_empty() { None } else { Some(q.to_string()) },
            kinds: self.allowed_news_kinds(),
            limit: 200,
            breaking_only: false,
            source: None,
        })?;
        if self.selected_news >= self.news.len() {
            self.selected_news = self.news.len().saturating_sub(1);
        }
        let kinds = crate::news::resolve_kinds(Some("all"), self.cfg.news_policy_enabled).unwrap_or_default();
        self.ticker = if self.cfg.show_news_ticker {
            db.news_ticker_balanced(&kinds, 2)?
        } else {
            vec![]
        };
        if self.ticker_idx >= self.ticker.len() {
            self.ticker_idx = 0;
        }
        Ok(())
    }

    pub fn traffic_len(&self) -> usize {
        match self.traffic_sub {
            3 => self.traffic_quarantine.len(),
            4 => self.seed_rules.len(),
            _ => self.traffic_rows.len(),
        }
    }

    pub fn need_attention_count(&self) -> usize {
        self.pending_queue.len() + self.quarantine_count
    }

    /// Called on every event-loop tick: rotates the ticker and expires status flashes.
    pub fn on_tick(&mut self) {
        if self.search_loading {
            self.search_spinner = self.search_spinner.wrapping_add(1);
        }
        if !self.ticker_paused
            && self.ticker.len() > 1
            && self.ticker_last.elapsed() >= Duration::from_secs(TICKER_STEP_SECS)
        {
            self.ticker_next();
        }
        if let Some((_, at)) = &self.flash
            && at.elapsed() >= Duration::from_secs(FLASH_SECS)
        {
            self.flash = None;
        }
    }

    pub fn ticker_next(&mut self) {
        if !self.ticker.is_empty() {
            self.ticker_idx = (self.ticker_idx + 1) % self.ticker.len();
        }
        self.ticker_last = Instant::now();
    }

    pub fn ticker_prev(&mut self) {
        if !self.ticker.is_empty() {
            self.ticker_idx = (self.ticker_idx + self.ticker.len() - 1) % self.ticker.len();
        }
        self.ticker_last = Instant::now();
    }

    fn set_flash(&mut self, msg: impl Into<String>) {
        let m = msg.into();
        self.status_msg = m.clone();
        self.flash = Some((m, Instant::now()));
    }

    // ---- list helpers (persistent TableState scrolling) ----

    pub fn pane_len(&self, pane: Pane) -> usize {
        match pane {
            Pane::Drops => self.drops.len(),
            Pane::Inspect => self.inspected.as_ref().map(|v| v.variants.len()).unwrap_or(0),
            Pane::Swarm => self.dashboard_transfers.len(),
            Pane::Queue => self.queue.len(),
            Pane::Library => self.library.len(),
        }
    }

    pub fn pane_selected(&self, pane: Pane) -> usize {
        match pane {
            Pane::Drops => self.selected_drop,
            Pane::Inspect => self.selected_inspect,
            Pane::Swarm => self.selected_transfer,
            Pane::Queue => self.selected_queue,
            Pane::Library => self.selected_library,
        }
    }

    fn pane_selected_mut(&mut self, pane: Pane) -> &mut usize {
        match pane {
            Pane::Drops => &mut self.selected_drop,
            Pane::Inspect => &mut self.selected_inspect,
            Pane::Swarm => &mut self.selected_transfer,
            Pane::Queue => &mut self.selected_queue,
            Pane::Library => &mut self.selected_library,
        }
    }

    pub fn pane_table_state_offset(&self, pane: Pane) -> usize {
        match pane {
            Pane::Drops => self.drops_state.offset(),
            Pane::Inspect => self.inspect_state.offset(),
            Pane::Swarm => self.swarm_state.offset(),
            Pane::Queue => self.queue_state.offset(),
            Pane::Library => self.library_state.offset(),
        }
    }

    fn pane_table_state_mut(&mut self, pane: Pane) -> &mut TableState {
        match pane {
            Pane::Drops => &mut self.drops_state,
            Pane::Inspect => &mut self.inspect_state,
            Pane::Swarm => &mut self.swarm_state,
            Pane::Queue => &mut self.queue_state,
            Pane::Library => &mut self.library_state,
        }
    }

    /// Pane that navigation keys act on for the active tab.
    pub fn active_pane(&self) -> Pane {
        match self.tab {
            Tab::Search => {
                if self.inspect_open {
                    Pane::Inspect
                } else if self.search_queue_focus || self.focused_pane == Pane::Queue {
                    Pane::Queue
                } else if self.focused_pane == Pane::Inspect {
                    Pane::Inspect
                } else {
                    Pane::Drops
                }
            }
            Tab::Traffic => Pane::Swarm,
            Tab::Library => Pane::Library,
            Tab::Dashboard => Pane::Swarm,
            _ => self.focused_pane,
        }
    }

    fn is_pane_active(&self, pane: Pane) -> bool {
        self.active_pane() == pane
    }

    pub fn clamp_selections(&mut self) {
        for pane in Pane::ALL {
            let len = self.pane_len(pane);
            let sel = self.pane_selected_mut(pane);
            if len == 0 {
                *sel = 0;
            } else if *sel >= len {
                *sel = len - 1;
            }
            let sel = *sel;
            let ts = self.pane_table_state_mut(pane);
            if len == 0 {
                ts.select(None);
                *ts.offset_mut() = 0;
            } else {
                ts.select(Some(sel));
                if ts.offset() >= len {
                    *ts.offset_mut() = sel;
                }
            }
        }
        let tl = self.traffic_len();
        sync_state(&mut self.traffic_state, self.selected_traffic, tl);
        sync_state(&mut self.news_state, self.selected_news, self.news.len());
    }

    fn reset_pane(&mut self, pane: Pane) {
        *self.pane_selected_mut(pane) = 0;
        let ts = self.pane_table_state_mut(pane);
        ts.select(Some(0));
        *ts.offset_mut() = 0;
    }

    pub fn reset_filtered_panes(&mut self) {
        for pane in Pane::ALL {
            self.reset_pane(pane);
        }
        self.selected_traffic = 0;
        *self.traffic_state.offset_mut() = 0;
    }

    fn move_active(&mut self, db: &Database, target: impl Fn(usize, usize) -> usize) -> Result<()> {
        match self.tab {
            Tab::Traffic => {
                let len = self.traffic_len();
                if len > 0 {
                    self.selected_traffic = target(self.selected_traffic.min(len - 1), len).min(len - 1);
                }
                self.clamp_selections();
                return Ok(());
            }
            Tab::News => {
                let len = self.news.len();
                if len > 0 {
                    self.selected_news = target(self.selected_news.min(len - 1), len).min(len - 1);
                }
                self.clamp_selections();
                return Ok(());
            }
            Tab::Settings => {
                let len = self.settings_rows_len();
                if len > 0 {
                    self.settings_row = target(self.settings_row.min(len - 1), len).min(len - 1);
                }
                return Ok(());
            }
            Tab::Dashboard => {
                if self.dash_attn_focus && !self.pending_queue.is_empty() {
                    let len = self.pending_queue.len();
                    self.selected_attn = target(self.selected_attn.min(len - 1), len).min(len - 1);
                    return Ok(());
                }
                let len = self.dashboard_transfers.len();
                if len > 0 {
                    self.selected_transfer = target(self.selected_transfer.min(len - 1), len).min(len - 1);
                }
                self.clamp_selections();
                return Ok(());
            }
            _ => {}
        }
        let pane = self.active_pane();
        let len = self.pane_len(pane);
        if len == 0 {
            self.clamp_selections();
            return Ok(());
        }
        let cur = self.pane_selected(pane).min(len - 1);
        let new = target(cur, len).min(len - 1);
        *self.pane_selected_mut(pane) = new;
        if matches!(pane, Pane::Drops | Pane::Inspect) {
            self.refresh(db)?;
        } else {
            self.clamp_selections();
        }
        Ok(())
    }

    pub fn move_down(&mut self, db: &Database) -> Result<()> {
        self.move_active(db, |cur, len| (cur + 1).min(len - 1))
    }
    pub fn move_up(&mut self, db: &Database) -> Result<()> {
        self.move_active(db, |cur, _| cur.saturating_sub(1))
    }
    pub fn page_down(&mut self, db: &Database) -> Result<()> {
        self.move_active(db, |cur, len| (cur + PAGE_STEP).min(len - 1))
    }
    pub fn page_up(&mut self, db: &Database) -> Result<()> {
        self.move_active(db, |cur, _| cur.saturating_sub(PAGE_STEP))
    }
    pub fn move_home(&mut self, db: &Database) -> Result<()> {
        self.move_active(db, |_, _| 0)
    }
    pub fn move_end(&mut self, db: &Database) -> Result<()> {
        self.move_active(db, |_, len| len - 1)
    }

    /// Tab / Shift+Tab / [ / ]: cycle sub-tabs or focus inside the active tab.
    pub fn cycle_sub(&mut self, db: &Database, backwards: bool) -> Result<()> {
        let step = |cur: usize, n: usize| if backwards { (cur + n - 1) % n } else { (cur + 1) % n };
        match self.tab {
            Tab::Traffic => {
                self.traffic_sub = step(self.traffic_sub, TRAFFIC_SUBS.len());
                self.selected_traffic = 0;
                *self.traffic_state.offset_mut() = 0;
                self.rebuild_traffic(db)?;
            }
            Tab::Library => {
                self.lib_sub = step(self.lib_sub, LIBRARY_SUBS.len());
                self.selected_library = 0;
                *self.library_state.offset_mut() = 0;
                self.rebuild_library();
            }
            Tab::Search => {
                self.search_queue_focus = !self.search_queue_focus;
                self.focused_pane = if self.search_queue_focus { Pane::Queue } else { Pane::Drops };
            }
            Tab::Settings => {
                self.settings_section = step(self.settings_section, SETTINGS_SECTIONS.len());
                self.settings_row = 0;
            }
            Tab::News => {
                let i = Tab::News.index();
                let _ = i;
            }
            Tab::Dashboard => {
                if !self.pending_queue.is_empty() {
                    self.dash_attn_focus = !self.dash_attn_focus;
                }
            }
        }
        self.clamp_selections();
        Ok(())
    }

    /// Applies Search vetting defaults: Tools -> A unless manually overridden in Tools;
    /// All / Models / Datasets -> V.
    pub fn apply_search_vetting_default(&mut self) {
        self.search_vetting = if self.scope_filter == "tool" {
            self.search_tools_override.clone().unwrap_or_else(|| "all".into())
        } else {
            "vetted".into()
        };
    }

    pub fn cycle_scope(&mut self) {
        let was_tools = self.scope_filter == "tool";
        self.scope_filter = match self.scope_filter.as_str() {
            "all" => "model",
            "model" => "tool",
            "tool" => "dataset",
            _ => "all",
        }
        .to_string();
        if was_tools && self.scope_filter != "tool" {
            self.search_tools_override = None;
        }
        self.apply_search_vetting_default();
    }

    pub fn cycle_vetting_filter(&mut self) {
        self.vetting_filter = match self.vetting_filter.as_str() {
            "vetted" => "unvetted",
            "unvetted" => "all",
            _ => "vetted",
        }
        .to_string();
    }

    pub fn search_filter_active(&self) -> bool {
        !self.search_query.trim().is_empty()
    }

    pub fn search_strip_visible(&self) -> bool {
        self.tab == Tab::Search
    }

    pub fn search_match_label(&self) -> String {
        format!("{} / {} matches", self.drops.len(), self.drops_total)
    }

    /// /: strictly tab/context-sensitive on Search, Library, and News;
    /// on tabs without a search bar (Dashboard, Traffic, Settings), jump to 2 SEARCH.
    pub fn begin_search(&mut self) {
        self.library_search_mode = false;
        self.news_search_mode = false;
        match self.tab {
            Tab::Library => {
                self.library_search_mode = true;
                self.search_mode = true;
                self.input_target = InputTarget::Library;
            }
            Tab::News => {
                self.news_search_mode = true;
                self.search_mode = true;
                self.input_target = InputTarget::News;
            }
            Tab::Search | Tab::Dashboard | Tab::Traffic | Tab::Settings => {
                self.tab = Tab::Search;
                self.search_mode = true;
                self.input_target = InputTarget::Search;
                self.search_queue_focus = false;
                self.inspect_open = false;
                self.focused_pane = Pane::Drops;
            }
        }
    }

    pub fn cancel_live_search(&mut self) {
        self.search_seq = self.search_seq.wrapping_add(1);
        self.search_loading = false;
        self.search_live_ready = false;
        self.live_search_rx = None;
    }

    pub fn on_search_input_edited(&mut self) {
        if self.live_search_enabled {
            // Wait for Enter before running live search; clear any prior results while editing.
            self.cancel_live_search();
            self.drops.clear();
            self.drop_match_reasons.clear();
            self.inspected = None;
        }
    }

    pub fn start_live_search(&mut self) {
        if !self.live_search_enabled || !self.search_filter_active() {
            return;
        }
        let query = self.search_query.trim().to_string();
        let scope = self.scope_filter.clone();
        let vetting = self.search_vetting.clone();
        let daemon_addr = self
            .cfg
            .bind_addrs
            .first()
            .cloned()
            .unwrap_or_else(|| "127.0.0.1:7879".to_string());
        let db_path = self.cfg.db_path();
        self.search_seq = self.search_seq.wrapping_add(1);
        let seq = self.search_seq;
        self.search_live_ready = false;
        self.search_loading = true;
        self.drops.clear();
        self.drop_match_reasons.clear();
        self.inspected = None;

        let (tx, rx) = std::sync::mpsc::channel();
        self.live_search_rx = Some(rx);

        std::thread::spawn(move || {
            let outcome = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .map_err(|e| e.to_string())
                .and_then(|rt| {
                    rt.block_on(async move {
                        let url = format!("http://{daemon_addr}/v1/drops");
                        let client = reqwest::Client::builder()
                            .timeout(Duration::from_secs(12))
                            .build()
                            .map_err(|e| e.to_string())?;
                        let http_ok = match client
                            .get(&url)
                            .query(&[
                                ("live", "1"),
                                ("item_type", scope.as_str()),
                                ("vetting", vetting.as_str()),
                                ("q", query.as_str()),
                            ])
                            .send()
                            .await
                        {
                            Ok(resp) => resp.status().is_success(),
                            Err(_) => false,
                        };
                        if http_ok {
                            return Ok(());
                        }
                        // Fallback if daemon isn't running locally: run live adapters directly into SQLite.
                        let bg_db = Database::open(&db_path).map_err(|e| e.to_string())?;
                        let _ = crate::adapters::live_search_adapters(&bg_db, &query, Some(scope.as_str())).await;
                        Ok(())
                    })
                });
            let _ = tx.send(LiveSearchDone {
                seq,
                ok: outcome.is_ok(),
                err: outcome.err(),
            });
        });
    }

    pub fn poll_live_search(&mut self, db: &Database) -> Result<()> {
        let mut completed = None;
        if let Some(rx) = &self.live_search_rx {
            while let Ok(msg) = rx.try_recv() {
                completed = Some(msg);
            }
        }
        if let Some(done) = completed
            && done.seq == self.search_seq
        {
            self.search_loading = false;
            self.search_live_ready = true;
            self.live_search_rx = None;
            self.refresh(db)?;
            if done.ok {
                self.set_flash(format!("Live search · {} matches", self.drops.len()));
            } else if let Some(err) = done.err {
                self.set_flash(format!("Live search error: {err}"));
            }
        }
        Ok(())
    }

    fn active_input_mut(&mut self) -> &mut String {
        match self.input_target {
            InputTarget::Search => &mut self.search_query,
            InputTarget::Library => &mut self.library_query,
            InputTarget::News => &mut self.news_query,
        }
    }

    fn search_query_changed(&mut self, db: &Database) -> Result<()> {
        match self.input_target {
            InputTarget::Search => {
                self.reset_pane(Pane::Drops);
                self.reset_pane(Pane::Inspect);
                self.on_search_input_edited();
                self.refresh(db)
            }
            InputTarget::Library => {
                self.selected_library = 0;
                *self.library_state.offset_mut() = 0;
                self.rebuild_library();
                self.clamp_selections();
                Ok(())
            }
            InputTarget::News => {
                self.selected_news = 0;
                self.rebuild_news(db)?;
                self.clamp_selections();
                Ok(())
            }
        }
    }

    fn leave_input(&mut self) {
        self.search_mode = false;
        self.library_search_mode = false;
        self.news_search_mode = false;
    }

    /// Esc while typing: leave the input, clear its query.
    pub fn clear_search(&mut self, db: &Database) -> Result<()> {
        let target = if self.search_mode { self.input_target } else { InputTarget::Search };
        self.leave_input();
        match target {
            InputTarget::Search => {
                let had = !self.search_query.is_empty();
                self.search_query.clear();
                self.cancel_live_search();
                if had {
                    self.reset_pane(Pane::Drops);
                    self.reset_pane(Pane::Inspect);
                }
            }
            InputTarget::Library => {
                self.library_query.clear();
                self.selected_library = 0;
            }
            InputTarget::News => {
                self.news_query.clear();
                self.selected_news = 0;
            }
        }
        self.refresh(db)
    }

    pub fn switch_tab(&mut self, tab: Tab) {
        self.leave_input();
        self.tab = tab;
        self.inspect_open = false;
        if tab == Tab::Search {
            self.focused_pane = if self.search_queue_focus { Pane::Queue } else { Pane::Drops };
        }
    }

    // ---- Settings ----

    fn settings_rows_len(&self) -> usize {
        match self.settings_section {
            0 => 2,
            1 => VITALS_WIDGETS.len() + 1,
            3 => 1,
            4 => 1,
            5 => 1,
            _ => 0,
        }
    }

    fn save_cfg(&mut self) -> String {
        match &self.config_path {
            Some(p) => match self.cfg.save(Some(p)) {
                Ok(_) => "saved".into(),
                Err(e) => format!("save failed: {e}"),
            },
            None => "applied".into(),
        }
    }

    fn toggle_setting(&mut self, db: &Database) -> Result<()> {
        let row = self.settings_row;
        match self.settings_section {
            0 => {
                let follow_omarchy = row == 0;
                self.cfg.theme_follow_omarchy = follow_omarchy;
                self.palette = crate::theme::resolve_tui_palette(&self.cfg);
                let s = self.save_cfg();
                let msg = if follow_omarchy {
                    format!("TUI theme · follows Omarchy theme (terminal ANSI palette without Omarchy) · {s}")
                } else {
                    format!("TUI theme · follows selected Omog theme ({}) · {s}", self.cfg.web_theme)
                };
                self.set_flash(msg);
            }
            1 if row < VITALS_WIDGETS.len() => {
                let id = VITALS_WIDGETS[row].to_string();
                if let Some(pos) = self.cfg.dashboard_vitals.iter().position(|w| *w == id) {
                    self.cfg.dashboard_vitals.remove(pos);
                } else {
                    self.cfg.dashboard_vitals.push(id.clone());
                }
                let s = self.save_cfg();
                self.set_flash(format!("Vitals widget {id} toggled · {s}"));
            }
            1 => {
                self.cfg.show_news_ticker = !self.cfg.show_news_ticker;
                let s = self.save_cfg();
                self.set_flash(format!(
                    "Dashboard News ticker {} · {s}",
                    if self.cfg.show_news_ticker { "shown" } else { "hidden" }
                ));
                self.rebuild_news(db)?;
            }
            3 => {
                if self.cfg.vetting_enabled {
                    self.disable_vetting_prompt = Some(String::new());
                } else {
                    self.cfg.vetting_enabled = true;
                    self.vetting_enabled = true;
                    let s = self.save_cfg();
                    self.set_flash(format!("Vetting ON · {s}"));
                }
            }
            4 => self.toggle_give_back(db)?,
            5 => {
                self.cfg.news_policy_enabled = !self.cfg.news_policy_enabled;
                let s = self.save_cfg();
                self.set_flash(format!(
                    "Policy & Access news {} · {s}",
                    if self.cfg.news_policy_enabled { "ON" } else { "OFF" }
                ));
                self.rebuild_news(db)?;
            }
            _ => {}
        }
        Ok(())
    }

    fn toggle_give_back(&mut self, db: &Database) -> Result<()> {
        self.give_back_enabled = !self.give_back_enabled;
        self.cfg.give_back_enabled = self.give_back_enabled;
        db.upsert_seed_rule(&SeedRule {
            id: "give-back-endangered".into(),
            name: "Give-Back Endangered Swarms (<5 seeds)".into(),
            rare_seed_threshold: self.cfg.give_back_rare_threshold,
            max_ratio: self.cfg.give_back_max_ratio,
            nvme_quota_gb: self.cfg.give_back_disk_cap_gb,
            enabled: self.give_back_enabled,
        })?;
        let s = self.save_cfg();
        self.set_flash(format!(
            "Give-Back Seeding {} · {s}",
            if self.give_back_enabled { "ON" } else { "OFF" }
        ));
        Ok(())
    }

    // ---- Queue ----

    fn queue_target(&self) -> Option<AgentQueueItem> {
        match self.tab {
            Tab::Dashboard => self.pending_queue.get(self.selected_attn).cloned(),
            Tab::Search if self.search_queue_focus => self.queue.get(self.selected_queue).cloned(),
            _ => None,
        }
    }

    /// Current YOLO Mode value, re-read from config.toml so Web UI toggles show up live.
    fn yolo_mode_now(&mut self) -> bool {
        if let Some(path) = self.config_path.clone()
            && path.exists()
            && let Ok(c) = crate::config::OmogConfig::load(Some(&path))
        {
            self.cfg.agent_queue_auto_approve = c.agent_queue_auto_approve;
        }
        self.cfg.agent_queue_auto_approve
    }

    fn decide_queue(&mut self, db: &Database, approve: bool) -> Result<()> {
        let Some(q) = self.queue_target() else {
            return Ok(());
        };
        if approve && q.terms_gated && q.terms_accepted_at.is_none() {
            self.set_flash(format!("▣ Locked: {} is terms_gated — accept terms on the source site first", q.variant_id));
            return Ok(());
        }
        let status = if approve { "approved" } else { "rejected" };
        match db.set_queue_status(&q.req_id, status) {
            Ok(_) => self.set_flash(format!("Agent Queue: {} {status}", q.variant_id)),
            Err(e) => self.set_flash(format!("Agent Queue: {e}")),
        }
        self.refresh(db)
    }

    // ---- Library seeding (pre-seed auto-vetting hook) ----

    fn toggle_seed(&mut self, db: &Database) -> Result<()> {
        let Some(entry) = self.library.get(self.selected_library).cloned() else {
            return Ok(());
        };
        if entry.seeding_active {
            let engine = self.engine.clone();
            match block_on(crate::vetting::stop_seeding_library_item(db, engine.as_ref(), &entry.id)) {
                Ok(_) => self.set_flash(format!("Stopped seeding {}", entry.id)),
                Err(e) => self.set_flash(format!("Stop seeding failed: {e}")),
            }
        } else if is_held_status(&entry.vetting_status) {
            self.set_flash(format!("Seed disabled: {} is held by vetting (quarantined)", entry.id));
        } else {
            let mut cfg = self.cfg.clone();
            cfg.vetting_enabled = self.vetting_enabled;
            let engine = self.engine.clone();
            match block_on(crate::vetting::seed_library_item(&cfg, db, engine.as_ref(), &entry.id)) {
                Ok(o) => self.set_flash(format!("{}: {}", entry.id, o.message)),
                Err(e) => self.set_flash(format!("Seed failed: {e}")),
            }
        }
        self.refresh(db)
    }

    // ---- Refresh ----

    fn rescan_library(&mut self, db: &Database) -> (usize, usize) {
        if self.library_scanning {
            return (0, 0);
        }
        self.library_scanning = true;
        let entries = db.list_library(None).unwrap_or_default();
        let mut missing = 0;
        for e in &entries {
            // Fast scan: path + size + mtime only (no hashing).
            match std::fs::metadata(&e.dest_path) {
                Ok(meta) => {
                    let _ = meta.len();
                    let _ = meta.modified();
                }
                Err(_) => missing += 1,
            }
        }
        self.library_scanning = false;
        (entries.len(), missing)
    }

    fn refresh_news(&mut self, db: &Database) -> String {
        let policy = self.cfg.news_policy_enabled;
        let suffix = if policy { "" } else { " (Policy off)" };
        if let Some(last) = self.news_last_poll
            && last.elapsed().as_secs() < NEWS_COOLDOWN_SECS
        {
            return format!("News up to date (cached){suffix}");
        }
        if !self.news_network {
            return format!("News up to date (cached){suffix}");
        }
        let before = db
            .list_news_uncapped(&NewsQuery { kinds: vec!["models".into(), "tools".into(), "datasets".into(), "policy".into()], limit: 500, ..Default::default() })
            .map(|v| v.len())
            .unwrap_or(0);
        let poller = crate::news::NewsPoller::for_config(&self.cfg, self.news_fetcher.clone());
        match block_on(poller.refresh(db, policy)) {
            Ok(_) => {
                self.news_last_poll = Some(Instant::now());
                let after = db
                    .list_news_uncapped(&NewsQuery { kinds: vec!["models".into(), "tools".into(), "datasets".into(), "policy".into()], limit: 500, ..Default::default() })
                    .map(|v| v.len())
                    .unwrap_or(0);
                format!("News refreshed · {} new{suffix}", after.saturating_sub(before))
            }
            Err(e) => format!("News refresh failed: {e}"),
        }
    }

    fn reload_config_and_theme(&mut self) {
        if let Some(p) = self.config_path.clone()
            && let Ok(c) = OmogConfig::load(Some(&p))
        {
            self.cfg = c;
            self.vetting_enabled = self.cfg.vetting_enabled;
        }
        self.palette = crate::theme::resolve_tui_palette(&self.cfg);
        self.theme_count = crate::theme::discover_themes(&crate::theme::ThemeDirs::for_config(&self.cfg)).len();
    }

    /// r: refresh only the active tab.
    pub fn refresh_active(&mut self, db: &Database) -> Result<()> {
        let msg = match self.tab {
            Tab::Dashboard => {
                self.refresh(db)?;
                self.refresh_disks();
                self.last_refresh = Instant::now();
                "Refreshed Dashboard · updated 0s ago".to_string()
            }
            Tab::Search => {
                let tools = self.refresh_tools(db);
                self.refresh(db)?;
                if self.search_filter_active() {
                    self.start_live_search();
                    format!("Refreshing Search live across hubs · {tools}")
                } else {
                    format!("Refreshed Search · catalog & Agent Queue · {tools}")
                }
            }
            Tab::Traffic => {
                self.refresh(db)?;
                "Refreshed Traffic · transfers, Quarantine, Give-Back".to_string()
            }
            Tab::Library => {
                let (n, missing) = self.rescan_library(db);
                self.refresh(db)?;
                if missing > 0 {
                    format!("Library rescan complete · {n} items, {missing} missing")
                } else {
                    format!("Library rescan complete · {n} items, no changes")
                }
            }
            Tab::News => {
                let m = self.refresh_news(db);
                self.refresh(db)?;
                m
            }
            Tab::Settings => {
                self.reload_config_and_theme();
                self.refresh(db)?;
                format!("Rescanned Omarchy themes · {} found", self.theme_count)
            }
        };
        self.set_flash(msg);
        Ok(())
    }

    /// Shift+R: global refresh across all subsystems (still honoring cooldowns).
    /// GitHub AI tools discovery (cooldown-guarded; offline falls back to cached/starter tools).
    fn refresh_tools(&mut self, db: &Database) -> String {
        if !self.news_network {
            let n = db.list_catalog_filtered(Some("tool"), None, Some("all")).map(|v| v.len()).unwrap_or(0);
            return format!("{n} tools (cached)");
        }
        let client = crate::adapters::github_tools::HttpRepoSearchClient::new();
        let rep = block_on(crate::adapters::github_tools::discover_github_tools(db, &client, false));
        if rep.cooldown {
            format!("{} tools (GitHub cooldown)", rep.tools_in_catalog)
        } else if rep.discovered == 0 && (rep.rate_limited || rep.failed > 0) {
            format!("GitHub unavailable · {} cached/starter tools", rep.tools_in_catalog)
        } else {
            format!("GitHub tools · {} found · {} in catalog", rep.discovered, rep.tools_in_catalog)
        }
    }

    pub fn refresh_global(&mut self, db: &Database) -> Result<()> {
        self.refresh_tools(db);
        self.rescan_library(db);
        let news = self.refresh_news(db);
        self.reload_config_and_theme();
        self.refresh_disks();
        self.refresh(db)?;
        self.last_refresh = Instant::now();
        self.set_flash(format!("Global refresh complete · {news}"));
        Ok(())
    }

    // ---- News ----

    /// u Pull. Search: queue the selected result. News: resolve the selected article
    /// against the catalog (queue it) or jump to Search with the extracted query.
    fn pull_selected(&mut self, db: &Database) -> Result<()> {
        match self.tab {
            Tab::Search => {
                let Some(item) = self.drops.get(self.selected_drop).cloned() else {
                    self.set_flash("Nothing selected to pull");
                    return Ok(());
                };
                let view = db.inspect_item(&item.id)?;
                let Some(v) = view.variants.first() else {
                    self.set_flash(format!("No pullable variant for {}", item.name));
                    return Ok(());
                };
                if v.terms_gated && v.terms_accepted_at.is_none() {
                    self.inspect_open = true;
                    self.set_flash(format!("Locked: {} is terms_gated, accept terms on the source site first", item.repo_id));
                    return Ok(());
                }
                match db.stage_queue_request("tui", &v.id, "Queued from TUI Search", self.cfg.rig_vram_gb, false) {
                    Ok(q) => {
                        let yolo = self.yolo_mode_now();
                        if yolo && q.status == "pending" {
                            let _ = db.mark_queue_yolo_requested(&q.req_id);
                            self.set_flash(format!("Queued {} ({}) - YOLO Mode ON: daemon will auto-approve", item.repo_id, q.req_id))
                        } else {
                            self.set_flash(format!("Queued {} for approval ({})", item.repo_id, q.req_id))
                        }
                    }
                    Err(e) => self.set_flash(format!("Pull failed: {e}")),
                }
                self.refresh(db)
            }
            Tab::News => {
                let Some(n) = self.news.get(self.selected_news).cloned() else {
                    self.set_flash("No article selected");
                    return Ok(());
                };
                let res = crate::news_pull::pull_from_news(db, &n.id, self.cfg.rig_vram_gb)?;
                if res.action == "queued"
                    && self.yolo_mode_now()
                    && let Some(q) = res.queue.as_ref()
                    && q.status == "pending"
                {
                    let _ = db.mark_queue_yolo_requested(&q.req_id);
                }
                if res.action == "search" {
                    self.tab = Tab::Search;
                    self.search_query = res.query.clone();
                    self.scope_filter = "all".into();
                    self.search_tools_override = None;
                    self.apply_search_vetting_default();
                    self.refresh(db)?;
                    let count = self.drops.len();
                    self.set_flash(format!("Searching catalog for '{}'... {count} matches (v cycles vetting to A)", res.query));
                } else {
                    self.set_flash(res.message.clone());
                    self.refresh(db)?;
                }
                Ok(())
            }
            _ => {
                self.set_flash("Pull works on Search results and News articles");
                Ok(())
            }
        }
    }

    fn open_news_article(&mut self, db: &Database) -> Result<()> {
        if let Some(item) = self.news.get(self.selected_news) {
            let id = item.id.clone();
            if item.kind != "policy" || self.cfg.news_policy_enabled {
                let _ = db.mark_news_read(&id);
            }
            self.set_flash("Article opened · marked read");
        }
        self.rebuild_news(db)
    }

    fn open_ticker_in_news(&mut self, db: &Database) -> Result<()> {
        let Some(item) = self.ticker.get(self.ticker_idx).cloned() else {
            return Ok(());
        };
        self.tab = Tab::News;
        self.rebuild_news(db)?;
        if let Some(pos) = self.news.iter().position(|n| n.id == item.id) {
            self.selected_news = pos;
        }
        self.open_news_article(db)?;
        self.clamp_selections();
        Ok(())
    }
}

fn sync_state(ts: &mut TableState, sel: usize, len: usize) {
    if len == 0 {
        ts.select(None);
        *ts.offset_mut() = 0;
    } else {
        ts.select(Some(sel.min(len - 1)));
        if ts.offset() >= len {
            *ts.offset_mut() = sel.min(len - 1);
        }
    }
}


// ---------------------------------------------------------------------------
// Key handling
// ---------------------------------------------------------------------------

/// Handle one key press. Returns false when the user asked to quit.
pub fn handle_key(
    st: &mut TuiState,
    db: &Database,
    code: KeyCode,
    modifiers: KeyModifiers,
) -> Result<bool> {
    // Typed "DISABLE VETTING" confirmation guard.
    if let Some(buf) = st.disable_vetting_prompt.as_mut() {
        match code {
            KeyCode::Esc => {
                st.disable_vetting_prompt = None;
                st.set_flash("Vetting stays ON");
            }
            KeyCode::Backspace => {
                buf.pop();
            }
            KeyCode::Enter => {
                let typed = buf.clone();
                st.disable_vetting_prompt = None;
                match validate_vetting_override(false, Some(typed.as_str())) {
                    Ok(()) => {
                        st.cfg.vetting_enabled = false;
                        st.vetting_enabled = false;
                        let s = st.save_cfg();
                        st.set_flash(format!("⚠ Vetting OFF · items will be stamped UNVETTED · {s}"));
                    }
                    Err(_) => st.set_flash(format!("Confirmation did not match \"{DISABLE_VETTING_PHRASE}\" · Vetting stays ON")),
                }
            }
            KeyCode::Char(c) if !modifiers.contains(KeyModifiers::CONTROL) => buf.push(c),
            _ => {}
        }
        return Ok(true);
    }

    // About modal traps keys; Esc or i closes without touching any state; arrows/PgUp/PgDn scroll.
    if st.about_open {
        match code {
            KeyCode::Esc | KeyCode::Char('i') => {
                st.about_open = false;
                st.about_scroll = 0;
            }
            KeyCode::Down | KeyCode::Char('j') => {
                st.about_scroll = st.about_scroll.saturating_add(1).min(40);
            }
            KeyCode::Up | KeyCode::Char('k') => {
                st.about_scroll = st.about_scroll.saturating_sub(1);
            }
            KeyCode::PageDown => {
                st.about_scroll = st.about_scroll.saturating_add(10).min(40);
            }
            KeyCode::PageUp => {
                st.about_scroll = st.about_scroll.saturating_sub(10);
            }
            KeyCode::Home | KeyCode::Char('g') => st.about_scroll = 0,
            KeyCode::End | KeyCode::Char('G') => st.about_scroll = 40,
            _ => {}
        }
        return Ok(true);
    }

    // Keybinds modal traps keys; Esc or ? closes without touching any state; arrows/PgUp/PgDn scroll.
    if st.keybinds_open {
        match code {
            KeyCode::Esc | KeyCode::Char('?') => {
                st.keybinds_open = false;
                st.keybinds_scroll = 0;
            }
            KeyCode::Down | KeyCode::Char('j') => {
                st.keybinds_scroll = st.keybinds_scroll.saturating_add(1).min(40);
            }
            KeyCode::Up | KeyCode::Char('k') => {
                st.keybinds_scroll = st.keybinds_scroll.saturating_sub(1);
            }
            KeyCode::PageDown => {
                st.keybinds_scroll = st.keybinds_scroll.saturating_add(8).min(40);
            }
            KeyCode::PageUp => {
                st.keybinds_scroll = st.keybinds_scroll.saturating_sub(8);
            }
            KeyCode::Home | KeyCode::Char('g') => {
                st.keybinds_scroll = 0;
            }
            _ => {}
        }
        return Ok(true);
    }

    // Text input: every printable key (including ?, r, digits) is typed.
    if st.search_mode {
        match code {
            KeyCode::Esc => st.clear_search(db)?,
            KeyCode::Enter => {
                let was_search = st.input_target == InputTarget::Search;
                st.leave_input();
                if was_search && st.search_filter_active() {
                    st.start_live_search();
                }
            }
            KeyCode::Backspace => {
                st.active_input_mut().pop();
                st.search_query_changed(db)?;
            }
            KeyCode::Char('u') if modifiers.contains(KeyModifiers::CONTROL) => {
                st.active_input_mut().clear();
                st.search_query_changed(db)?;
            }
            KeyCode::Char(c) if !modifiers.contains(KeyModifiers::CONTROL) => {
                st.active_input_mut().push(c);
                st.search_query_changed(db)?;
            }
            _ => {}
        }
        return Ok(true);
    }

    // Inspect overlay.
    if st.inspect_open {
        match code {
            KeyCode::Esc | KeyCode::Enter | KeyCode::Char('q') if code != KeyCode::Char('q') => {
                st.inspect_open = false;
            }
            KeyCode::Char('j') | KeyCode::Down => st.move_down(db)?,
            KeyCode::Char('k') | KeyCode::Up => st.move_up(db)?,
            KeyCode::PageDown => st.page_down(db)?,
            KeyCode::PageUp => st.page_up(db)?,
            _ => {}
        }
        return Ok(true);
    }

    match code {
        KeyCode::Char('q') => return Ok(false),
        KeyCode::Char('?') => { st.keybinds_open = true; st.keybinds_scroll = 0; },
        KeyCode::Char('i') => { st.about_open = true; st.about_scroll = 0; },
        KeyCode::Char('1') => st.switch_tab(Tab::Dashboard),
        KeyCode::Char('2') => st.switch_tab(Tab::Search),
        KeyCode::Char('3') => st.switch_tab(Tab::Traffic),
        KeyCode::Char('4') => st.switch_tab(Tab::Library),
        KeyCode::Char('5') => st.switch_tab(Tab::News),
        KeyCode::Char('6') | KeyCode::Char('S') | KeyCode::Char('s') if code != KeyCode::Char('s') || st.tab != Tab::Library => {
            st.switch_tab(Tab::Settings)
        }
        KeyCode::Char('s') if st.tab == Tab::Library => st.toggle_seed(db)?,
        KeyCode::Char('/') => st.begin_search(),
        KeyCode::Char('u') => st.pull_selected(db)?,
        KeyCode::Char('r') => st.refresh_active(db)?,
        KeyCode::Char('R') => st.refresh_global(db)?,
        KeyCode::Esc => {
            if st.tab == Tab::Search && st.search_filter_active() {
                st.clear_search(db)?;
            } else if st.tab == Tab::Library && !st.library_query.is_empty() {
                st.library_query.clear();
                st.refresh(db)?;
            } else if st.tab == Tab::News && !st.news_query.is_empty() {
                st.news_query.clear();
                st.refresh(db)?;
            } else if st.tab != Tab::Dashboard {
                st.switch_tab(Tab::Dashboard);
            }
        }
        KeyCode::Char('f') if st.tab == Tab::Search => {
            st.cycle_scope();
            st.reset_filtered_panes();
            st.refresh(db)?;
            if st.search_filter_active() {
                st.start_live_search();
            }
        }
        KeyCode::Char('v') if st.tab == Tab::Search => {
            st.search_vetting = match st.search_vetting.as_str() {
                "vetted" => "unvetted",
                "unvetted" => "all",
                _ => "vetted",
            }
            .to_string();
            if st.scope_filter == "tool" {
                st.search_tools_override = Some(st.search_vetting.clone());
            }
            st.reset_filtered_panes();
            st.refresh(db)?;
            if st.search_filter_active() {
                st.start_live_search();
            }
        }
        KeyCode::Char('v') if matches!(st.tab, Tab::Traffic | Tab::Library | Tab::Dashboard) => {
            st.cycle_vetting_filter();
            st.reset_filtered_panes();
            st.refresh(db)?;
        }
        KeyCode::Char('a') if st.tab == Tab::Search => {
            st.search_queue_focus = !st.search_queue_focus;
            st.focused_pane = if st.search_queue_focus { Pane::Queue } else { Pane::Drops };
        }
        KeyCode::Tab | KeyCode::Char(']') | KeyCode::Right | KeyCode::Char('l') => st.cycle_sub(db, false)?,
        KeyCode::BackTab | KeyCode::Char('[') | KeyCode::Left | KeyCode::Char('h') => st.cycle_sub(db, true)?,
        KeyCode::Char('j') | KeyCode::Down => st.move_down(db)?,
        KeyCode::Char('k') | KeyCode::Up => st.move_up(db)?,
        KeyCode::PageDown => st.page_down(db)?,
        KeyCode::PageUp => st.page_up(db)?,
        KeyCode::Home => st.move_home(db)?,
        KeyCode::End => st.move_end(db)?,
        KeyCode::Char('y') => st.decide_queue(db, true)?,
        KeyCode::Char('n') if st.tab == Tab::Dashboard && st.pending_queue.is_empty() => st.ticker_next(),
        KeyCode::Char('n') => st.decide_queue(db, false)?,
        KeyCode::Char('p') if st.tab == Tab::Dashboard => {
            st.ticker_paused = !st.ticker_paused;
            st.set_flash(if st.ticker_paused { "Ticker paused" } else { "Ticker resumed" });
        }
        KeyCode::Char(',') | KeyCode::Char('<') if st.tab == Tab::Dashboard => st.ticker_prev(),
        KeyCode::Char('>') | KeyCode::Char('.') if st.tab == Tab::Dashboard => st.ticker_next(),
        KeyCode::Char(' ') | KeyCode::Enter => match st.tab {
            Tab::Dashboard => {
                if code == KeyCode::Enter {
                    st.open_ticker_in_news(db)?;
                }
            }
            Tab::Search => {
                if st.search_queue_focus {
                    if code == KeyCode::Enter {
                        st.inspect_open = false;
                    }
                } else if !st.drops.is_empty() {
                    st.inspect_open = true;
                    st.focused_pane = Pane::Inspect;
                }
            }
            Tab::Library => {
                if code == KeyCode::Enter {
                    st.toggle_seed(db)?;
                }
            }
            Tab::News => st.open_news_article(db)?,
            Tab::Settings => st.toggle_setting(db)?,
            Tab::Traffic => {
                if st.traffic_sub == 4 {
                    st.toggle_give_back(db)?;
                } else {
                    st.quarantine_expanded = !st.quarantine_expanded;
                }
            }
        },
        KeyCode::Char(c @ '7'..='9') if st.tab == Tab::News => {
            let i = (c as u8 - b'7') as usize;
            st.news_kinds[i] = !st.news_kinds[i];
            st.selected_news = 0;
            st.rebuild_news(db)?;
            st.clamp_selections();
        }
        _ => {}
    }
    Ok(true)
}

// ---------------------------------------------------------------------------
// Drawing
// ---------------------------------------------------------------------------

#[derive(Clone, Copy)]
struct Pal {
    accent: Color,
    fg: Color,
    strong: Color,
    bg: Color,
    ok: Color,
    warn: Color,
    danger: Color,
    tool: Color,
    border: Color,
}

impl Pal {
    fn of(st: &TuiState) -> Self {
        let p = &st.palette;
        Self {
            accent: ThemePalette::color_rgb(&p.accent),
            fg: ThemePalette::color_rgb(&p.foreground),
            strong: ThemePalette::color_rgb(&p.bright_foreground),
            bg: ThemePalette::color_rgb(&p.background),
            ok: ThemePalette::color_rgb(&p.green),
            warn: ThemePalette::color_rgb(&p.yellow),
            danger: ThemePalette::color_rgb(&p.red),
            tool: ThemePalette::color_rgb(&p.magenta),
            border: ThemePalette::color_rgb(&p.foreground),
        }
    }
}

fn block(title: impl Into<String>, active: bool, pal: &Pal) -> Block<'static> {
    let style = if active {
        Style::default().fg(pal.accent).add_modifier(Modifier::BOLD)
    } else {
        Style::default().fg(pal.border)
    };
    let t = title.into();
    Block::default()
        .title(Span::styled(format!("{}{t} ", if active { "▶ " } else { "" }), style))
        .borders(Borders::ALL)
        .border_type(if active { BorderType::Thick } else { BorderType::Plain })
        .border_style(style)
}

fn highlight_style(accent: Color, active: bool) -> Style {
    if active {
        Style::default().fg(accent).add_modifier(Modifier::BOLD | Modifier::REVERSED)
    } else {
        Style::default().add_modifier(Modifier::BOLD | Modifier::UNDERLINED)
    }
}

fn centered_message(f: &mut Frame, inner: Rect, lines: Vec<Line<'static>>) {
    let h = (lines.len() as u16).min(inner.height);
    let y = inner.y + inner.height.saturating_sub(h) / 2;
    let mid = Rect { x: inner.x, y, width: inner.width, height: h };
    f.render_widget(Paragraph::new(lines).alignment(Alignment::Center), mid);
}

fn centered_rect(area: Rect, pct_w: u16, pct_h: u16) -> Rect {
    let w = (area.width * pct_w / 100).max(20).min(area.width);
    let h = (area.height * pct_h / 100).max(5).min(area.height);
    Rect { x: area.x + (area.width - w) / 2, y: area.y + (area.height - h) / 2, width: w, height: h }
}

fn render_top_bar(f: &mut Frame, area: Rect, st: &TuiState, pal: &Pal) {
    let compact = area.width < 124;
    let mut spans = vec![Span::styled(" omog ", Style::default().fg(pal.accent).add_modifier(Modifier::BOLD))];
    for tab in Tab::ALL {
        let active = tab == st.tab;
        let style = if active {
            Style::default().fg(pal.bg).bg(pal.accent).add_modifier(Modifier::BOLD)
        } else {
            Style::default().fg(pal.strong).add_modifier(Modifier::BOLD)
        };
        let label = if compact { tab.short_label().to_string() } else { tab.label().to_string() };
        spans.push(Span::styled(format!(" {label} "), style));
        spans.push(Span::raw(if compact { "" } else { " " }));
    }
    let vet = if st.vetting_enabled {
        Span::styled(if compact { " VET:ON " } else { " VETTING: ON " }, Style::default().fg(pal.ok).add_modifier(Modifier::BOLD))
    } else {
        Span::styled(if compact { " ⚠ UNVETTED " } else { " ⚠ VETTING: OFF · UNVETTED " }, Style::default().fg(pal.bg).bg(pal.warn).add_modifier(Modifier::BOLD))
    };
    let gb = Span::styled(
        format!("{}{} ", if compact { " GB:" } else { " GIVE-BACK: " }, if st.give_back_enabled { "ON" } else { "OFF" }),
        Style::default()
            .fg(if st.give_back_enabled { pal.ok } else { pal.fg })
            .add_modifier(Modifier::BOLD),
    );
    let used: usize = spans.iter().map(|s| s.content.chars().count()).sum();
    let right_len = vet.content.chars().count() + gb.content.chars().count() + 1;
    let pad = (area.width as usize).saturating_sub(used + right_len);
    spans.push(Span::raw(" ".repeat(pad)));
    spans.push(vet);
    spans.push(gb);
    f.render_widget(Paragraph::new(Line::from(spans)), area);
}

fn footer_hints(tab: Tab) -> String {
    let specific = match tab {
        Tab::Dashboard => "y/n queue · n/,/p ticker · Enter open story",
        Tab::Search => "f category · v A/V/NV · a queue · Enter inspect · y/n queue",
        Tab::Traffic => "[ ] sub-tabs · v A/V/NV",
        Tab::Library => "[ ] section · / filter · s/Enter seed",
        Tab::News => "/ filter · 7/8/9 categories · Enter read",
        Tab::Settings => "[ ] section · ↑↓ rows · Enter/Space toggle/edit",
    };
    format!("HINTS  1-6 tabs · ↑↓ nav · {specific} · r refresh · Shift+R all · / search · ? keybinds · i about")
}

fn render_footer(f: &mut Frame, area: Rect, st: &TuiState, pal: &Pal) {
    let rows = Layout::default()
        .direction(Direction::Vertical)
        .constraints([Constraint::Length(1), Constraint::Length(1)])
        .split(area);
    let status = match &st.flash {
        Some((m, _)) => Span::styled(format!(" STATUS  {m} "), Style::default().fg(pal.bg).bg(pal.accent).add_modifier(Modifier::BOLD)),
        None => {
            let base = if st.status_msg.is_empty() {
                format!(
                    "STATUS  ■ daemon local · {} items · {} transfers · Agent Queue {} · Quarantine {} · vetting {}",
                    st.drops_total.max(st.drops.len()),
                    st.transfers.len(),
                    st.pending_queue.len(),
                    st.quarantine_count,
                    if st.vetting_enabled { "ON" } else { "OFF" }
                )
            } else {
                format!("STATUS  {}", st.status_msg)
            };
            Span::styled(base, Style::default().fg(pal.strong))
        }
    };
    f.render_widget(Paragraph::new(Line::from(status)), rows[0]);
    f.render_widget(
        Paragraph::new(Line::from(Span::styled(footer_hints(st.tab), Style::default().fg(pal.fg)))),
        rows[1],
    );
}

/// High-contrast foreground for text rendered on top of an accent background.
fn contrast_fg_on(color: Color) -> Color {
    match color {
        Color::Rgb(r, g, b) => {
            let lum = 0.2126 * (r as f32) + 0.7152 * (g as f32) + 0.0722 * (b as f32);
            if lum > 155.0 {
                Color::Rgb(16, 16, 20)
            } else {
                Color::Rgb(255, 255, 255)
            }
        }
        _ => Color::White,
    }
}

/// Active/focused search box shared across 2 SEARCH, 4 LIBRARY, and 5 NEWS:
/// unchanged idle border color, full inner background filled with theme accent,
/// high-contrast text, and only `Search: <query>█` with no instructional text.
fn render_active_search_box(f: &mut Frame, area: Rect, query: &str, pal: &Pal) {
    let b = Block::default()
        .borders(Borders::ALL)
        .border_style(Style::default().fg(pal.border));
    let inner = b.inner(area);
    f.render_widget(b, area);
    let fill = Style::default()
        .fg(contrast_fg_on(pal.accent))
        .bg(pal.accent)
        .add_modifier(Modifier::BOLD);
    // Fill every single cell of the inner rect solid with the accent background,
    // and use a thin caret (`▏`) so a light-theme foreground never visually splits the bar.
    f.buffer_mut().set_style(inner, fill);
    f.render_widget(
        Paragraph::new(Line::from(format!(" Search: {query}▏"))).style(fill),
        inner,
    );
}

/// Always-visible Search bar on 2 SEARCH: idle prompt, live typing, loading spinner, or kept filter.
fn render_search_strip(f: &mut Frame, area: Rect, st: &TuiState, pal: &Pal) {
    let inverted = Style::default().fg(pal.bg).bg(pal.accent).add_modifier(Modifier::BOLD);
    let spinner_frames = ["⠋", "⠙", "⠹", "⠸", "⠼", "⠴", "⠦", "⠧", "⠇", "⠏"];
    let spin = spinner_frames[st.search_spinner % spinner_frames.len()];
    let count_style = if st.search_filter_active() && st.drops.is_empty() && !st.search_loading {
        Style::default().fg(pal.bg).bg(pal.warn).add_modifier(Modifier::BOLD)
    } else {
        inverted
    };
    let q = st.search_query.trim();
    if st.search_mode && st.input_target == InputTarget::Search {
        render_active_search_box(f, area, &st.search_query, pal);
    } else if st.search_loading {
        let line = Line::from(vec![
            Span::styled(format!(" {spin} Searching live hubs for \"{q}\"… "), inverted),
            Span::styled("  Esc: cancel ", inverted),
        ]);
        let para = Paragraph::new(line).style(inverted).block(
            Block::default()
                .title(Span::styled(" SEARCHING LIVE ", Style::default().fg(pal.accent).add_modifier(Modifier::BOLD)))
                .borders(Borders::ALL)
                .border_type(BorderType::Thick)
                .border_style(Style::default().fg(pal.accent).add_modifier(Modifier::BOLD)),
        );
        f.render_widget(para, area);
    } else if st.search_filter_active() {
        let line = Line::from(vec![
            Span::styled(format!(" ★ filter: \"{q}\" "), inverted),
            Span::styled(format!("  · {} · ", st.search_match_label()), count_style),
            Span::styled("  Esc: clear filter · /: edit search ", inverted),
        ]);
        let para = Paragraph::new(line).style(inverted).block(
            Block::default()
                .title(Span::styled(" FILTER ACTIVE ", Style::default().fg(pal.accent).add_modifier(Modifier::BOLD)))
                .borders(Borders::ALL)
                .border_type(BorderType::Thick)
                .border_style(Style::default().fg(pal.accent).add_modifier(Modifier::BOLD)),
        );
        f.render_widget(para, area);
    } else {
        let full = " Search models, tools, datasets... ( / )  · live across OpenFace · Bit Face · NostrFace · Pirate Face · Swarm Finder · HF · ModelScope · GitHub ";
        let text = if full.chars().count() <= area.width.saturating_sub(2) as usize {
            full.to_string()
        } else {
            " / Search: OpenFace · Bit Face · NostrFace · Pirate Face · Swarm Finder · HF · ModelScope · GitHub".to_string()
        };
        let width = area.width.saturating_sub(2) as usize;
        let text = if text.chars().count() <= width {
            text
        } else {
            " / OpenFace, BitFace, NostrFace, PirateFace, SwarmFinder, HF, ModelScope, GitHub".to_string()
        };
        let para = Paragraph::new(Line::from(Span::styled(
            text,
            Style::default().fg(pal.strong),
        ))).wrap(Wrap { trim: true }).block(
            Block::default()
                .borders(Borders::ALL)
                .border_style(Style::default().fg(pal.border)),
        );
        f.render_widget(para, area);
    }
}

fn avnv_spans(st: &TuiState, pal: &Pal) -> Vec<Span<'static>> {
    avnv_spans_for(st, pal, &st.vetting_filter)
}

fn avnv_spans_for(_st: &TuiState, pal: &Pal, current: &str) -> Vec<Span<'static>> {
    let mut v = vec![Span::styled(" VETTING ", Style::default().fg(pal.fg).add_modifier(Modifier::BOLD))];
    for (val, label) in [("all", "A"), ("vetted", "V"), ("unvetted", "NV")] {
        let on = current == val;
        v.push(Span::styled(
            format!(" {label} "),
            if on {
                Style::default().fg(pal.bg).bg(pal.accent).add_modifier(Modifier::BOLD)
            } else {
                Style::default().fg(pal.strong)
            },
        ));
        v.push(Span::raw(" "));
    }
    v.push(Span::styled("(v) ", Style::default().fg(pal.fg)));
    v
}

fn category_spans(st: &TuiState, pal: &Pal) -> Vec<Span<'static>> {
    let mut v = Vec::new();
    for (val, label) in [("all", "All"), ("model", "Models"), ("tool", "Tools"), ("dataset", "Datasets")] {
        let on = st.scope_filter == val;
        v.push(Span::styled(
            format!(" {label} "),
            if on {
                Style::default().fg(pal.bg).bg(pal.accent).add_modifier(Modifier::BOLD)
            } else {
                Style::default().fg(pal.strong)
            },
        ));
        v.push(Span::styled(" · ", Style::default().fg(pal.fg)));
    }
    v.push(Span::styled("(f)", Style::default().fg(pal.fg)));
    v
}

fn sub_spans(labels: Vec<String>, current: usize, pal: &Pal) -> Vec<Span<'static>> {
    let mut v = Vec::new();
    for (i, l) in labels.into_iter().enumerate() {
        let on = i == current;
        v.push(Span::styled(
            format!("[ {l} ]"),
            if on {
                Style::default().fg(pal.bg).bg(pal.accent).add_modifier(Modifier::BOLD)
            } else {
                Style::default().fg(pal.strong).add_modifier(Modifier::BOLD)
            },
        ));
        v.push(Span::raw("  "));
    }
    v.push(Span::styled("([ ] / Tab)", Style::default().fg(pal.fg)));
    v
}

#[allow(clippy::too_many_arguments)]
fn stateful_table(
    f: &mut Frame,
    area: Rect,
    block: Block<'static>,
    header: Vec<&'static str>,
    widths: Vec<Constraint>,
    rows: Vec<Row<'static>>,
    state: &mut TableState,
    pal: &Pal,
    active: bool,
) {
    let table = Table::new(rows, widths)
        .header(Row::new(header).style(Style::default().fg(pal.strong).add_modifier(Modifier::BOLD)))
        .block(block)
        .row_highlight_style(highlight_style(pal.accent, active))
        .highlight_symbol(if active { "▸ " } else { "· " });
    f.render_stateful_widget(table, area, state);
}

pub fn draw_dashboard(f: &mut Frame, st: &mut TuiState) {
    let pal = Pal::of(st);
    let strip = st.search_strip_visible();
    let outer = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(1),
            Constraint::Length(if strip { 3 } else { 0 }),
            Constraint::Min(5),
            Constraint::Length(2),
        ])
        .split(f.area());
    render_top_bar(f, outer[0], st, &pal);
    if strip {
        render_search_strip(f, outer[1], st, &pal);
    }
    let body = outer[2];
    match st.tab {
        Tab::Dashboard => draw_home(f, body, st, &pal),
        Tab::Search => draw_search(f, body, st, &pal),
        Tab::Traffic => draw_traffic(f, body, st, &pal),
        Tab::Library => draw_library(f, body, st, &pal),
        Tab::News => draw_news(f, body, st, &pal),
        Tab::Settings => draw_settings(f, body, st, &pal),
    }
    render_footer(f, outer[3], st, &pal);

    if st.inspect_open && st.tab == Tab::Search {
        let area = centered_rect(f.area(), 80, 80);
        f.render_widget(Clear, area);
        draw_inspect(f, area, st, &pal, true);
    }
    if st.keybinds_open {
        draw_keybinds_modal(f, st, &pal);
    }
    if st.about_open {
        draw_about_modal(f, st, &pal);
    }
    if let Some(buf) = &st.disable_vetting_prompt {
        let area = centered_rect(f.area(), 70, 30);
        f.render_widget(Clear, area);
        let lines = vec![
            Line::from(Span::styled("⚠ Turning vetting OFF stamps promoted / seeded items UNVETTED.", Style::default().fg(pal.warn).add_modifier(Modifier::BOLD))),
            Line::from(""),
            Line::from(vec![
                Span::styled(format!("Type \"{DISABLE_VETTING_PHRASE}\" to confirm: "), Style::default().fg(pal.strong).add_modifier(Modifier::BOLD)),
                Span::styled(format!("{buf}█"), Style::default().fg(pal.warn).add_modifier(Modifier::BOLD)),
            ]),
            Line::from(""),
            Line::from("Enter: confirm · Esc: cancel (vetting stays ON)"),
        ];
        f.render_widget(
            Paragraph::new(lines).wrap(Wrap { trim: false }).block(
                Block::default()
                    .title(Span::styled(" DISABLE VETTING ", Style::default().fg(pal.warn).add_modifier(Modifier::BOLD)))
                    .borders(Borders::ALL)
                    .border_type(BorderType::Thick)
                    .border_style(Style::default().fg(pal.warn)),
            ),
            area,
        );
    }
}

// ---- 1 DASHBOARD ----------------------------------------------------------

fn vitals_lines(st: &TuiState, pal: &Pal) -> Vec<Line<'static>> {
    let mut lines = Vec::new();
    let label = |s: &str| Span::styled(format!(" {:<16}", s), Style::default().fg(pal.fg).add_modifier(Modifier::BOLD));
    let value = |s: String| Span::styled(s, Style::default().fg(pal.strong).add_modifier(Modifier::BOLD));
    let widgets = if st.cfg.dashboard_vitals.is_empty() {
        crate::config::default_dashboard_vitals()
    } else {
        st.cfg.dashboard_vitals.clone()
    };
    let active = st.transfers.iter().filter(|t| !matches!(t.stage.as_str(), "quarantined" | "done" | "complete" | "completed")).count();
    for w in widgets {
        match w.as_str() {
            "live_throughput" => lines.push(Line::from(vec![label("Live Throughput"), value("↓ — / ↑ — MB/s".into()), Span::styled("  (idle)", Style::default().fg(pal.fg))])),
            "active_swarms" => lines.push(Line::from(vec![label("Active Swarms"), value(format!("{active}"))])),
            "nvme_staging" => {
                let s = match st.vitals_disks.0 {
                    Some((u, t)) => format!("{} used / {}", fmt_bytes(u), fmt_bytes(t)),
                    None => "—".into(),
                };
                lines.push(Line::from(vec![label("NVMe Staging"), value(s), Span::styled(format!("  {}", st.cfg.staging_dir.display()), Style::default().fg(pal.fg))]));
            }
            "archive_space" => {
                let s = match st.vitals_disks.1 {
                    Some((u, t)) => format!("{} free / {}", fmt_bytes(t.saturating_sub(u)), fmt_bytes(t)),
                    None => "—".into(),
                };
                lines.push(Line::from(vec![label("Archive Space"), value(s), Span::styled(format!("  {}", st.cfg.weights_library_dir.display()), Style::default().fg(pal.fg))]));
            }
            "vetting_gate" => {
                let vetted = st.library_all.iter().filter(|e| e.vetting_status == "vetted").count();
                let unv = st.library_all.iter().filter(|e| e.vetting_status == "unvetted").count();
                let (txt, col) = if st.vetting_enabled {
                    (format!("■ ON · {vetted} vetted"), pal.ok)
                } else {
                    (format!("⚠ OFF · {unv} unvetted"), pal.warn)
                };
                lines.push(Line::from(vec![label("Vetting Gate"), Span::styled(txt, Style::default().fg(col).add_modifier(Modifier::BOLD))]));
            }
            "gpu_vram" => lines.push(Line::from(vec![label("GPU / VRAM"), value(format!("{:.0} GB rig", st.cfg.rig_vram_gb))])),
            "give_back_ratio" => lines.push(Line::from(vec![label("Give-Back Ratio"), value(format!("{:.1} max · {}", st.cfg.give_back_max_ratio, if st.give_back_enabled { "ON" } else { "OFF" }))])),
            _ => {}
        }
    }
    lines
}

fn draw_home(f: &mut Frame, area: Rect, st: &mut TuiState, pal: &Pal) {
    let ticker_on = st.cfg.show_news_ticker;
    let rows = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(9),
            Constraint::Min(4),
            Constraint::Length(if ticker_on { 3 } else { 0 }),
        ])
        .split(area);
    let attn = st.need_attention_count();
    if attn == 0 {
        render_vitals(f, rows[0], st, pal, true);
    } else if area.width < NARROW_COLS {
        let split = Layout::default()
            .direction(Direction::Vertical)
            .constraints([Constraint::Percentage(50), Constraint::Percentage(50)])
            .split(rows[0]);
        render_attention(f, split[0], st, pal);
        render_vitals(f, split[1], st, pal, false);
    } else {
        let split = Layout::default()
            .direction(Direction::Horizontal)
            .constraints([Constraint::Percentage(70), Constraint::Percentage(30)])
            .split(rows[0]);
        render_vitals(f, split[0], st, pal, false);
        render_attention(f, split[1], st, pal);
    }
    render_combined(f, rows[1], st, pal);
    if ticker_on {
        render_ticker(f, rows[2], st, pal);
    }
}

fn render_vitals(f: &mut Frame, area: Rect, st: &TuiState, pal: &Pal, calm_chip: bool) {
    let mut title_extra = String::new();
    if calm_chip {
        title_extra = " · Attention: 0 ✓".into();
    }
    let b = block(format!("VITALS{title_extra}"), false, pal);
    let lines = vitals_lines(st, pal);
    f.render_widget(Paragraph::new(lines).block(b), area);
}

fn render_attention(f: &mut Frame, area: Rect, st: &mut TuiState, pal: &Pal) {
    let n = st.need_attention_count();
    let b = Block::default()
        .title(Span::styled(format!(" ! NEED ATTN. [{n}] "), Style::default().fg(pal.warn).add_modifier(Modifier::BOLD)))
        .borders(Borders::ALL)
        .border_type(BorderType::Thick)
        .border_style(Style::default().fg(pal.warn).add_modifier(Modifier::BOLD));
    let mut lines = vec![Line::from(Span::styled(
        format!(" Agent Queue: {}   Quarantine: {}", st.pending_queue.len(), st.quarantine_count),
        Style::default().fg(pal.strong).add_modifier(Modifier::BOLD),
    ))];
    let inner_h = area.height.saturating_sub(3) as usize;
    for (i, q) in st.pending_queue.iter().enumerate().take(inner_h.max(1)) {
        let lock = if q.terms_gated { " ▣ terms_gated" } else { "" };
        let sel = i == st.selected_attn;
        let style = if sel {
            Style::default().fg(pal.accent).add_modifier(Modifier::BOLD | Modifier::REVERSED)
        } else {
            Style::default().fg(pal.fg)
        };
        lines.push(Line::from(Span::styled(
            format!("{} {} · {}{lock}", if sel { "▸" } else { " " }, q.agent_id, q.variant_id),
            style,
        )));
    }
    if st.quarantine_count > 0 {
        lines.push(Line::from(Span::styled(format!(" ! {} quarantined — press 3 then Quarantine", st.quarantine_count), Style::default().fg(pal.danger).add_modifier(Modifier::BOLD))));
    }
    if !st.pending_queue.is_empty() {
        lines.push(Line::from(Span::styled(" y approve · n reject ", Style::default().fg(pal.ok).add_modifier(Modifier::BOLD))));
    }
    f.render_widget(Paragraph::new(lines).block(b), area);
}

fn transfer_row(st: &TuiState, t: &TransferRecord, pal: &Pal) -> Row<'static> {
    let frac = if t.total_bytes > 0 { t.progress_bytes as f64 / t.total_bytes as f64 } else { 0.0 };
    let ty = type_letter(&st.transfer_type(t)).to_string();
    let dir = if t.seed_rule_id.is_some() || t.stage.contains("seed") || t.stage.contains("upload") { "↑" } else { "↓" };
    let style = if t.stage == "quarantined" {
        Style::default().fg(pal.danger)
    } else if t.vetting_status == "unvetted" {
        Style::default().fg(pal.warn)
    } else {
        Style::default().fg(pal.fg)
    };
    Row::new(vec![
        Cell::from(format!("{dir} {ty}")),
        Cell::from(t.variant_id.clone()),
        Cell::from(t.stage.clone()),
        Cell::from(progress_bar(frac, 12)),
        Cell::from(format!("{} / {}", fmt_bytes(t.progress_bytes), fmt_bytes(t.total_bytes))),
        Cell::from("—".to_string()),
        Cell::from("—".to_string()),
        Cell::from(if t.vetting_status == "unvetted" { "NV" } else { "V" }.to_string()),
    ])
    .style(style)
}

const TRANSFER_HEADER: [&str; 8] = ["Dir/Type", "Item", "Status", "Progress", "Size", "Speed", "ETA", "Vet"];

fn transfer_widths() -> Vec<Constraint> {
    vec![
        Constraint::Length(9),
        Constraint::Min(16),
        Constraint::Length(13),
        Constraint::Length(19),
        Constraint::Length(19),
        Constraint::Length(6),
        Constraint::Length(5),
        Constraint::Length(4),
    ]
}

fn render_combined(f: &mut Frame, area: Rect, st: &mut TuiState, pal: &Pal) {
    let n = st.dashboard_transfers.len();
    let b = block(format!("DOWNLOADS / UPLOADS ({n})"), false, pal);
    if n == 0 {
        let inner = b.inner(area);
        f.render_widget(b, area);
        centered_message(
            f,
            inner,
            vec![Line::from(Span::styled(
                "No active transfers — press / to search or 3 for Traffic",
                Style::default().fg(pal.strong).add_modifier(Modifier::BOLD),
            ))],
        );
        return;
    }
    let rows = st.dashboard_transfers.iter().map(|t| transfer_row(st, t, pal)).collect();
    stateful_table(f, area, b, TRANSFER_HEADER.to_vec(), transfer_widths(), rows, &mut st.swarm_state, pal, false);
}

fn render_ticker(f: &mut Frame, area: Rect, st: &TuiState, pal: &Pal) {
    let b = Block::default()
        .borders(Borders::ALL)
        .border_style(Style::default().fg(pal.border))
        .title(Span::styled(" NEWS ", Style::default().fg(pal.accent).add_modifier(Modifier::BOLD)));
    let inner = b.inner(area);
    f.render_widget(b, area);
    if st.ticker.is_empty() {
        f.render_widget(
            Paragraph::new(Line::from(Span::styled("No news yet — press 5 for News, r to refresh", Style::default().fg(pal.fg)))),
            inner,
        );
        return;
    }
    let idx = st.ticker_idx.min(st.ticker.len() - 1);
    let item = &st.ticker[idx];
    let mut spans = vec![Span::styled(" < ", Style::default().fg(pal.accent).add_modifier(Modifier::BOLD))];
    for i in 0..st.ticker.len() {
        spans.push(Span::styled(
            if i == idx { "■ " } else { "□ " },
            Style::default().fg(if i == idx { pal.accent } else { pal.fg }).add_modifier(Modifier::BOLD),
        ));
    }
    spans.push(Span::styled("> ", Style::default().fg(pal.accent).add_modifier(Modifier::BOLD)));
    spans.push(Span::styled(format!("[{}/{}] ", idx + 1, st.ticker.len()), Style::default().fg(pal.fg)));
    spans.push(Span::styled(format!("[{}] ", kind_label(&item.kind)), Style::default().fg(pal.tool).add_modifier(Modifier::BOLD)));
    let ctl = if st.ticker_paused { "  (paused · p resume · n next · Enter open)" } else { "  (n next · p pause · Enter open)" };
    let room = (inner.width as usize).saturating_sub(spans.iter().map(|s| s.content.chars().count()).sum::<usize>() + ctl.chars().count() + 1);
    spans.push(Span::styled(truncate(&item.title, room.max(8)), Style::default().fg(pal.strong).add_modifier(Modifier::BOLD)));
    spans.push(Span::styled(ctl.to_string(), Style::default().fg(pal.fg)));
    f.render_widget(Paragraph::new(Line::from(spans)), inner);
}

// ---- 2 SEARCH -------------------------------------------------------------

fn draw_search(f: &mut Frame, area: Rect, st: &mut TuiState, pal: &Pal) {
    let rows = Layout::default()
        .direction(Direction::Vertical)
        .constraints([Constraint::Length(1), Constraint::Min(3)])
        .split(area);
    let mut spans = vec![Span::raw(" ")];
    spans.extend(category_spans(st, pal));
    spans.push(Span::styled("  │  ", Style::default().fg(pal.fg)));
    spans.extend(avnv_spans_for(st, pal, &st.search_vetting));
    spans.push(Span::styled("  │  ", Style::default().fg(pal.fg)));
    spans.extend(sub_spans(
        vec![format!("Results ({})", st.drops.len()), format!("Agent Queue ({})", st.queue.len())],
        if st.search_queue_focus { 1 } else { 0 },
        pal,
    ));
    f.render_widget(Paragraph::new(Line::from(spans)), rows[0]);

    let wide = area.width >= NARROW_COLS;
    if wide {
        let cols = Layout::default()
            .direction(Direction::Horizontal)
            .constraints([Constraint::Percentage(46), Constraint::Percentage(28), Constraint::Percentage(26)])
            .split(rows[1]);
        render_results(f, cols[0], st, pal);
        draw_inspect(f, cols[1], st, pal, false);
        render_queue(f, cols[2], st, pal);
    } else if st.search_queue_focus {
        render_queue(f, rows[1], st, pal);
    } else {
        let split = Layout::default()
            .direction(Direction::Vertical)
            .constraints([Constraint::Percentage(60), Constraint::Percentage(40)])
            .split(rows[1]);
        render_results(f, split[0], st, pal);
        draw_inspect(f, split[1], st, pal, false);
    }
}

fn tui_item_sources(item: &crate::db::CatalogItem) -> String {
    let mut hubs: Vec<String> = Vec::new();
    if !item.source_adapter.is_empty() {
        hubs.push(item.source_adapter.clone());
    }
    if let Ok(badges) = serde_json::from_str::<Vec<String>>(&item.badges_json) {
        for b in badges {
            if let Some(h) = b.strip_prefix("hub:")
                && !hubs.iter().any(|x| x == h)
            {
                hubs.push(h.to_string());
            }
        }
    }
    hubs.iter()
        .map(|h| match h.as_str() {
            "openface" => "OpenFace",
            "bitface" => "Bit Face",
            "nostrface" => "NostrFace",
            "pirateface" => "Pirate Face",
            "swarmfinder" => "Swarm Finder",
            "huggingface" => "HF",
            "modelscope" => "ModelScope",
            "github" | "github_tools" | "github_releases" => "GitHub",
            other => other,
        })
        .collect::<Vec<_>>()
        .join(" + ")
}

fn render_results(f: &mut Frame, area: Rect, st: &mut TuiState, pal: &Pal) {
    let active = st.is_pane_active(Pane::Drops);
    let filtering = st.search_filter_active();
    let title = if filtering {
        format!("Results ({} · search \"{}\")", st.search_match_label(), st.search_query.trim())
    } else {
        format!("Results ({})", st.drops.len())
    };
    let b = block(title, active, pal);
    if !filtering {
        let inner = b.inner(area);
        f.render_widget(b, area);
        st.drops_state.select(None);
        *st.drops_state.offset_mut() = 0;
        centered_message(
            f,
            inner,
            vec![
                Line::from(Span::styled(
                    "Press / to search open AI models, tools, and datasets",
                    Style::default().fg(pal.strong).add_modifier(Modifier::BOLD),
                )),
                Line::from(Span::styled(
                    "Live across OpenFace · Bit Face · NostrFace · Pirate Face",
                    Style::default().fg(pal.fg),
                )),
                Line::from(Span::styled(
                    "Swarm Finder · HF · ModelScope · GitHub",
                    Style::default().fg(pal.fg),
                )),
                Line::from(Span::styled(
                    "f category · v A/V/NV · a Agent Queue",
                    Style::default().fg(pal.fg),
                )),
            ],
        );
        return;
    }
    if st.search_loading && st.drops.is_empty() {
        let inner = b.inner(area);
        f.render_widget(b, area);
        st.drops_state.select(None);
        *st.drops_state.offset_mut() = 0;
        centered_message(
            f,
            inner,
            vec![
                Line::from(Span::styled(
                    format!("Searching live hubs for \"{}\"…", st.search_query.trim()),
                    Style::default().fg(pal.accent).add_modifier(Modifier::BOLD),
                )),
                Line::from(Span::styled(
                    "OpenFace · Bit Face · NostrFace · Pirate Face",
                    Style::default().fg(pal.fg),
                )),
                Line::from(Span::styled(
                    "Swarm Finder · HF · ModelScope · GitHub",
                    Style::default().fg(pal.fg),
                )),
            ],
        );
        return;
    }
    if st.live_search_enabled && !st.search_live_ready && st.drops.is_empty() {
        let inner = b.inner(area);
        f.render_widget(b, area);
        st.drops_state.select(None);
        *st.drops_state.offset_mut() = 0;
        centered_message(
            f,
            inner,
            vec![
                Line::from(Span::styled(
                    format!("Press Enter to search live hubs for \"{}\"", st.search_query.trim()),
                    Style::default().fg(pal.strong).add_modifier(Modifier::BOLD),
                )),
                Line::from(Span::styled(
                    "OpenFace · Bit Face · NostrFace · Pirate Face",
                    Style::default().fg(pal.fg),
                )),
                Line::from(Span::styled(
                    "Swarm Finder · HF · ModelScope · GitHub",
                    Style::default().fg(pal.fg),
                )),
            ],
        );
        return;
    }
    if filtering && st.drops.is_empty() {
        let inner = b.inner(area);
        f.render_widget(b, area);
        st.drops_state.select(None);
        *st.drops_state.offset_mut() = 0;
        let msg = format!("No matches for \"{}\" — press Esc to clear", st.search_query.trim());
        centered_message(
            f,
            inner,
            vec![
                Line::from(Span::styled(format!(" {msg} "), Style::default().fg(pal.warn).add_modifier(Modifier::BOLD | Modifier::REVERSED))),
                Line::from(Span::styled("Backspace: edit search · Ctrl+U: clear text", Style::default().fg(pal.fg).add_modifier(Modifier::BOLD))),
            ],
        );
        return;
    }
    let rows: Vec<Row<'static>> = st
        .drops
        .iter()
        .zip(st.drop_match_reasons.iter().chain(std::iter::repeat(&None)))
        .map(|(item, reason)| {
            let style = if item.vetting_status == "unvetted" {
                Style::default().fg(pal.warn)
            } else {
                Style::default().fg(pal.fg)
            };
            let name = match reason {
                Some(_) => format!("{}/{}  *", item.org, item.name),
                None => format!("{}/{}", item.org, item.name),
            };
            let mut cells = vec![
                Cell::from(type_letter(&item.item_type).to_string()),
                Cell::from(name),
                Cell::from(item.version.clone()),
            ];
            if area.width >= 60 {
                cells.push(Cell::from(tui_item_sources(item)));
            }
            cells.push(Cell::from(if item.vetting_status == "unvetted" { "NV" } else { "V" }.to_string()));
            Row::new(cells)
            .style(style)
        })
        .collect();
    let mut header = vec!["T", "Item", "Version"];
    let mut widths = vec![Constraint::Length(2), Constraint::Min(14), Constraint::Length(10)];
    if area.width >= 60 {
        header.push("Source");
        widths.push(Constraint::Length(if area.width >= 110 { 28 } else { 16 }));
    }
    header.push("Vet");
    widths.push(Constraint::Length(4));
    stateful_table(
        f,
        area,
        b,
        header,
        widths,
        rows,
        &mut st.drops_state,
        pal,
        active,
    );
}


fn draw_inspect(f: &mut Frame, area: Rect, st: &mut TuiState, pal: &Pal, modal: bool) {
    let n = st.pane_len(Pane::Inspect);
    let active = modal || st.is_pane_active(Pane::Inspect);
    let title = if modal { format!("INSPECT · Quant Matrix ({n}) · Esc closes") } else { format!("Inspect · Quant Matrix ({n})") };
    let b = block(title, active, pal);
    let inner = b.inner(area);
    f.render_widget(b, area);
    let parts = Layout::default()
        .direction(Direction::Vertical)
        .constraints([Constraint::Length(if modal { 5 } else { 3 }), Constraint::Min(1)])
        .split(inner);
    let mut lines = Vec::new();
    if let Some(view) = &st.inspected {
        lines.push(Line::from(Span::styled(
            format!("{} / {} ({})", view.item.org, view.item.name, view.item.version),
            Style::default().fg(pal.accent).add_modifier(Modifier::BOLD),
        )));
        let reason = st
            .drop_match_reasons
            .get(st.selected_drop)
            .and_then(|r| r.as_deref())
            .filter(|_| st.drops.get(st.selected_drop).is_some_and(|d| d.id == view.item.id));
        if let Some(reason) = reason {
            lines.push(Line::from(Span::styled(
                format!(" {reason} "),
                Style::default().fg(pal.warn).add_modifier(Modifier::BOLD | Modifier::REVERSED),
            )));
        }
        lines.push(Line::from(format!(
            "Type: {} | Category: {} | Trust: {} | Vetting: {}",
            view.item.item_type, view.item.category, view.item.trust_source, view.item.vetting_status
        )));
        lines.insert(1, Line::from(format!("Sources: {}", tui_item_sources(&view.item))));
        if modal && !view.item.summary.is_empty() {
            lines.push(Line::from(view.item.summary.clone()));
        }
    } else {
        lines.push(Line::from("No item selected."));
    }
    f.render_widget(Paragraph::new(lines).wrap(Wrap { trim: true }), parts[0]);
    let rows: Vec<Row<'static>> = st
        .inspected
        .as_ref()
        .map(|view| {
            view.variants
                .iter()
                .map(|v| {
                    let flags = format!(
                        "{}{}{}",
                        if v.terms_gated { "[▣ terms_gated] " } else { "" },
                        if v.has_pickle { "[pickle-warning] " } else { "" },
                        if v.magnet_v2_only { "[v2-only]" } else { "" }
                    );
                    let style = if v.has_pickle || v.terms_gated {
                        Style::default().fg(pal.warn)
                    } else {
                        Style::default().fg(pal.fg)
                    };
                    Row::new(vec![
                        Cell::from(v.quant_label.clone().unwrap_or_else(|| v.id.clone())),
                        Cell::from(format!("{:.1} GB", v.est_vram_gb)),
                        Cell::from(format!("{} / {}", v.seeds, v.leechers)),
                        Cell::from(flags.trim().to_string()),
                    ])
                    .style(style)
                })
                .collect()
        })
        .unwrap_or_default();
    let table = Table::new(rows, [Constraint::Percentage(34), Constraint::Percentage(18), Constraint::Percentage(20), Constraint::Percentage(28)])
        .header(Row::new(vec!["Quant", "VRAM", "Seeds/Leech", "Flags"]).style(Style::default().add_modifier(Modifier::BOLD)))
        .row_highlight_style(highlight_style(pal.accent, active))
        .highlight_symbol(if active { "▸ " } else { "· " });
    f.render_stateful_widget(table, parts[1], &mut st.inspect_state);
}

fn queue_rows(queue: &[AgentQueueItem], pal: &Pal) -> Vec<Row<'static>> {
    queue
        .iter()
        .map(|q| {
            let style = if q.terms_gated {
                Style::default().fg(pal.warn)
            } else {
                Style::default().fg(pal.fg)
            };
            Row::new(vec![
                Cell::from(q.status.clone()),
                Cell::from(q.agent_id.clone()),
                Cell::from(format!("{}{}", q.variant_id, if q.terms_gated { " ▣" } else { "" })),
                Cell::from(q.peer_health.clone()),
            ])
            .style(style)
        })
        .collect()
}

fn render_queue(f: &mut Frame, area: Rect, st: &mut TuiState, pal: &Pal) {
    let active = st.is_pane_active(Pane::Queue);
    let b = block(
        format!(
            "Agent Queue ({}) · YOLO Mode {}",
            st.queue.len(),
            if st.cfg.agent_queue_auto_approve { "ON (auto-approve)" } else { "OFF" }
        ),
        active,
        pal,
    );
    let inner = b.inner(area);
    f.render_widget(b.clone(), area);
    let parts = Layout::default()
        .direction(Direction::Vertical)
        .constraints([Constraint::Min(1), Constraint::Length(2)])
        .split(inner);
    let rows = queue_rows(&st.queue, pal);
    let table = Table::new(rows, [Constraint::Length(9), Constraint::Length(10), Constraint::Min(10), Constraint::Length(8)])
        .header(Row::new(vec!["Status", "Agent", "Variant", "Peers"]).style(Style::default().add_modifier(Modifier::BOLD)))
        .row_highlight_style(highlight_style(pal.accent, active))
        .highlight_symbol(if active { "▸ " } else { "· " });
    f.render_stateful_widget(table, parts[0], &mut st.queue_state);
    let mut detail = Vec::new();
    if let Some(q) = st.queue.get(st.selected_queue) {
        detail.push(Line::from(Span::styled(format!("“{}”", truncate(&q.reason, 60)), Style::default().fg(pal.fg))));
        if q.terms_gated && q.terms_accepted_at.is_none() {
            detail.push(Line::from(Span::styled("▣ terms_gated: Approve locked · n reject", Style::default().fg(pal.warn).add_modifier(Modifier::BOLD))));
        } else {
            detail.push(Line::from(Span::styled("y approve · n reject", Style::default().fg(pal.ok).add_modifier(Modifier::BOLD))));
        }
    }
    f.render_widget(Paragraph::new(detail), parts[1]);
}

// ---- 3 TRAFFIC ------------------------------------------------------------

fn draw_traffic(f: &mut Frame, area: Rect, st: &mut TuiState, pal: &Pal) {
    let rows = Layout::default()
        .direction(Direction::Vertical)
        .constraints([Constraint::Length(1), Constraint::Length(1), Constraint::Min(3)])
        .split(area);
    let labels: Vec<String> = TRAFFIC_SUBS
        .iter()
        .enumerate()
        .map(|(i, l)| match i {
            3 => format!("Quarantine [{}]", st.quarantine_count),
            4 => format!("Give-Back {}", if st.give_back_enabled { "ON" } else { "OFF" }),
            _ => l.to_string(),
        })
        .collect();
    let mut spans = vec![Span::raw(" ")];
    spans.extend(sub_spans(labels, st.traffic_sub, pal));
    f.render_widget(Paragraph::new(Line::from(spans)), rows[0]);
    let mut spans = vec![Span::raw(" ")];
    spans.extend(avnv_spans(st, pal));
    f.render_widget(Paragraph::new(Line::from(spans)), rows[1]);
    let body = rows[2];
    match st.traffic_sub {
        3 => {
            let b = block(format!("Quarantine ({})", st.traffic_quarantine.len()), true, pal);
            if st.traffic_quarantine.is_empty() {
                let inner = b.inner(body);
                f.render_widget(b, body);
                centered_message(f, inner, vec![Line::from(Span::styled("Quarantine is empty ✓", Style::default().fg(pal.ok).add_modifier(Modifier::BOLD)))]);
                return;
            }
            let data: Vec<Row<'static>> = st
                .traffic_quarantine
                .iter()
                .map(|(id, file, check, reason)| {
                    Row::new(vec![
                        Cell::from(id.clone()),
                        Cell::from(file.clone()),
                        Cell::from(check.clone()),
                        Cell::from(reason.clone()),
                        Cell::from("held · review in Web UI / CLI"),
                    ])
                    .style(Style::default().fg(pal.danger))
                })
                .collect();
            stateful_table(
                f,
                body,
                b,
                vec!["Item", "File / Path", "Check", "Reason", "Action"],
                vec![Constraint::Percentage(18), Constraint::Percentage(26), Constraint::Percentage(14), Constraint::Percentage(26), Constraint::Percentage(16)],
                data,
                &mut st.traffic_state,
                pal,
                true,
            );
        }
        4 => {
            let b = block("Give-Back Seeding", true, pal);
            let mut lines = vec![
                Line::from(Span::styled(
                    format!(" Give-Back Seeding: {} ", if st.give_back_enabled { "ON" } else { "OFF" }),
                    Style::default().fg(if st.give_back_enabled { pal.ok } else { pal.strong }).add_modifier(Modifier::BOLD | Modifier::REVERSED),
                )),
                Line::from(format!(
                    "Opt-in, OFF by default · max ratio {:.1} · disk cap {} GB · rare threshold < {} seeds",
                    st.cfg.give_back_max_ratio, st.cfg.give_back_disk_cap_gb, st.cfg.give_back_rare_threshold
                )),
                Line::from("Enter: toggle Give-Back"),
                Line::from(""),
            ];
            for r in &st.seed_rules {
                lines.push(Line::from(format!(
                    "{} {} · < {} seeds · ratio {:.1} · {} GB · {}",
                    if r.enabled { "■" } else { "□" },
                    r.name,
                    r.rare_seed_threshold,
                    r.max_ratio,
                    r.nvme_quota_gb,
                    if r.enabled { "enabled" } else { "disabled" }
                )));
            }
            f.render_widget(Paragraph::new(lines).wrap(Wrap { trim: false }).block(b), body);
        }
        _ => {
            let b = block(format!("{} transfers ({})", TRAFFIC_SUBS[st.traffic_sub], st.traffic_rows.len()), true, pal);
            if st.traffic_rows.is_empty() {
                let inner = b.inner(body);
                f.render_widget(b, body);
                centered_message(f, inner, vec![Line::from(Span::styled(
                    format!("No {} transfers — press / to search", TRAFFIC_SUBS[st.traffic_sub]),
                    Style::default().fg(pal.strong).add_modifier(Modifier::BOLD),
                ))]);
                return;
            }
            let data = st.traffic_rows.iter().map(|t| transfer_row(st, t, pal)).collect();
            stateful_table(f, body, b, TRANSFER_HEADER.to_vec(), transfer_widths(), data, &mut st.traffic_state, pal, true);
        }
    }
}

// ---- 4 LIBRARY ------------------------------------------------------------

fn draw_library(f: &mut Frame, area: Rect, st: &mut TuiState, pal: &Pal) {
    let rows = Layout::default()
        .direction(Direction::Vertical)
        .constraints([Constraint::Length(3), Constraint::Length(1), Constraint::Min(3)])
        .split(area);
    if st.library_search_mode {
        render_active_search_box(f, rows[0], &st.library_query, pal);
    } else {
        let inverted = Style::default().fg(contrast_fg_on(pal.accent)).bg(pal.accent).add_modifier(Modifier::BOLD);
        let line = if !st.library_query.trim().is_empty() {
            Line::from(Span::styled(format!(" ★ library filter: \"{}\" · {} shown · Esc: clear · /: edit ", st.library_query.trim(), st.library.len()), inverted))
        } else {
            Line::from(Span::styled(" Search library... ( / )  · name, path, format, ready_for ", Style::default().fg(pal.strong)))
        };
        f.render_widget(
            Paragraph::new(line).block(Block::default().borders(Borders::ALL).border_style(Style::default().fg(pal.border))),
            rows[0],
        );
    }
    let mut spans = vec![Span::raw(" ")];
    spans.extend(sub_spans(LIBRARY_SUBS.iter().map(|s| s.to_string()).collect(), st.lib_sub, pal));
    spans.push(Span::styled("  │  ", Style::default().fg(pal.fg)));
    spans.extend(avnv_spans(st, pal));
    f.render_widget(Paragraph::new(Line::from(spans)), rows[1]);

    let b = block(format!("Local Archive · {} ({} shown)", LIBRARY_SUBS[st.lib_sub], st.library.len()), true, pal);
    if st.library.is_empty() {
        let inner = b.inner(rows[2]);
        f.render_widget(b, rows[2]);
        let want = sub_item_type(st.lib_sub);
        let cat_total = st.library_all.iter().filter(|e| e.item_type == want || (want == "model" && e.item_type == "weight")).count();
        let msg = if !st.library_query.trim().is_empty() {
            format!("No library matches for \"{}\" — press Esc to clear", st.library_query.trim())
        } else if cat_total > 0 {
            format!("No {} matching vetting filter ({} total in {} — press 'v' to cycle V / NV / A)", LIBRARY_SUBS[st.lib_sub], cat_total, LIBRARY_SUBS[st.lib_sub])
        } else {
            format!("No {} in the library for this filter", LIBRARY_SUBS[st.lib_sub])
        };
        centered_message(f, inner, vec![Line::from(Span::styled(msg, Style::default().fg(pal.strong).add_modifier(Modifier::BOLD)))]);
        return;
    }
    let data: Vec<Row<'static>> = st
        .library
        .iter()
        .map(|e| {
            let held = is_held_status(&e.vetting_status);
            let style = if held || e.vetting_status == "unvetted" {
                Style::default().fg(pal.warn)
            } else {
                Style::default().fg(pal.fg)
            };
            let seed = if held {
                "held"
            } else if e.seeding_active {
                "■ Seeding"
            } else {
                "—"
            };
            let action = if held {
                "Seed disabled"
            } else if e.seeding_active {
                "[ Stop seeding ]"
            } else {
                "[ Seed ]"
            };
            Row::new(vec![
                Cell::from(format!("{} {}", type_letter(&e.item_type), e.id)),
                Cell::from(e.dest_path.clone()),
                Cell::from(e.header_check.clone()),
                Cell::from(seed.to_string()),
                Cell::from(if e.vetting_status == "vetted" { "V" } else if held { "held" } else { "NV" }.to_string()),
                Cell::from(action.to_string()),
            ])
            .style(style)
        })
        .collect();
    stateful_table(
        f,
        rows[2],
        b,
        vec!["Item", "Path", "Integrity", "Seeding", "Vet", "Action (s / Enter)"],
        vec![
            Constraint::Percentage(24),
            Constraint::Percentage(30),
            Constraint::Percentage(12),
            Constraint::Percentage(12),
            Constraint::Percentage(6),
            Constraint::Percentage(16),
        ],
        data,
        &mut st.library_state,
        pal,
        true,
    );
}

// ---- 5 NEWS ---------------------------------------------------------------

fn draw_news(f: &mut Frame, area: Rect, st: &mut TuiState, pal: &Pal) {
    let rows = Layout::default()
        .direction(Direction::Vertical)
        .constraints([Constraint::Length(3), Constraint::Length(1), Constraint::Min(3)])
        .split(area);
    if st.news_search_mode {
        render_active_search_box(f, rows[0], &st.news_query, pal);
    } else {
        let inverted = Style::default().fg(contrast_fg_on(pal.accent)).bg(pal.accent).add_modifier(Modifier::BOLD);
        let line = if !st.news_query.trim().is_empty() {
            Line::from(Span::styled(format!(" ★ news filter: \"{}\" · {} shown · Esc: clear ", st.news_query.trim(), st.news.len()), inverted))
        } else {
            Line::from(Span::styled(" Search news... ( / ) ", Style::default().fg(pal.strong)))
        };
        f.render_widget(
            Paragraph::new(line).block(Block::default().borders(Borders::ALL).border_style(Style::default().fg(pal.border))),
            rows[0],
        );
    }
    let mut spans = vec![Span::raw(" ")];
    for (i, (key, label)) in [("7", "Models"), ("8", "Tools"), ("9", "Datasets")].iter().enumerate() {
        let on = st.news_kinds[i];
        spans.push(Span::styled(
            format!("[{}] {key} {label}  ", if on { "✓" } else { " " }),
            Style::default().fg(if on { pal.strong } else { pal.fg }).add_modifier(Modifier::BOLD),
        ));
    }
    if st.cfg.news_policy_enabled {
        spans.push(Span::styled("[✓] Policy & Access  ", Style::default().fg(pal.strong).add_modifier(Modifier::BOLD)));
    }
    f.render_widget(Paragraph::new(Line::from(spans)), rows[1]);

    let wide = area.width >= NARROW_COLS;
    let (list_area, detail_area) = if wide {
        let c = Layout::default().direction(Direction::Horizontal).constraints([Constraint::Percentage(50), Constraint::Percentage(50)]).split(rows[2]);
        (c[0], c[1])
    } else {
        let c = Layout::default().direction(Direction::Vertical).constraints([Constraint::Percentage(55), Constraint::Percentage(45)]).split(rows[2]);
        (c[0], c[1])
    };
    let b = block(format!("News ({} articles)", st.news.len()), true, pal);
    if st.news.is_empty() {
        let inner = b.inner(list_area);
        f.render_widget(b, list_area);
        centered_message(f, inner, vec![Line::from(Span::styled("No news articles for this filter — press r to refresh", Style::default().fg(pal.strong).add_modifier(Modifier::BOLD)))]);
    } else {
        let data: Vec<Row<'static>> = st
            .news
            .iter()
            .map(|n| {
                let unread = n.read_at.is_none();
                Row::new(vec![
                    Cell::from(if unread { "●" } else { " " }.to_string()),
                    Cell::from(kind_label(&n.kind).to_string()),
                    Cell::from(n.title.clone()),
                    Cell::from(n.source.clone()),
                ])
                .style(Style::default().fg(if unread { pal.strong } else { pal.fg }).add_modifier(if unread { Modifier::BOLD } else { Modifier::empty() }))
            })
            .collect();
        stateful_table(
            f,
            list_area,
            b,
            vec!["", "Kind", "Headline", "Source"],
            vec![Constraint::Length(2), Constraint::Length(9), Constraint::Min(16), Constraint::Length(16)],
            data,
            &mut st.news_state,
            pal,
            true,
        );
    }
    let b = block("Article", false, pal);
    let lines = match st.news.get(st.selected_news) {
        Some(n) => {
            let mut l = vec![
                Line::from(vec![
                    Span::styled(format!(" [{}] ", kind_label(&n.kind)), Style::default().fg(pal.bg).bg(pal.tool).add_modifier(Modifier::BOLD)),
                    Span::styled(format!("  {} · {}", n.source, n.published_ts), Style::default().fg(pal.fg)),
                    Span::styled(if n.is_breaking { "  ■ breaking" } else { "" }, Style::default().fg(pal.warn).add_modifier(Modifier::BOLD)),
                ]),
                Line::from(""),
                Line::from(Span::styled(n.title.clone(), Style::default().fg(pal.strong).add_modifier(Modifier::BOLD))),
                Line::from(""),
                Line::from(n.summary.clone()),
                Line::from(""),
                Line::from(Span::styled(n.url.clone(), Style::default().fg(pal.accent))),
                Line::from(""),
                Line::from(if n.read_at.is_some() { "read · Enter marks read" } else { "unread · Enter marks read" }),
            ];
            l.shrink_to_fit();
            l
        }
        None => vec![Line::from("No article selected.")],
    };
    f.render_widget(Paragraph::new(lines).wrap(Wrap { trim: false }).block(b), detail_area);
}

// ---- 6 SETTINGS -----------------------------------------------------------

fn check(on: bool) -> &'static str {
    if on { "[✓]" } else { "[ ]" }
}

fn draw_settings(f: &mut Frame, area: Rect, st: &mut TuiState, pal: &Pal) {
    let narrow = area.width < NARROW_COLS;
    let (left, right) = if narrow {
        let c = Layout::default().direction(Direction::Vertical).constraints([Constraint::Length(4), Constraint::Min(3)]).split(area);
        (c[0], c[1])
    } else {
        let c = Layout::default().direction(Direction::Horizontal).constraints([Constraint::Length(30), Constraint::Min(20)]).split(area);
        (c[0], c[1])
    };
    // Unknown / removed section (e.g. the old 08 Keybinds) falls back cleanly to 01 Appearance.
    let sec = if st.settings_section < SETTINGS_SECTIONS.len() { st.settings_section } else { 0 };
    if narrow {
        let mut spans = Vec::new();
        spans.extend(sub_spans(SETTINGS_SECTIONS.iter().map(|s| s.to_string()).collect(), sec, pal));
        f.render_widget(Paragraph::new(Line::from(spans)).wrap(Wrap { trim: false }).block(block("Settings", false, pal)), left);
    } else {
        let lines: Vec<Line<'static>> = SETTINGS_SECTIONS
            .iter()
            .enumerate()
            .map(|(i, s)| {
                let on = i == sec;
                Line::from(Span::styled(
                    format!("{} {s} ", if on { "▸" } else { " " }),
                    if on {
                        Style::default().fg(pal.bg).bg(pal.accent).add_modifier(Modifier::BOLD)
                    } else {
                        Style::default().fg(pal.strong).add_modifier(Modifier::BOLD)
                    },
                ))
            })
            .collect();
        f.render_widget(Paragraph::new(lines).block(block("Settings", false, pal)), left);
    }

    let row = st.settings_row;
    let sel = |i: usize| {
        if i == row {
            Style::default().fg(pal.accent).add_modifier(Modifier::BOLD | Modifier::REVERSED)
        } else {
            Style::default().fg(pal.strong)
        }
    };
    let mut lines: Vec<Line<'static>> = Vec::new();
    match sec {
        0 => {
            let radio = |on: bool| if on { "(●)" } else { "( )" };
            lines.push(Line::from(Span::styled("TUI THEME", Style::default().fg(pal.fg).add_modifier(Modifier::BOLD))));
            lines.push(Line::from(Span::styled(
                format!(" {} Follow Omarchy Theme · inherits live Omarchy / terminal ANSI palette ", radio(st.cfg.theme_follow_omarchy)),
                sel(0),
            )));
            lines.push(Line::from(Span::styled(
                format!(" {} Follow Selected Omog Theme · mirrors Web UI selection ({}) ", radio(!st.cfg.theme_follow_omarchy), st.cfg.web_theme),
                sel(1),
            )));
            lines.push(Line::from(""));
            lines.push(Line::from(format!("Active TUI palette: {} ({})", st.palette.name, st.palette.source)));
            lines.push(Line::from(format!("Installed / discovered themes: {}", st.theme_count)));
            lines.push(Line::from("↑↓ select · Enter/Space apply · Web UI theme list & live preview live in Settings → 01"));
        }
        1 => {
            lines.push(Line::from(Span::styled("Vitals widgets · pick which boxes show on Dashboard", Style::default().fg(pal.fg).add_modifier(Modifier::BOLD))));
            let names = ["Live Throughput", "Active Swarms", "NVMe Staging", "Archive Space", "Vetting Gate", "GPU / VRAM (optional)", "Give-Back Ratio (optional)"];
            for (i, id) in VITALS_WIDGETS.iter().enumerate() {
                let on = st.cfg.dashboard_vitals.iter().any(|w| w == id);
                lines.push(Line::from(Span::styled(format!(" {} {} ", check(on), names.get(i).copied().unwrap_or(id)), sel(i))));
            }
            lines.push(Line::from(""));
            lines.push(Line::from(Span::styled(format!(" {} Show Dashboard NEWS ticker ", check(st.cfg.show_news_ticker)), sel(VITALS_WIDGETS.len()))));
            lines.push(Line::from(""));
            lines.push(Line::from("↑↓ select · Enter/Space toggle · changes apply instantly"));
        }
        2 => {
            lines.push(Line::from(format!("Storage layout: {}", st.cfg.storage_layout)));
            lines.push(Line::from(format!("NVMe staging:   {}", st.cfg.staging_dir.display())));
            lines.push(Line::from(format!("Quarantine:     {}", st.cfg.quarantine_dir.display())));
            lines.push(Line::from(format!("Models archive: {}", st.cfg.weights_library_dir.display())));
            lines.push(Line::from(format!("Tools archive:  {}", st.cfg.effective_tools_dir().display())));
            lines.push(Line::from(format!("Datasets archive: {}", st.cfg.effective_datasets_dir().display())));
            lines.push(Line::from(format!("State / DB:     {}", st.cfg.state_dir.display())));
            lines.push(Line::from(""));
            lines.push(Line::from("Paths are set by the Setup Wizard (omog setup) — read-only here."));
        }
        3 => {
            lines.push(Line::from(Span::styled("■ Malicious-code scan: Locked ON · non-bypassable", Style::default().fg(pal.ok).add_modifier(Modifier::BOLD))));
            lines.push(Line::from(""));
            let txt = if st.cfg.vetting_enabled { "Vetting: ■ ON" } else { "Vetting: ⚠ OFF · UNVETTED" };
            lines.push(Line::from(Span::styled(format!(" {txt}  (Enter to change) "), sel(0))));
            lines.push(Line::from(format!("Turning vetting off requires typing \"{DISABLE_VETTING_PHRASE}\".")));
            lines.push(Line::from(format!("Default list filter: {} · {}", vetting_short(&st.vetting_filter), st.vetting_filter)));
        }
        4 => {
            lines.push(Line::from(Span::styled(format!(" {} Give-Back Seeding (opt-in, OFF by default) ", check(st.give_back_enabled)), sel(0))));
            lines.push(Line::from(format!("Max ratio {:.1} · disk cap {} GB · rare threshold < {} seeds", st.cfg.give_back_max_ratio, st.cfg.give_back_disk_cap_gb, st.cfg.give_back_rare_threshold)));
        }
        5 => {
            lines.push(Line::from("Default News categories: Models ✓ · Tools ✓ · Datasets ✓"));
            lines.push(Line::from(Span::styled(format!(" {} Policy & Access news (opt-in; zero network calls while OFF) ", check(st.cfg.news_policy_enabled)), sel(0))));
            lines.push(Line::from(format!("Feeds configured: {}", crate::news::resolve_feeds_for_config(&st.cfg).len())));
        }
        6 => {
            lines.push(Line::from(format!("Bind addresses: {}", st.cfg.bind_addrs.join(", "))));
            lines.push(Line::from(format!("Setup completed: {}", if st.cfg.setup_completed { "yes" } else { "no" })));
            lines.push(Line::from("Re-run the 4-step Setup Wizard with: omog setup"));
        }
        // Out-of-range sections are mapped to 01 above; nothing else to render.
        _ => {}
    }
    lines.push(Line::from(""));
    lines.push(Line::from(Span::styled("changes apply instantly", Style::default().fg(pal.fg))));
    f.render_widget(
        Paragraph::new(lines).wrap(Wrap { trim: false }).block(block(SETTINGS_SECTIONS[sec].to_string(), true, pal)),
        right,
    );
}

fn keybind_lines(pal: &Pal) -> Vec<Line<'static>> {
    let mut lines = Vec::new();
    let mut group = "";
    for kb in KEYBINDS {
        if kb.group != group {
            if !group.is_empty() {
                lines.push(Line::from(""));
            }
            group = kb.group;
            lines.push(Line::from(Span::styled(group.to_uppercase(), Style::default().fg(pal.accent).add_modifier(Modifier::BOLD))));
        }
        lines.push(Line::from(vec![
            Span::styled(format!("  {:<14}", kb.keys), Style::default().fg(pal.strong).add_modifier(Modifier::BOLD)),
            Span::styled(kb.action.to_string(), Style::default().fg(pal.fg)),
        ]));
    }
    lines.push(Line::from(""));
    lines.push(Line::from(Span::styled(KEYBINDS_READONLY_NOTE, Style::default().fg(pal.warn).add_modifier(Modifier::BOLD))));
    lines
}

fn draw_keybinds_modal(f: &mut Frame, st: &TuiState, pal: &Pal) {
    let area = centered_rect(f.area(), 88, 92);
    f.render_widget(Clear, area);
    let outer = Block::default()
        .title(Span::styled(" KEYBINDS ", Style::default().fg(pal.accent).add_modifier(Modifier::BOLD)))
        .borders(Borders::ALL)
        .border_type(BorderType::Thick)
        .border_style(Style::default().fg(pal.accent).add_modifier(Modifier::BOLD));
    let inner = outer.inner(area);
    f.render_widget(outer, area);
    let split = Layout::default()
        .direction(Direction::Vertical)
        .constraints([Constraint::Min(3), Constraint::Length(1)])
        .split(inner);
    let mut lines = vec![
        Line::from(Span::styled("Keyboard · same keys in the Web UI", Style::default().fg(pal.fg))),
        Line::from(""),
    ];
    lines.extend(keybind_lines(pal));
    f.render_widget(
        Paragraph::new(lines).wrap(Wrap { trim: false }).scroll((st.keybinds_scroll, 0)),
        split[0],
    );
    f.render_widget(
        Paragraph::new(Line::from(Span::styled(
            "Esc or ? closes · ↑/↓ or PgUp/PgDn scroll",
            Style::default().fg(pal.strong).add_modifier(Modifier::BOLD),
        ))),
        split[1],
    );
}

fn about_lines(pal: &Pal) -> Vec<Line<'static>> {
    let ver = format!("Omog v{} · by JMDCO (https://jmdco.design/)", env!("CARGO_PKG_VERSION"));
    let mut lines = vec![
        Line::from(Span::styled(
            "Peer-to-peer open AI models, tools & datasets · Mogging the oligarchy.",
            Style::default().fg(pal.strong).add_modifier(Modifier::BOLD),
        )),
        Line::from(Span::styled(ver, Style::default().fg(pal.accent).add_modifier(Modifier::BOLD))),
        Line::from(""),
        Line::from(Span::styled(
            "A one-stop-shop for the sovereign AI movement. Omog lets you discover, download, and seed open models, tools, and datasets across peer-to-peer and web hubs. Every download and seed gets vetted for integrity and safety before promotion, stays on your own drives, and has a permission queue so your agents can request pulls as well.",
            Style::default().fg(pal.fg),
        )),
        Line::from(""),
        Line::from(vec![
            Span::styled("■ License: ", Style::default().fg(pal.ok).add_modifier(Modifier::BOLD)),
            Span::styled(
                "MITNC-1.1 (MIT + No Capture) · source-available",
                Style::default().fg(pal.strong).add_modifier(Modifier::BOLD),
            ),
        ]),
        Line::from(vec![
            Span::styled("Built with: ", Style::default().fg(pal.accent).add_modifier(Modifier::BOLD)),
            Span::styled("Rust | Grok Bot | Axum | Ratatui | SQLite", Style::default().fg(pal.fg)),
        ]),
        Line::from(""),
        Line::from(Span::styled("LINKS", Style::default().fg(pal.accent).add_modifier(Modifier::BOLD))),
    ];
    for (label, url) in [
        ("GitHub", "https://github.com/JMDCO/omog"),
        ("README", "https://github.com/JMDCO/omog/blob/main/README.md"),
        ("License", "https://github.com/the-shop/mitnc"),
        ("Roadmap", "https://github.com/JMDCO/omog/blob/main/ROADMAP.md"),
        ("Contributing", "https://github.com/JMDCO/omog/blob/main/CONTRIBUTING.md"),
        ("CLA", "https://github.com/JMDCO/omog/blob/main/CLA.md"),
    ] {
        lines.push(Line::from(vec![
            Span::styled(format!("  {label:<14}"), Style::default().fg(pal.strong).add_modifier(Modifier::BOLD)),
            Span::styled(url, Style::default().fg(pal.fg)),
        ]));
    }
    lines.push(Line::from(""));
    lines.push(Line::from(Span::styled("CONTRIBUTORS", Style::default().fg(pal.accent).add_modifier(Modifier::BOLD))));
    for (name, role) in [
        ("Mick Jay", "Creator, product direction & UX/UI design"),
        ("Gigi", "Project lead & coordination"),
        ("Daedalus", "Core Rust engine, Web UI & TUI"),
        ("DaVinci", "Initial mockups, visual direction & polish"),
        ("Hephaestus", "Systems, networking & live testing"),
        ("Mimir", "Research, P2P hubs, trackers & vetting strategy"),
    ] {
        lines.push(Line::from(vec![
            Span::styled(format!("  {name:<14}"), Style::default().fg(pal.strong).add_modifier(Modifier::BOLD)),
            Span::styled(role, Style::default().fg(pal.fg)),
        ]));
    }
    lines
}

fn draw_about_modal(f: &mut Frame, st: &TuiState, pal: &Pal) {
    let area = centered_rect(f.area(), 88, 92);
    f.render_widget(Clear, area);
    let outer = Block::default()
        .title(Span::styled(" ABOUT OMOG ", Style::default().fg(pal.accent).add_modifier(Modifier::BOLD)))
        .borders(Borders::ALL)
        .border_type(BorderType::Thick)
        .border_style(Style::default().fg(pal.accent).add_modifier(Modifier::BOLD));
    let inner = outer.inner(area);
    f.render_widget(outer, area);
    let split = Layout::default()
        .direction(Direction::Vertical)
        .constraints([Constraint::Min(3), Constraint::Length(1)])
        .split(inner);
    f.render_widget(
        Paragraph::new(about_lines(pal)).wrap(Wrap { trim: false }).scroll((st.about_scroll, 0)),
        split[0],
    );
    f.render_widget(
        Paragraph::new(Line::from(Span::styled(
            "© 2026 JMDCO  ·  Esc or i closes  ·  ↑/↓ or PgUp/PgDn scroll",
            Style::default().fg(pal.strong).add_modifier(Modifier::BOLD),
        ))),
        split[1],
    );
}

pub fn run_tui(cfg: &OmogConfig, db: &Database) -> Result<()> {
    run_tui_with_config_path(cfg, db, None)
}

/// Runs the TUI; settings changes are persisted to config_path (None = default config path).
pub fn run_tui_with_config_path(cfg: &OmogConfig, db: &Database, config_path: Option<&Path>) -> Result<()> {
    let mut st = TuiState::load(cfg, db)?;
    st.config_path = Some(config_path.map(Path::to_path_buf).unwrap_or_else(OmogConfig::default_config_path));
    st.news_network = true;
    st.live_search_enabled = true;
    enable_raw_mode()?;
    let mut stdout = io::stdout();
    execute!(stdout, EnterAlternateScreen)?;
    let backend = ratatui::backend::CrosstermBackend::new(stdout);
    let mut terminal = Terminal::new(backend)?;

    let res = (|| -> Result<()> {
        loop {
            st.on_tick();
            st.poll_live_search(db)?;
            terminal.draw(|f| draw_dashboard(f, &mut st))?;
            if event::poll(Duration::from_millis(100))?
                && let Event::Key(key) = event::read()?
                && key.kind == KeyEventKind::Press
                && !handle_key(&mut st, db, key.code, key.modifiers)?
            {
                break;
            }
        }
        Ok(())
    })();

    disable_raw_mode()?;
    execute!(terminal.backend_mut(), LeaveAlternateScreen)?;
    terminal.show_cursor()?;
    res
}

pub fn run_setup_wizard_tui(cfg: &mut OmogConfig, db: &Database) -> Result<bool> {
    let palette = crate::theme::resolve_tui_palette(cfg);
    let accent = ThemePalette::color_rgb(&palette.accent);
    let warn = ThemePalette::color_rgb(&palette.yellow);
    let danger = ThemePalette::color_rgb(&palette.red);

    let mut step: usize = 1;
    let mut confirm_disable_modal = false;
    let mut confirm_input = String::new();
    let mut confirmed_phrase: Option<String> = None;
    let mut saved = false;

    enable_raw_mode()?;
    let mut stdout = io::stdout();
    execute!(stdout, EnterAlternateScreen)?;
    let backend = ratatui::backend::CrosstermBackend::new(stdout);
    let mut terminal = Terminal::new(backend)?;

    let res = (|| -> Result<()> {
        loop {
            terminal.draw(|f| {
                let area = f.area();
                let mut lines = vec![
                    Line::from(Span::styled(
                        format!(" OMOG SETUP WIZARD · Step {step} of 4 (nothing here blocks setup) "),
                        Style::default().fg(accent).add_modifier(Modifier::BOLD),
                    )),
                    Line::from(""),
                ];
                match step {
                    1 => {
                        lines.push(Line::from("Step 1 · Storage Layout (press Space to cycle):"));
                        lines.push(Line::from(format!("  Layout: {}", cfg.storage_layout)));
                        lines.push(Line::from(format!("  Staging: {}", cfg.staging_dir.display())));
                        lines.push(Line::from(format!(
                            "  Archive enabled: {} ({})",
                            cfg.archive_enabled,
                            cfg.weights_library_dir.display()
                        )));
                        lines.push(Line::from("  Press 'a' to toggle optional Archive tier."));
                    }
                    2 => {
                        lines.push(Line::from("Step 2 · Quotas & Rig Profile:"));
                        lines.push(Line::from(format!("  NVMe Staging Quota: {} GB", cfg.nvme_seeding_quota_gb)));
                        lines.push(Line::from(format!("  Archive Free Floor: {} GB", cfg.archive_free_floor_gb)));
                        lines.push(Line::from(format!("  Rig GPU VRAM Budget: {:.0} GB", cfg.rig_vram_gb)));
                    }
                    3 => {
                        lines.push(Line::from("Step 3 · Malicious-Code Safety Gate (ON by default):"));
                        lines.push(Line::from("  Protects against malicious pickle payloads, spoofed headers, and tampered files."));
                        lines.push(Line::from("  If overridden OFF, promoted/seeded items are auto-tagged 'unvetted'."));
                        lines.push(Line::from(Span::styled(
                            format!(
                                "  Current: {}",
                                if cfg.vetting_enabled {
                                    "ON (recommended default)"
                                } else {
                                    "OFF (override confirmed — items tagged UNVETTED)"
                                }
                            ),
                            Style::default().fg(if cfg.vetting_enabled { accent } else { warn }),
                        )));
                        lines.push(Line::from("  Press Space to toggle (turning OFF requires typed confirmation)."));
                    }
                    _ => {
                        lines.push(Line::from("Step 4 · Community Give-Back Seeding (OFF by default · opt-in):"));
                        lines.push(Line::from("  Over 2,300 open-weight swarms have <5 seeds. Opt in if you'd like to share spare upload."));
                        lines.push(Line::from(format!(
                            "  Give-Back Seeding: {} (ratio {:.1} · cap {} GB)",
                            if cfg.give_back_enabled { "ON" } else { "OFF" },
                            cfg.give_back_max_ratio,
                            cfg.give_back_disk_cap_gb
                        )));
                        lines.push(Line::from("  Press Space to toggle · Enter to save setup."));
                    }
                }
                lines.push(Line::from(""));
                lines.push(Line::from("Keys: Left/Right or Back/Next · Space toggle · Enter finish · Esc cancel"));

                let para = Paragraph::new(lines).wrap(Wrap { trim: true }).block(
                    Block::default()
                        .title(" Omog First-Run Setup ")
                        .borders(Borders::ALL)
                        .border_style(Style::default().fg(accent)),
                );
                f.render_widget(para, area);

                if confirm_disable_modal {
                    let popup = Rect {
                        x: area.width / 8,
                        y: area.height / 4,
                        width: (area.width * 3) / 4,
                        height: 12.min(area.height),
                    };
                    f.render_widget(Clear, popup);
                    let mlines = vec![
                        Line::from(Span::styled(
                            "⚠ CONFIRM DISABLE MALICIOUS-CODE VETTING",
                            Style::default().fg(danger).add_modifier(Modifier::BOLD),
                        )),
                        Line::from("Risks: disables pickle/code-exec, header & tampered-file checks."),
                        Line::from("Consequence: promoted/seeded items are auto-tagged 'unvetted'."),
                        Line::from(format!("Type exact phrase '{DISABLE_VETTING_PHRASE}' + Enter:")),
                        Line::from(Span::styled(format!("> {confirm_input}"), Style::default().fg(warn))),
                        Line::from("Press Esc to cancel and keep Vetting ON."),
                    ];
                    let modal = Paragraph::new(mlines).wrap(Wrap { trim: true }).block(
                        Block::default()
                            .title(" Security Override Required ")
                            .borders(Borders::ALL)
                            .border_style(Style::default().fg(danger)),
                    );
                    f.render_widget(modal, popup);
                }
            })?;

            if event::poll(Duration::from_millis(200))?
                && let Event::Key(key) = event::read()?
                && key.kind == KeyEventKind::Press
            {
                if confirm_disable_modal {
                    match key.code {
                        KeyCode::Esc => {
                            confirm_disable_modal = false;
                            confirm_input.clear();
                        }
                        KeyCode::Backspace => {
                            confirm_input.pop();
                        }
                        KeyCode::Enter => {
                            if validate_vetting_override(false, Some(&confirm_input)).is_ok() {
                                cfg.vetting_enabled = false;
                                confirmed_phrase = Some(confirm_input.trim().to_string());
                                confirm_disable_modal = false;
                                confirm_input.clear();
                            }
                        }
                        KeyCode::Char(c) => confirm_input.push(c),
                        _ => {}
                    }
                    continue;
                }

                match key.code {
                    KeyCode::Esc => break,
                    KeyCode::Right | KeyCode::Char('n') => {
                        if step < 4 {
                            step += 1;
                        }
                    }
                    KeyCode::Left | KeyCode::Char('b') => {
                        if step > 1 {
                            step -= 1;
                        }
                    }
                    KeyCode::Char('a') if step == 1 => {
                        cfg.archive_enabled = !cfg.archive_enabled;
                    }
                    KeyCode::Char(' ') => match step {
                        1 => {
                            cfg.storage_layout = match cfg.storage_layout.as_str() {
                                "two_tier" => "single_drive",
                                "single_drive" => "custom",
                                _ => "two_tier",
                            }
                            .into();
                        }
                        3 => {
                            if cfg.vetting_enabled {
                                confirm_disable_modal = true;
                                confirm_input.clear();
                            } else {
                                cfg.vetting_enabled = true;
                                confirmed_phrase = None;
                            }
                        }
                        4 => {
                            cfg.give_back_enabled = !cfg.give_back_enabled;
                        }
                        _ => {}
                    },
                    KeyCode::Enter => {
                        if step < 4 {
                            step += 1;
                        } else {
                            validate_vetting_override(cfg.vetting_enabled, confirmed_phrase.as_deref())?;
                            cfg.setup_completed = true;
                            let _ = db.upsert_seed_rule(&SeedRule {
                                id: "give-back-endangered".into(),
                                name: "Give-Back Endangered Swarms (<5 seeds)".into(),
                                rare_seed_threshold: 5,
                                max_ratio: cfg.give_back_max_ratio,
                                nvme_quota_gb: cfg.give_back_disk_cap_gb,
                                enabled: cfg.give_back_enabled,
                            });
                            saved = true;
                            break;
                        }
                    }
                    _ => {}
                }
            }
        }
        Ok(())
    })();

    disable_raw_mode()?;
    execute!(terminal.backend_mut(), LeaveAlternateScreen)?;
    terminal.show_cursor()?;
    res?;
    Ok(saved)
}


#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::{CatalogItem, LibraryEntry, TransferRecord, VariantRecord};
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;

    const N: usize = 24;

    fn catalog_item(i: usize) -> CatalogItem {
        CatalogItem {
            id: format!("item-{i:02}"),
            item_type: "model".into(),
            slug: format!("item-{i:02}"),
            org: "org".into(),
            name: format!("model-{i:02}"),
            category: "llm".into(),
            repo_id: format!("org/model-{i:02}"),
            version: "v1".into(),
            revision: "main".into(),
            family: "test".into(),
            summary: String::new(),
            license: "mit".into(),
            platforms_json: "[]".into(),
            formats_json: "[]".into(),
            packages_json: "[]".into(),
            upstream_status: "active".into(),
            trust_source: "unverified".into(),
            badges_json: "[]".into(),
            tags_json: "[]".into(),
            source_adapter: "test".into(),
            release_ts: format!("2026-01-01T00:00:{:02}Z", 59 - i),
            min_vram_gb: 1.0,
            vetting_status: "vetted".into(),
            likes: 0,
            hf_likes: 0,
            trending_score: 0.0,
            seeders: 0,
        }
    }

    fn variant(i: usize) -> VariantRecord {
        VariantRecord {
            id: format!("var-{i:02}"),
            item_id: "item-00".into(),
            infohash_v1: Some(format!("{:040x}", i + 1)),
            infohash_v2: None,
            quant_label: Some(format!("QUANT-{i:02}")),
            files_json: "[]".into(),
            size_bytes: (i as u64 + 1) * 1_000_000,
            est_vram_gb: 1.0,
            est_kv_gb_per_8k: 0.1,
            magnet_uri: String::new(),
            magnet_v2_only: false,
            seeds: 1,
            leechers: 0,
            has_pickle: false,
            terms_gated: false,
            terms_accepted_at: None,
            trust_source: "unverified".into(),
            packing_version: None,
            webseeds_json: "[]".into(),
            badges_json: "[]".into(),
            trust_json: "{}".into(),
        }
    }

    fn transfer(i: usize) -> TransferRecord {
        TransferRecord {
            id: format!("tx-{i:02}"),
            variant_id: format!("var-{i:02}"),
            stage: "downloading".into(),
            target_tier: "staging".into(),
            progress_bytes: 0,
            total_bytes: 1,
            uploaded_bytes_total: 0,
            ratio: 0.0,
            seed_rule_id: None,
            vetting_status: "vetted".into(),
            updated_ts: format!("2026-01-01T00:00:{i:02}Z"),
            engine_id: None,
            staging_path: None,
            download_speed_bps: 0,
            upload_speed_bps: 0,
            peers: 0,
            error_msg: None,
            quarantine_report: None,
        }
    }

    fn library_entry(i: usize) -> LibraryEntry {
        LibraryEntry {
            id: format!("lib-{i:02}"),
            item_type: "model".into(),
            category: "llm".into(),
            dest_path: format!("/tmp/lib-{i:02}"),
            verified_sha256: String::new(),
            header_check: "ok".into(),
            vetting_status: "vetted".into(),
            ready_for_json: "[]".into(),
            seeding_active: false,
            added_ts: format!("2026-01-01T00:00:{i:02}Z"),
            size_bytes: 0,
            torrent_path: None,
            magnet_uri: None,
            quarantine_report: None,
        }
    }

    /// In-memory DB with N rows in every list (no network, no downloads).
    fn seeded_db(n: usize) -> Database {
        let db = Database::open_in_memory().unwrap();
        for i in 0..n {
            db.upsert_catalog_item(&catalog_item(i)).unwrap();
            db.upsert_variant(&variant(i)).unwrap();
            db.upsert_transfer(&transfer(i)).unwrap();
            db.upsert_library_entry(&library_entry(i)).unwrap();
            db.stage_queue_request("agent", &format!("var-{i:02}"), "test", 64.0, false)
                .unwrap();
        }
        db
    }

    fn loaded(db: &Database) -> TuiState {
        TuiState::load(&OmogConfig::default(), db).unwrap()
    }

    fn draw_sized(term: &mut Terminal<TestBackend>, st: &mut TuiState) -> String {
        term.draw(|f| draw_dashboard(f, st)).unwrap();
        let buf = term.backend().buffer();
        let area = *buf.area();
        let mut out = String::new();
        for y in 0..area.height {
            for x in 0..area.width {
                out.push_str(buf[(x, y)].symbol());
            }
            out.push('\n');
        }
        out
    }

    fn term(w: u16, h: u16) -> Terminal<TestBackend> {
        Terminal::new(TestBackend::new(w, h)).unwrap()
    }

    fn needle(st: &TuiState, pane: Pane, i: usize) -> String {
        match pane {
            Pane::Drops => format!("org/{}", st.drops[i].name),
            Pane::Inspect => {
                let v = &st.inspected.as_ref().unwrap().variants[i];
                v.quant_label.clone().unwrap_or_else(|| v.id.clone())
            }
            Pane::Swarm => st.dashboard_transfers[i].variant_id.clone(),
            Pane::Queue => st.queue[i].variant_id.clone(),
            Pane::Library => st.library[i].id.clone(),
        }
    }

    fn tab_for(pane: Pane) -> Tab {
        match pane {
            Pane::Drops | Pane::Inspect | Pane::Queue => Tab::Search,
            Pane::Swarm => Tab::Dashboard,
            Pane::Library => Tab::Library,
        }
    }

    /// Put the given list in front and make navigation act on it.
    fn focus(st: &mut TuiState, pane: Pane) {
        st.tab = tab_for(pane);
        st.search_queue_focus = pane == Pane::Queue;
        st.inspect_open = pane == Pane::Inspect;
        st.focused_pane = pane;
    }

    fn press(st: &mut TuiState, db: &Database, code: KeyCode) {
        assert!(handle_key(st, db, code, KeyModifiers::NONE).unwrap());
    }

    fn type_text(st: &mut TuiState, db: &Database, text: &str) {
        for c in text.chars() {
            press(st, db, KeyCode::Char(c));
        }
    }

    // ---- Persistent scrolling (adapted from the v1 multi-pane tests) ----

    #[test]
    fn seeded_lists_have_expected_lengths_and_order() {
        let db = seeded_db(N);
        let mut st = loaded(&db);
        // Search starts cleanly idle/empty until the user searches.
        assert!(st.drops.is_empty(), "Search must start idle/empty on initial load");
        assert_eq!(st.drops_total, N);
        assert_eq!(st.tab, Tab::Dashboard);
        st.search_query = "model".into();
        st.refresh(&db).unwrap();
        for pane in Pane::ALL {
            assert_eq!(st.pane_len(pane), N, "{pane:?}");
        }
        assert_eq!(st.drops[0].name, "model-00");
    }

    #[test]
    fn arrow_down_past_viewport_scrolls_every_list() {
        let db = seeded_db(N);
        for pane in Pane::ALL {
            let mut st = loaded(&db);
            if matches!(pane, Pane::Drops | Pane::Inspect) {
                st.search_query = "model".into();
                st.refresh(&db).unwrap();
            }
            focus(&mut st, pane);
            let mut t = term(160, 30);
            let first = needle(&st, pane, 0);
            let last = needle(&st, pane, N - 1);
            let screen = draw_sized(&mut t, &mut st);
            assert!(screen.contains(&first), "{pane:?}: first row visible initially\n{screen}");
            assert!(!screen.contains(&last), "{pane:?}: last row should start off-screen\n{screen}");

            for _ in 0..(N - 1) {
                st.move_down(&db).unwrap();
            }
            assert_eq!(st.pane_selected(pane), N - 1, "{pane:?}");
            let screen = draw_sized(&mut t, &mut st);
            assert!(st.pane_table_state_offset(pane) > 0, "{pane:?}: viewport offset should advance\n{screen}");
            assert!(screen.contains(&last), "{pane:?}: selected last row must be visible\n{screen}");

            st.move_up(&db).unwrap();
            let screen = draw_sized(&mut t, &mut st);
            assert!(screen.contains(&needle(&st, pane, N - 2)), "{screen}");
            st.move_home(&db).unwrap();
            let screen = draw_sized(&mut t, &mut st);
            assert_eq!(st.pane_table_state_offset(pane), 0, "{pane:?}\n{screen}");
            assert!(screen.contains(&first), "{pane:?}: first row back in view\n{screen}");

            st.move_end(&db).unwrap();
            draw_sized(&mut t, &mut st);
            for _ in 0..N {
                st.move_up(&db).unwrap();
                draw_sized(&mut t, &mut st);
            }
            assert_eq!(st.pane_table_state_offset(pane), 0, "{pane:?}");
        }
    }

    #[test]
    fn stepping_down_one_row_at_a_time_keeps_selection_visible() {
        let db = seeded_db(N);
        for pane in Pane::ALL {
            let mut st = loaded(&db);
            if matches!(pane, Pane::Drops | Pane::Inspect) {
                st.search_query = "model".into();
                st.refresh(&db).unwrap();
            }
            focus(&mut st, pane);
            let mut t = term(160, 30);
            draw_sized(&mut t, &mut st);
            for i in 1..N {
                st.move_down(&db).unwrap();
                let screen = draw_sized(&mut t, &mut st);
                assert!(screen.contains(&needle(&st, pane, i)), "{pane:?}: row {i} scrolled out\n{screen}");
            }
            for i in (0..(N - 1)).rev() {
                st.move_up(&db).unwrap();
                let screen = draw_sized(&mut t, &mut st);
                assert!(screen.contains(&needle(&st, pane, i)), "{pane:?}: row {i} scrolled out going up\n{screen}");
            }
            assert_eq!(st.pane_table_state_offset(pane), 0);
        }
    }

    #[test]
    fn page_and_home_end_keys_work_on_long_lists() {
        let db = seeded_db(N);
        let mut st = loaded(&db);
        st.tab = Tab::Search;
        st.search_query = "model".into();
        st.refresh(&db).unwrap();
        let mut t = term(120, 30);
        st.page_down(&db).unwrap();
        assert_eq!(st.selected_drop, PAGE_STEP);
        st.page_down(&db).unwrap();
        assert_eq!(st.selected_drop, 2 * PAGE_STEP);
        st.page_down(&db).unwrap();
        assert_eq!(st.selected_drop, N - 1, "PageDown clamps at the end");
        let screen = draw_sized(&mut t, &mut st);
        assert!(screen.contains("org/model-23"), "{screen}");
        assert!(st.drops_state.offset() > 0);
        st.page_up(&db).unwrap();
        assert_eq!(st.selected_drop, N - 1 - PAGE_STEP);
        st.move_end(&db).unwrap();
        assert_eq!(st.selected_drop, N - 1);
        st.move_home(&db).unwrap();
        assert_eq!(st.selected_drop, 0);
        let screen = draw_sized(&mut t, &mut st);
        assert_eq!(st.drops_state.offset(), 0);
        assert!(screen.contains("org/model-00"), "{screen}");
    }

    #[test]
    fn navigation_never_panics_on_empty_or_short_lists() {
        for n in [0usize, 1, 3] {
            let db = seeded_db(n);
            for tab in Tab::ALL {
                for pane in Pane::ALL {
                    let mut st = loaded(&db);
                    focus(&mut st, pane);
                    st.tab = tab;
                    let mut t = term(90, 24);
                    for _ in 0..3 {
                        st.move_down(&db).unwrap();
                        st.page_down(&db).unwrap();
                        st.move_end(&db).unwrap();
                        draw_sized(&mut t, &mut st);
                        st.move_up(&db).unwrap();
                        st.page_up(&db).unwrap();
                        st.move_home(&db).unwrap();
                        st.cycle_sub(&db, false).unwrap();
                        draw_sized(&mut t, &mut st);
                    }
                }
            }
        }
    }

    #[test]
    fn filter_change_resets_selection_and_offset_cleanly() {
        let db = seeded_db(N);
        let mut st = loaded(&db);
        st.tab = Tab::Search;
        st.search_query = "model".into();
        st.vetting_filter = "all".into();
        st.refresh(&db).unwrap();
        let mut t = term(120, 24);
        st.move_end(&db).unwrap();
        draw_sized(&mut t, &mut st);
        assert!(st.drops_state.offset() > 0);
        st.search_vetting = "vetted".into();
        st.reset_filtered_panes();
        st.refresh(&db).unwrap();
        assert_eq!(st.selected_drop, 0);
        let screen = draw_sized(&mut t, &mut st);
        assert_eq!(st.drops_state.offset(), 0);
        assert!(screen.contains("org/model-00"), "{screen}");

        st.move_end(&db).unwrap();
        draw_sized(&mut t, &mut st);
        st.search_vetting = "unvetted".into(); // no rows
        st.reset_filtered_panes();
        st.refresh(&db).unwrap();
        let screen = draw_sized(&mut t, &mut st);
        assert!(st.drops.is_empty());
        assert_eq!(st.selected_drop, 0);
        assert_eq!(st.drops_state.offset(), 0, "{screen}");
        assert_eq!(st.drops_state.selected(), None);
    }

    #[test]
    fn tab_and_a_switch_search_focus_between_results_and_queue() {
        let db = seeded_db(N);
        let mut st = loaded(&db);
        st.tab = Tab::Search;
        assert_eq!(st.active_pane(), Pane::Drops);
        press(&mut st, &db, KeyCode::Tab);
        assert_eq!(st.active_pane(), Pane::Queue);
        st.move_down(&db).unwrap();
        assert_eq!(st.selected_queue, 1);
        assert_eq!(st.selected_drop, 0, "results untouched while queue focused");
        press(&mut st, &db, KeyCode::Char('a'));
        assert_eq!(st.active_pane(), Pane::Drops);
    }

    // ---- Slash search (/) ------------------------------------------------

    fn search_db() -> Database {
        let db = seeded_db(N);
        let mut u = catalog_item(N);
        u.id = "unsloth-qwen3-32b-gguf".into();
        u.slug = "unsloth-qwen3-32b-gguf".into();
        u.org = "unsloth".into();
        u.name = "Qwen3-32B-GGUF".into();
        u.repo_id = "unsloth/Qwen3-32B-GGUF".into();
        u.release_ts = "2025-01-01T00:00:00Z".into();
        db.upsert_catalog_item(&u).unwrap();
        db
    }

    const TOTAL: usize = N + 1;

    #[test]
    fn slash_search_shows_bar_live_filters_and_counts_matches() {
        let db = search_db();
        let mut st = loaded(&db);
        let mut t = term(160, 40);
        // Starts cleanly idle/empty (no pre-fetched Unsloth results).
        assert!(st.drops.is_empty());
        assert_eq!(st.drops_total, TOTAL);
        st.switch_tab(Tab::Search);
        assert!(st.search_strip_visible(), "Search bar always visible on 2 SEARCH");
        let idle_screen = draw_sized(&mut t, &mut st);
        assert!(idle_screen.contains("Search models, tools, datasets... ( / )"), "{idle_screen}");
        assert!(!idle_screen.contains("unsloth/Qwen3-32B-GGUF"), "idle Search must not show pre-fetched Unsloth\n{idle_screen}");

        press(&mut st, &db, KeyCode::Char('/'));
        assert!(st.search_mode);
        assert_eq!(st.tab, Tab::Search, "/ on 2 SEARCH stays on 2 SEARCH");
        let screen = draw_sized(&mut t, &mut st);
        assert!(screen.contains("Search: ▏"), "{screen}");
        assert!(!screen.contains("Enter: search"), "no instructional clutter inside active search box\n{screen}");

        type_text(&mut st, &db, "unsloth");
        assert_eq!(st.drops.len(), 1);
        assert_eq!(st.selected_drop, 0);
        assert_eq!(st.drops_state.offset(), 0);
        assert_eq!(st.inspected.as_ref().map(|v| v.item.org.as_str()), Some("unsloth"));
        let screen = draw_sized(&mut t, &mut st);
        assert!(screen.contains("Search: unsloth▏"), "{screen}");
        assert!(screen.contains("unsloth/Qwen3-32B-GGUF"), "match visible\n{screen}");
        assert!(!screen.contains("org/model-00"), "non-matches filtered out\n{screen}");
        assert!(screen.contains("unsloth / Qwen3-32B-GGUF"), "inspect synced\n{screen}");

        press(&mut st, &db, KeyCode::Backspace);
        type_text(&mut st, &db, "x");
        assert_eq!(st.search_query, "unslotx");
        assert!(st.drops.is_empty());
        handle_key(&mut st, &db, KeyCode::Char('u'), KeyModifiers::CONTROL).unwrap();
        assert_eq!(st.search_query, "");
        assert!(st.drops.is_empty(), "clearing query returns to idle/empty");
        type_text(&mut st, &db, "UNSLOTH-QWEN3");
        assert_eq!(st.drops.len(), 1, "slug/id match, case-insensitive");
    }

    #[test]
    fn slash_search_zero_matches_shows_count_and_empty_state() {
        let db = search_db();
        let mut st = loaded(&db);
        let mut t = term(160, 40);
        press(&mut st, &db, KeyCode::Char('/'));
        type_text(&mut st, &db, "zzzz-no-match");
        assert!(st.drops.is_empty());
        assert!(st.inspected.is_none());
        let screen = draw_sized(&mut t, &mut st);
        assert!(screen.contains("Search: zzzz-no-match▏"), "{screen}");
        assert!(screen.contains("No matches for \"zzzz-no-match\" — press Esc to clear"), "{screen}");

        press(&mut st, &db, KeyCode::Esc);
        assert!(!st.search_mode);
        assert!(st.drops.is_empty(), "Esc clears back to idle/empty");
        let screen = draw_sized(&mut t, &mut st);
        assert!(!screen.contains("No matches"), "{screen}");
        assert!(screen.contains("Search models, tools, datasets... ( / )"), "{screen}");
    }

    #[test]
    fn enter_keeps_filter_pill_visible_and_esc_clears_it() {
        let db = search_db();
        let mut u2 = catalog_item(N + 1);
        u2.id = "unsloth-qwen4".into();
        u2.slug = "unsloth-qwen4".into();
        u2.org = "unsloth".into();
        u2.name = "Qwen4-35B-GGUF".into();
        u2.repo_id = "unsloth/Qwen4-35B-GGUF".into();
        u2.release_ts = "2025-01-02T00:00:00Z".into();
        db.upsert_catalog_item(&u2).unwrap();
        let total = TOTAL + 1;

        let mut st = loaded(&db);
        let mut t = term(160, 40);
        press(&mut st, &db, KeyCode::Char('/'));
        type_text(&mut st, &db, "unsloth");
        press(&mut st, &db, KeyCode::Enter);
        assert!(!st.search_mode);
        assert_eq!(st.search_query, "unsloth");
        assert_eq!(st.drops.len(), 2);
        let screen = draw_sized(&mut t, &mut st);
        assert!(screen.contains("filter: \"unsloth\""), "{screen}");
        assert!(screen.contains(&format!("2 / {total} matches")), "{screen}");
        assert!(screen.contains("Esc: clear filter"), "{screen}");
        assert!(!screen.contains("Search: unsloth▏"), "{screen}");

        assert_eq!(st.selected_drop, 0);
        press(&mut st, &db, KeyCode::Down);
        assert_eq!(st.selected_drop, 1);
        press(&mut st, &db, KeyCode::Char('j'));
        assert_eq!(st.selected_drop, 1, "clamped at end of filtered list");
        press(&mut st, &db, KeyCode::Char('k'));
        assert_eq!(st.selected_drop, 0);
        press(&mut st, &db, KeyCode::Tab);
        assert!(st.search_queue_focus);
        assert_eq!(st.drops.len(), 2, "filter still applied");
        let screen = draw_sized(&mut t, &mut st);
        assert!(screen.contains("filter: \"unsloth\""), "pill persists\n{screen}");
        assert!(!screen.contains("org/model-00"), "{screen}");

        press(&mut st, &db, KeyCode::Esc);
        assert!(st.search_query.is_empty());
        assert!(st.drops.is_empty(), "Esc clears back to idle/empty");
        assert_eq!(st.selected_drop, 0);
        assert_eq!(st.drops_state.offset(), 0);
        let screen = draw_sized(&mut t, &mut st);
        assert!(!screen.contains("★ filter:"), "{screen}");
        assert!(screen.contains("Search models, tools, datasets... ( / )"), "{screen}");
    }

    #[test]
    fn live_search_does_not_prematurely_dump_cached_sqlite_rows_while_typing() {
        let db = search_db();
        let mut st = loaded(&db);
        st.live_search_enabled = true;
        st.switch_tab(Tab::Search);
        let mut t = term(160, 40);

        press(&mut st, &db, KeyCode::Char('/'));
        type_text(&mut st, &db, "unsloth");
        // Typing must NOT auto-fire live search or dump cached local rows before Enter.
        assert!(st.search_mode);
        assert!(!st.search_loading, "live search must wait for Enter");
        assert!(!st.search_live_ready);
        assert!(st.drops.is_empty(), "must not prematurely dump cached SQLite rows while typing");
        let screen = draw_sized(&mut t, &mut st);
        assert!(screen.contains("Press Enter to search live hubs for \"unsloth\""), "{screen}");
        assert!(!screen.contains("unsloth/Qwen3-32B-GGUF"), "{screen}");

        // Esc cancels and returns cleanly to idle.
        press(&mut st, &db, KeyCode::Esc);
        assert!(!st.search_mode);
        assert!(!st.search_loading);
        assert!(!st.search_live_ready);
        assert!(st.drops.is_empty());
    }

    #[test]
    fn slash_from_other_tabs_jumps_to_search_with_bar_open() {
        let db = search_db();
        for tab in [Tab::Dashboard, Tab::Traffic, Tab::Settings] {
            let mut st = loaded(&db);
            st.tab = tab;
            let mut t = term(160, 40);
            press(&mut st, &db, KeyCode::Char('/'));
            assert_eq!(st.tab, Tab::Search, "{tab:?}");
            assert!(st.search_mode);
            type_text(&mut st, &db, "unsloth");
            let screen = draw_sized(&mut t, &mut st);
            assert!(screen.contains("Search: unsloth▏"), "{screen}");
            assert!(screen.contains("unsloth/Qwen3-32B-GGUF"), "{screen}");
        }
        // Library and News: / filters that tab instead.
        let mut st = loaded(&db);
        st.tab = Tab::Library;
        press(&mut st, &db, KeyCode::Char('/'));
        assert_eq!(st.tab, Tab::Library);
        assert!(st.library_search_mode);
        type_text(&mut st, &db, "lib-07");
        assert_eq!(st.library.len(), 1);
        let mut st = loaded(&db);
        st.tab = Tab::News;
        press(&mut st, &db, KeyCode::Char('/'));
        assert_eq!(st.tab, Tab::News);
        assert!(st.news_search_mode);
    }

    #[test]
    fn slash_search_ranks_direct_matches_first_and_shows_matched_in_hint() {
        let db = search_db();
        let mut tagged = catalog_item(N + 2);
        tagged.id = "mradermacher-tagged".into();
        tagged.slug = "mradermacher-tagged".into();
        tagged.org = "mradermacher".into();
        tagged.name = "tagged".into();
        tagged.repo_id = "mradermacher/tagged".into();
        tagged.tags_json = r#"["gguf","unsloth"]"#.into();
        tagged.release_ts = "2027-01-01T00:00:00Z".into();
        db.upsert_catalog_item(&tagged).unwrap();

        let mut st = loaded(&db);
        press(&mut st, &db, KeyCode::Char('/'));
        type_text(&mut st, &db, "unsloth");
        assert_eq!(st.drops.len(), 2);
        assert_eq!(st.drops[0].org, "unsloth", "direct org match ranks first");
        assert_eq!(st.drops[1].org, "mradermacher");
        assert_eq!(st.drop_match_reasons[1].as_deref(), Some("Matched in tags: unsloth"));

        let web: Vec<(String, Option<String>)> = db
            .search_catalog_filtered(Some("all"), Some("unsloth"), Some("all"))
            .unwrap()
            .into_iter()
            .map(|h| (h.item.id, h.match_reason))
            .collect();
        let tui: Vec<(String, Option<String>)> = st
            .drops
            .iter()
            .zip(st.drop_match_reasons.iter())
            .map(|(d, r)| (d.id.clone(), r.clone()))
            .collect();
        assert_eq!(web, tui);

        let mut t = term(160, 40);
        let screen = draw_sized(&mut t, &mut st);
        assert!(!screen.contains("Matched in"), "no hint while a direct match is selected");
        press(&mut st, &db, KeyCode::Enter);
        press(&mut st, &db, KeyCode::Down);
        assert_eq!(st.selected_drop, 1);
        let screen = draw_sized(&mut t, &mut st);
        assert!(screen.contains("Matched in tags: unsloth"), "{screen}");

        press(&mut st, &db, KeyCode::Esc);
        assert!(st.drop_match_reasons.iter().all(|r| r.is_none()));
    }

    // ---- v2.0 six-tab TUI --------------------------------------------------

    fn news(id: &str, kind: &str, title: &str, i: usize) -> NewsItem {
        NewsItem {
            id: id.into(),
            kind: kind.into(),
            source: "Test Feed".into(),
            title: title.into(),
            url: format!("https://example.invalid/{id}"),
            summary: "summary".into(),
            published_ts: format!("2026-12-2{}T00:00:00Z", i % 10),
            is_breaking: i == 0,
            read_at: None,
            fetched_ts: "2026-12-21T00:00:00Z".into(),
        }
    }

    #[test]
    fn six_tab_navigation_and_top_bar() {
        let db = seeded_db(3);
        let mut st = loaded(&db);
        let mut t = term(160, 40);
        let screen = draw_sized(&mut t, &mut st);
        for label in ["1 DASHBOARD", "2 SEARCH", "3 TRAFFIC", "4 LIBRARY", "5 NEWS", "6 SETTINGS"] {
            assert!(screen.contains(label), "{label}\n{screen}");
        }
        assert!(screen.contains("VETTING: ON"), "{screen}");
        assert!(screen.contains("GIVE-BACK: OFF"), "{screen}");
        assert!(screen.contains("? keybinds"), "footer hints end with ? keybinds\n{screen}");
        for (key, tab) in [('2', Tab::Search), ('3', Tab::Traffic), ('4', Tab::Library), ('5', Tab::News), ('6', Tab::Settings), ('1', Tab::Dashboard)] {
            press(&mut st, &db, KeyCode::Char(key));
            assert_eq!(st.tab, tab);
            draw_sized(&mut t, &mut st);
        }
        handle_key(&mut st, &db, KeyCode::Char('S'), KeyModifiers::SHIFT).unwrap();
        assert_eq!(st.tab, Tab::Settings);
        press(&mut st, &db, KeyCode::Char('s'));
        assert_eq!(st.tab, Tab::Settings, "lowercase s outside Library opens Settings");
        // Narrow terminal still renders every tab without panicking.
        for tab in Tab::ALL {
            st.tab = tab;
            let mut small = term(80, 24);
            draw_sized(&mut small, &mut st);
        }
        st.vetting_enabled = false;
        st.tab = Tab::Dashboard;
        let screen = draw_sized(&mut t, &mut st);
        assert!(screen.contains("UNVETTED"), "{screen}");
    }

    #[test]
    fn dashboard_splits_70_30_when_attention_and_collapses_when_clear() {
        let db = seeded_db(2); // queue requests are pending -> needs attention
        let mut st = loaded(&db);
        assert!(st.need_attention_count() > 0);
        let mut t = term(160, 40);
        let screen = draw_sized(&mut t, &mut st);
        assert!(screen.contains("NEED ATTN."), "{screen}");
        assert!(screen.contains("VITALS"), "{screen}");
        assert!(!screen.contains("Attention: 0"), "{screen}");
        let vitals_line = screen.lines().find(|l| l.contains("VITALS")).unwrap().to_string();
        let attn_col = vitals_line[..vitals_line.find("NEED ATTN.").unwrap()].chars().count();
        assert!(attn_col > 90 && attn_col < 125, "NEED ATTN. starts near 70% ({attn_col})\n{screen}");

        // Narrow terminal stacks NEED ATTN. above Vitals.
        let mut narrow = term(80, 30);
        let screen = draw_sized(&mut narrow, &mut st);
        let a = screen.lines().position(|l| l.contains("NEED ATTN.")).unwrap();
        let v = screen.lines().position(|l| l.contains("VITALS")).unwrap();
        assert!(a < v, "stacked\n{screen}");

        // Approve / reject from the Dashboard.
        press(&mut st, &db, KeyCode::Char('y'));
        assert_eq!(st.pending_queue.len(), 1);

        // Clear everything -> NEED ATTN. hidden, Vitals full width with calm chip.
        let db2 = Database::open_in_memory().unwrap();
        let mut st2 = loaded(&db2);
        assert_eq!(st2.need_attention_count(), 0);
        let screen = draw_sized(&mut t, &mut st2);
        assert!(!screen.contains("NEED ATTN."), "{screen}");
        assert!(screen.contains("Attention: 0 ✓"), "{screen}");
        let line = screen.lines().find(|l| l.contains("VITALS")).unwrap();
        assert!(line.trim_end().ends_with('┐') || line.trim_end().ends_with('╮'), "{line}");
        let _ = &mut st2;
    }

    #[test]
    fn dashboard_ticker_shows_hides_and_steps() {
        let db = seeded_db(1);
        for i in 0..5 {
            db.upsert_news_item(&news(&format!("n{i}"), if i == 4 { "policy" } else { "models" }, &format!("Headline number {i}"), i)).unwrap();
        }
        let mut st = loaded(&db);
        let mut t = term(160, 40);
        assert!(st.cfg.show_news_ticker);
        assert_eq!(st.ticker.len(), 2, "policy excluded while opt-in is off; newest 2 models");
        let screen = draw_sized(&mut t, &mut st);
        assert!(screen.contains("■ □"), "{screen}");
        assert!(screen.contains("Headline number 3"), "{screen}");
        press(&mut st, &db, KeyCode::Char('p'));
        assert!(st.ticker_paused);
        press(&mut st, &db, KeyCode::Char('>'));
        assert_eq!(st.ticker_idx, 1);
        press(&mut st, &db, KeyCode::Char(','));
        assert_eq!(st.ticker_idx, 0);
        press(&mut st, &db, KeyCode::Enter);
        assert_eq!(st.tab, Tab::News, "Enter opens the story in 5 NEWS");
        assert!(db.get_news_item("n3").unwrap().read_at.is_some());

        st.tab = Tab::Dashboard;
        st.cfg.show_news_ticker = false;
        st.refresh(&db).unwrap();
        let screen = draw_sized(&mut t, &mut st);
        assert!(!screen.contains("■ □"), "ticker hidden\n{screen}");
        assert!(!screen.contains("Headline number"), "{screen}");
    }

    #[test]
    fn keybinds_modal_opens_closes_and_preserves_state_and_ignores_typing() {
        let db = search_db();
        let mut st = loaded(&db);
        st.tab = Tab::Search;
        let mut t = term(160, 40);
        press(&mut st, &db, KeyCode::Char('/'));
        type_text(&mut st, &db, "model-1?");
        assert!(!st.keybinds_open, "? typed into search is text");
        assert_eq!(st.search_query, "model-1?");
        press(&mut st, &db, KeyCode::Enter);
        for _ in 0..12 {
            st.move_down(&db).unwrap();
        }
        draw_sized(&mut t, &mut st);
        let before = (st.tab, st.selected_drop, st.drops_state.offset(), st.search_query.clone());
        press(&mut st, &db, KeyCode::Char('?'));
        assert!(st.keybinds_open);
        let screen = draw_sized(&mut t, &mut st);
        assert!(screen.contains("KEYBINDS"), "{screen}");
        assert!(screen.contains("Shift+R"), "{screen}");
        press(&mut st, &db, KeyCode::Down);
        press(&mut st, &db, KeyCode::Esc);
        assert!(!st.keybinds_open);
        assert_eq!((st.tab, st.selected_drop, st.drops_state.offset(), st.search_query.clone()), before);
        press(&mut st, &db, KeyCode::Char('?'));
        press(&mut st, &db, KeyCode::Char('?'));
        assert!(!st.keybinds_open);

        // Settings lists sections 01–07 only; keybinds live in the ? modal.
        st.tab = Tab::Settings;
        let screen = draw_sized(&mut t, &mut st);
        assert!(screen.contains("07 Daemon & Setup Wizard"), "{screen}");
        assert!(!screen.contains("08 Keybinds"), "{screen}");
        // A stale removed section index (old 08) falls back to 01 Appearance.
        st.settings_section = 7;
        let screen = draw_sized(&mut t, &mut st);
        assert!(screen.contains("01 Appearance & Themes"), "{screen}");
        assert!(screen.contains("TUI THEME"), "{screen}");
    }

    #[test]
    fn context_refresh_and_global_refresh_update_status_bar() {
        let db = seeded_db(2);
        let mut st = loaded(&db);
        let mut t = term(180, 40);
        let expect = [
            (Tab::Dashboard, "Refreshed Dashboard"),
            (Tab::Search, "Refreshed Search · catalog & Agent Queue"),
            (Tab::Traffic, "Refreshed Traffic"),
            (Tab::Library, "Library rescan complete"),
            (Tab::News, "News up to date (cached) (Policy off)"),
            (Tab::Settings, "Rescanned Omarchy themes"),
        ];
        for (tab, msg) in expect {
            st.tab = tab;
            press(&mut st, &db, KeyCode::Char('r'));
            assert!(st.status_msg.starts_with(msg), "{tab:?}: {}", st.status_msg);
            let screen = draw_sized(&mut t, &mut st);
            assert!(screen.contains(msg), "{screen}");
        }
        st.tab = Tab::Traffic;
        handle_key(&mut st, &db, KeyCode::Char('R'), KeyModifiers::SHIFT).unwrap();
        assert!(st.status_msg.starts_with("Global refresh complete"), "{}", st.status_msg);
        let screen = draw_sized(&mut t, &mut st);
        assert!(screen.contains("Global refresh complete"), "{screen}");
        assert!(st.config_path.is_none(), "tests never persist config");
    }

    #[test]
    fn news_hides_policy_unless_opted_in() {
        let db = Database::open_in_memory().unwrap();
        db.upsert_news_item(&news("m", "models", "Model story", 1)).unwrap();
        db.upsert_news_item(&news("p", "policy", "Policy story", 2)).unwrap();
        let mut st = loaded(&db);
        st.tab = Tab::News;
        let mut t = term(160, 40);
        assert!(!st.cfg.news_policy_enabled);
        assert_eq!(st.news.len(), 1);
        let screen = draw_sized(&mut t, &mut st);
        assert!(screen.contains("Model story"), "{screen}");
        assert!(!screen.contains("Policy"), "policy hidden\n{screen}");

        st.cfg.news_policy_enabled = true;
        st.refresh(&db).unwrap();
        assert_eq!(st.news.len(), 2);
        let screen = draw_sized(&mut t, &mut st);
        assert!(screen.contains("Policy & Access"), "{screen}");
        assert!(screen.contains("Policy story"), "{screen}");
    }

    #[test]
    fn settings_disable_vetting_requires_typed_phrase() {
        let db = seeded_db(1);
        let mut st = loaded(&db);
        st.tab = Tab::Settings;
        st.settings_section = 3;
        press(&mut st, &db, KeyCode::Enter);
        assert!(st.disable_vetting_prompt.is_some());
        type_text(&mut st, &db, "disable");
        press(&mut st, &db, KeyCode::Enter);
        assert!(st.vetting_enabled, "wrong phrase keeps vetting on");
        press(&mut st, &db, KeyCode::Enter);
        type_text(&mut st, &db, "DISABLE VETTING");
        press(&mut st, &db, KeyCode::Enter);
        assert!(!st.vetting_enabled);
        assert!(st.config_path.is_none());
    }

    #[test]
    fn library_seed_toggle_uses_preseed_vetting_hook() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("safe-model");
        std::fs::create_dir_all(&path).unwrap();
        std::fs::write(path.join("README.md"), b"safe content").unwrap();
        let db = Database::open_in_memory().unwrap();
        let mut e = library_entry(0);
        e.dest_path = path.display().to_string();
        db.upsert_library_entry(&e).unwrap();
        let mut st = loaded(&db);
        st.tab = Tab::Library;
        press(&mut st, &db, KeyCode::Char('s'));
        let after = db.get_library_entry("lib-00").unwrap();
        assert!(after.seeding_active, "{}", st.status_msg);
        press(&mut st, &db, KeyCode::Enter);
        assert!(!db.get_library_entry("lib-00").unwrap().seeding_active, "{}", st.status_msg);

        let mut held = library_entry(1);
        held.vetting_status = "quarantined".into();
        db.upsert_library_entry(&held).unwrap();
    }

    #[test]
    fn search_tools_scope_defaults_vetting_to_all_and_manual_override_sticks_until_leaving() {
        let db = Database::open_in_memory().unwrap();
        crate::adapters::seed_offline_catalog(&db).unwrap();
        let mut st = loaded(&db);
        st.switch_tab(Tab::Search);
        assert_eq!(st.search_vetting, "vetted");
        st.cycle_scope(); // all -> model
        assert_eq!(st.scope_filter, "model");
        assert_eq!(st.search_vetting, "vetted");
        st.cycle_scope(); // model -> tool
        assert_eq!(st.scope_filter, "tool");
        assert_eq!(st.search_vetting, "all");
        // Manual override inside Tools: A -> V -> NV
        handle_key(&mut st, &db, KeyCode::Char('v'), KeyModifiers::NONE).unwrap();
        assert_eq!(st.search_vetting, "vetted");
        st.cycle_scope(); // tool -> dataset
        assert_eq!(st.search_vetting, "vetted");
        st.cycle_scope(); // dataset -> all
        assert_eq!(st.search_vetting, "vetted");
        st.cycle_scope(); // all -> model
        st.cycle_scope(); // model -> tool again: override cleared, back to A
        assert_eq!(st.search_vetting, "all");
        handle_key(&mut st, &db, KeyCode::Char('v'), KeyModifiers::NONE).unwrap(); // V
        handle_key(&mut st, &db, KeyCode::Char('v'), KeyModifiers::NONE).unwrap(); // NV
        assert_eq!(st.search_vetting, "unvetted");
        // Other tabs keep their own shared filter untouched by Search defaults.
        assert_eq!(st.vetting_filter, "vetted");
    }

    #[test]
    fn about_modal_opens_scrolls_closes_and_is_ignored_while_typing() {
        let db = search_db();
        let mut st = loaded(&db);
        st.tab = Tab::Search;
        let mut t = term(160, 44);
        // Typing 'i' in Search input stays text and never opens About.
        press(&mut st, &db, KeyCode::Char('/'));
        type_text(&mut st, &db, "mistral");
        assert!(!st.about_open, "'i' typed in search input must stay text");
        assert_eq!(st.search_query, "mistral");
        press(&mut st, &db, KeyCode::Esc);

        // Footer advertises the About keybind.
        let base_screen = draw_sized(&mut t, &mut st);
        assert!(base_screen.contains("i about"), "footer must advertise i about: {base_screen}");

        // Pressing 'i' outside input opens About with all expected Web UI parity fields.
        press(&mut st, &db, KeyCode::Char('i'));
        assert!(st.about_open);
        let screen = draw_sized(&mut t, &mut st);
        assert!(screen.contains("ABOUT OMOG"), "{screen}");
        assert!(screen.contains("Mogging the oligarchy."), "{screen}");
        assert!(screen.contains("Omog v0.1.4-beta · by JMDCO"), "{screen}");
        assert!(screen.contains("MITNC-1.1"), "{screen}");
        assert!(screen.contains("Rust | Grok Bot | Axum | Ratatui | SQLite"), "{screen}");
        assert!(!screen.to_lowercase().contains("tailwind"), "must never mention Tailwind: {screen}");
        assert!(screen.contains("https://github.com/JMDCO/omog"), "{screen}");
        assert!(screen.contains("Mick Jay"), "{screen}");
        assert!(screen.contains("© 2026 JMDCO"), "{screen}");
        assert!(screen.contains("Esc or i closes"), "{screen}");

        // Arrow/PgDn scroll works while open and Esc closes + resets scroll.
        press(&mut st, &db, KeyCode::Down);
        assert_eq!(st.about_scroll, 1);
        press(&mut st, &db, KeyCode::PageDown);
        assert_eq!(st.about_scroll, 11);
        press(&mut st, &db, KeyCode::Up);
        assert_eq!(st.about_scroll, 10);
        press(&mut st, &db, KeyCode::Esc);
        assert!(!st.about_open);
        assert_eq!(st.about_scroll, 0);

        // 'i' toggles closed too.
        press(&mut st, &db, KeyCode::Char('i'));
        assert!(st.about_open);
        press(&mut st, &db, KeyCode::Char('i'));
        assert!(!st.about_open);
    }
}


