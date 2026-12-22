use crate::config::{DISABLE_VETTING_PHRASE, OmogConfig, validate_vetting_override};
use crate::db::{
    AgentQueueItem, CatalogItem, Database, InspectView, LibraryEntry, SeedRule, TransferRecord,
};
use crate::error::Result;
use crate::theme::ThemePalette;
use ratatui::crossterm::event::{self, Event, KeyCode, KeyEventKind, KeyModifiers};
use ratatui::crossterm::execute;
use ratatui::crossterm::terminal::{
    EnterAlternateScreen, LeaveAlternateScreen, disable_raw_mode, enable_raw_mode,
};
use ratatui::layout::{Alignment, Constraint, Direction, Layout, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, BorderType, Borders, Cell, Clear, Paragraph, Row, Table, TableState, Wrap};
use ratatui::{Frame, Terminal};
use std::io;
use std::time::Duration;

/// Scrollable list panes that arrow / vim keys can navigate.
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

    pub fn label(self) -> &'static str {
        match self {
            Pane::Drops => "Drops",
            Pane::Inspect => "Inspect",
            Pane::Swarm => "Swarm",
            Pane::Queue => "Agent Queue",
            Pane::Library => "Library",
        }
    }

    fn next(self) -> Pane {
        let i = Pane::ALL.iter().position(|p| *p == self).unwrap_or(0);
        Pane::ALL[(i + 1) % Pane::ALL.len()]
    }

    fn prev(self) -> Pane {
        let i = Pane::ALL.iter().position(|p| *p == self).unwrap_or(0);
        Pane::ALL[(i + Pane::ALL.len() - 1) % Pane::ALL.len()]
    }
}

/// Rows jumped by PageUp / PageDown.
pub const PAGE_STEP: usize = 10;

pub struct TuiState {
    /// None = locked multi-pane dashboard default; Some(0..=3) = full-screen tab zoom.
    pub zoomed_tab: Option<usize>,
    pub scope_filter: String,   // "all" | "model" | "dataset" | "tool"
    pub vetting_filter: String, // "all" | "vetted" | "unvetted"
    pub search_mode: bool,
    pub search_query: String,
    /// Drops rows matching the current scope + vetting filters, ignoring the search query (the "M" in "N / M matches").
    pub drops_total: usize,
    pub selected_drop: usize,
    pub selected_transfer: usize,
    pub selected_queue: usize,
    pub selected_inspect: usize,
    pub selected_library: usize,
    /// Pane that Up/Down/j/k/PgUp/PgDn/Home/End act on in the multi-pane dashboard (Tab / Shift+Tab).
    pub focused_pane: Pane,
    /// Persistent viewport states (kept across frames so ratatui can keep the selection in view).
    pub drops_state: TableState,
    pub inspect_state: TableState,
    pub swarm_state: TableState,
    pub queue_state: TableState,
    pub library_state: TableState,
    pub quarantine_expanded: bool,
    pub drops: Vec<CatalogItem>,
    /// Parallel to drops: "Matched in: ..." explanation for rows that matched the search
    /// only in a secondary field (tags, summary, category, family, variant); None otherwise.
    pub drop_match_reasons: Vec<Option<String>>,
    pub inspected: Option<InspectView>,
    pub transfers: Vec<TransferRecord>,
    pub seed_rules: Vec<SeedRule>,
    pub queue: Vec<AgentQueueItem>,
    pub library: Vec<LibraryEntry>,
    pub vetting_enabled: bool,
    pub give_back_enabled: bool,
    pub status_msg: String,
    pub palette: ThemePalette,
}

impl TuiState {
    pub fn load(cfg: &OmogConfig, db: &Database) -> Result<Self> {
        let palette = ThemePalette::load_for_mode(&cfg.default_theme_mode, &cfg.omarchy_theme_dir);
        let mut st = Self {
            zoomed_tab: None,
            scope_filter: "all".into(),
            vetting_filter: crate::db::DEFAULT_VETTING_FILTER.into(),
            search_mode: false,
            search_query: String::new(),
            drops_total: 0,
            selected_drop: 0,
            selected_transfer: 0,
            selected_queue: 0,
            selected_inspect: 0,
            selected_library: 0,
            focused_pane: Pane::Drops,
            drops_state: TableState::default(),
            inspect_state: TableState::default(),
            swarm_state: TableState::default(),
            queue_state: TableState::default(),
            library_state: TableState::default(),
            quarantine_expanded: false,
            drops: vec![],
            drop_match_reasons: vec![],
            inspected: None,
            transfers: vec![],
            seed_rules: vec![],
            queue: vec![],
            library: vec![],
            vetting_enabled: cfg.vetting_enabled,
            give_back_enabled: cfg.give_back_enabled,
            status_msg: "0 dash · 1-4 tabs · Tab pane · / search · f scope · v vet-filter · ↑↓/jk move · PgUp/PgDn · Home/End · Space quarantine · y/n queue · s give-back · q quit".into(),
            palette,
        };
        st.refresh(db)?;
        Ok(st)
    }

    pub fn refresh(&mut self, db: &Database) -> Result<()> {
        let q = if self.search_query.trim().is_empty() {
            None
        } else {
            Some(self.search_query.as_str())
        };
        let prev_drop_id = self.drops.get(self.selected_drop).map(|d| d.id.clone());
        // Same shared search + relevance ranking as the Web UI /v1/drops endpoint.
        let hits = db.search_catalog_filtered(
            Some(&self.scope_filter),
            q,
            Some(&self.vetting_filter),
        )?;
        self.drop_match_reasons = hits.iter().map(|h| h.match_reason.clone()).collect();
        self.drops = hits.into_iter().map(|h| h.item).collect();
        self.drops_total = if q.is_some() {
            db.list_catalog_filtered(Some(&self.scope_filter), None, Some(&self.vetting_filter))?
                .len()
        } else {
            self.drops.len()
        };
        if self.selected_drop >= self.drops.len() {
            self.selected_drop = self.drops.len().saturating_sub(1);
        }
        let new_drop_id = self.drops.get(self.selected_drop).map(|d| d.id.clone());
        if prev_drop_id != new_drop_id {
            // Different item under the cursor: its quant matrix starts at the top.
            self.selected_inspect = 0;
            *self.inspect_state.offset_mut() = 0;
        }
        self.inspected = self
            .drops
            .get(self.selected_drop)
            .and_then(|item| db.inspect_item(&item.id).ok());
        self.transfers = db.list_transfers_filtered(Some(&self.vetting_filter))?;
        if self.selected_transfer >= self.transfers.len() {
            self.selected_transfer = self.transfers.len().saturating_sub(1);
        }
        self.seed_rules = db.list_seed_rules()?;
        if let Some(gb) = self.seed_rules.iter().find(|r| r.id == "give-back-endangered") {
            self.give_back_enabled = gb.enabled;
        }
        self.queue = db.list_queue()?;
        if self.selected_queue >= self.queue.len() {
            self.selected_queue = self.queue.len().saturating_sub(1);
        }
        self.library = db.list_library_filtered(
            Some(&self.scope_filter),
            Some(&self.vetting_filter),
        )?;
        self.clamp_selections();
        Ok(())
    }

    /// Number of rows in a pane's scrollable list.
    pub fn pane_len(&self, pane: Pane) -> usize {
        match pane {
            Pane::Drops => self.drops.len(),
            Pane::Inspect => self.inspected.as_ref().map(|v| v.variants.len()).unwrap_or(0),
            Pane::Swarm => self.transfers.len(),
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

    pub fn pane_table_state(&self, pane: Pane) -> &TableState {
        match pane {
            Pane::Drops => &self.drops_state,
            Pane::Inspect => &self.inspect_state,
            Pane::Swarm => &self.swarm_state,
            Pane::Queue => &self.queue_state,
            Pane::Library => &self.library_state,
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

    /// Pane that navigation keys act on: the zoomed tab when zoomed, else the focused dashboard pane.
    pub fn active_pane(&self) -> Pane {
        match self.zoomed_tab {
            Some(0) => Pane::Drops,
            Some(1) => Pane::Inspect,
            Some(2) => Pane::Swarm,
            Some(3) => {
                if self.focused_pane == Pane::Library {
                    Pane::Library
                } else {
                    Pane::Queue
                }
            }
            _ => self.focused_pane,
        }
    }

    fn is_pane_active(&self, pane: Pane) -> bool {
        self.active_pane() == pane
    }

    /// Clamp every pane's selection into range and keep its persistent TableState in sync.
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
    }

    fn reset_pane(&mut self, pane: Pane) {
        *self.pane_selected_mut(pane) = 0;
        let ts = self.pane_table_state_mut(pane);
        ts.select(Some(0));
        *ts.offset_mut() = 0;
    }

    /// Scope / vetting filter / search changed: jump filtered lists back to the top.
    pub fn reset_filtered_panes(&mut self) {
        for pane in Pane::ALL {
            self.reset_pane(pane);
        }
    }

    fn set_active_selection(
        &mut self,
        db: &Database,
        target: impl Fn(usize, usize) -> usize,
    ) -> Result<()> {
        let pane = self.active_pane();
        let len = self.pane_len(pane);
        if len == 0 {
            self.clamp_selections();
            return Ok(());
        }
        let cur = self.pane_selected(pane).min(len - 1);
        let new = target(cur, len).min(len - 1);
        *self.pane_selected_mut(pane) = new;
        if pane == Pane::Drops {
            self.refresh(db)?;
        } else {
            self.clamp_selections();
        }
        Ok(())
    }

    pub fn move_down(&mut self, db: &Database) -> Result<()> {
        self.set_active_selection(db, |cur, len| (cur + 1).min(len - 1))
    }
    pub fn move_up(&mut self, db: &Database) -> Result<()> {
        self.set_active_selection(db, |cur, _| cur.saturating_sub(1))
    }
    pub fn page_down(&mut self, db: &Database) -> Result<()> {
        self.set_active_selection(db, |cur, len| (cur + PAGE_STEP).min(len - 1))
    }
    pub fn page_up(&mut self, db: &Database) -> Result<()> {
        self.set_active_selection(db, |cur, _| cur.saturating_sub(PAGE_STEP))
    }
    pub fn move_home(&mut self, db: &Database) -> Result<()> {
        self.set_active_selection(db, |_, _| 0)
    }
    pub fn move_end(&mut self, db: &Database) -> Result<()> {
        self.set_active_selection(db, |_, len| len - 1)
    }

    /// Tab / Shift+Tab: cycle the focused pane (dashboard: all five; zoom 4: Queue <-> Library).
    pub fn cycle_focus(&mut self, backwards: bool) {
        match self.zoomed_tab {
            None => {
                self.focused_pane = if backwards {
                    self.focused_pane.prev()
                } else {
                    self.focused_pane.next()
                };
            }
            Some(3) => {
                self.focused_pane = if self.focused_pane == Pane::Library {
                    Pane::Queue
                } else {
                    Pane::Library
                };
            }
            _ => {}
        }
    }

    pub fn cycle_scope(&mut self) {
        self.scope_filter = match self.scope_filter.as_str() {
            "all" => "model",
            "model" => "dataset",
            "dataset" => "tool",
            _ => "all",
        }
        .to_string();
    }

    pub fn cycle_vetting_filter(&mut self) {
        self.vetting_filter = match self.vetting_filter.as_str() {
            "all" => "vetted",
            "vetted" => "unvetted",
            _ => "all",
        }
        .to_string();
    }

    /// True while a non-empty search query is filtering the Drops list (typing or kept with Enter).
    pub fn search_filter_active(&self) -> bool {
        !self.search_query.trim().is_empty()
    }

    /// True while the search strip (search bar or kept-filter pill) should be drawn.
    pub fn search_strip_visible(&self) -> bool {
        self.search_mode || self.search_filter_active()
    }

    /// "N / M matches" for the current search.
    pub fn search_match_label(&self) -> String {
        format!("{} / {} matches", self.drops.len(), self.drops_total)
    }

    /// `/`: enter live search mode and bring the Drops pane in front of the user.
    pub fn begin_search(&mut self) {
        self.search_mode = true;
        // Zoomed on Inspect (2), Swarm (3) or Library & Queue (4): Drops is not on screen,
        // so drop back to the multi-pane dashboard where Drops is visible.
        if matches!(self.zoomed_tab, Some(1..=3)) {
            self.zoomed_tab = None;
        }
        self.focused_pane = Pane::Drops;
    }

    /// Query text changed while typing: re-filter, jump Drops back to row 0, and sync Inspect.
    fn search_query_changed(&mut self, db: &Database) -> Result<()> {
        self.reset_pane(Pane::Drops);
        self.reset_pane(Pane::Inspect);
        self.refresh(db)
    }

    /// Esc: leave search mode, clear the query, and restore the full Drops list.
    pub fn clear_search(&mut self, db: &Database) -> Result<()> {
        self.search_mode = false;
        let had_query = !self.search_query.is_empty();
        self.search_query.clear();
        if had_query {
            self.reset_pane(Pane::Drops);
            self.reset_pane(Pane::Inspect);
        }
        self.refresh(db)
    }
}

/// Handle one key press. Returns `false` when the user asked to quit.
/// Split out of the event loop so key handling can be tested deterministically.
pub fn handle_key(
    st: &mut TuiState,
    db: &Database,
    code: KeyCode,
    modifiers: KeyModifiers,
) -> Result<bool> {
    if st.search_mode {
        match code {
            KeyCode::Esc => st.clear_search(db)?,
            KeyCode::Enter => {
                // Keep the filter; the kept-filter pill stays visible in normal navigation.
                st.search_mode = false;
                st.refresh(db)?;
            }
            KeyCode::Backspace => {
                st.search_query.pop();
                st.search_query_changed(db)?;
            }
            KeyCode::Char('u') if modifiers.contains(KeyModifiers::CONTROL) => {
                st.search_query.clear();
                st.search_query_changed(db)?;
            }
            KeyCode::Char(c) if !modifiers.contains(KeyModifiers::CONTROL) => {
                st.search_query.push(c);
                st.search_query_changed(db)?;
            }
            _ => {}
        }
        return Ok(true);
    }
    match code {
        KeyCode::Char('q') => return Ok(false),
        KeyCode::Char('0') => st.zoomed_tab = None,
        KeyCode::Char('1') => st.zoomed_tab = if st.zoomed_tab == Some(0) { None } else { Some(0) },
        KeyCode::Char('2') => st.zoomed_tab = if st.zoomed_tab == Some(1) { None } else { Some(1) },
        KeyCode::Char('3') => st.zoomed_tab = if st.zoomed_tab == Some(2) { None } else { Some(2) },
        KeyCode::Char('4') => st.zoomed_tab = if st.zoomed_tab == Some(3) { None } else { Some(3) },
        KeyCode::Char('/') => st.begin_search(),
        KeyCode::Esc if st.search_filter_active() => st.clear_search(db)?,
        KeyCode::Char('f') => {
            st.cycle_scope();
            st.reset_filtered_panes();
            st.refresh(db)?;
        }
        KeyCode::Char('v') => {
            st.cycle_vetting_filter();
            st.reset_filtered_panes();
            st.refresh(db)?;
        }
        KeyCode::Tab => st.cycle_focus(false),
        KeyCode::BackTab => st.cycle_focus(true),
        KeyCode::Char('j') | KeyCode::Down => st.move_down(db)?,
        KeyCode::Char('k') | KeyCode::Up => st.move_up(db)?,
        KeyCode::PageDown => st.page_down(db)?,
        KeyCode::PageUp => st.page_up(db)?,
        KeyCode::Home => st.move_home(db)?,
        KeyCode::End => st.move_end(db)?,
        KeyCode::Char(' ') | KeyCode::Enter => {
            st.quarantine_expanded = !st.quarantine_expanded;
        }
        KeyCode::Char('s') => {
            st.give_back_enabled = !st.give_back_enabled;
            let _ = db.upsert_seed_rule(&SeedRule {
                id: "give-back-endangered".into(),
                name: "Give-Back Endangered Swarms (<5 seeds)".into(),
                rare_seed_threshold: 5,
                max_ratio: 3.0,
                nvme_quota_gb: 500,
                enabled: st.give_back_enabled,
            });
            st.status_msg = format!(
                "Give-Back Seeding set to {}",
                if st.give_back_enabled { "ON" } else { "OFF" }
            );
        }
        KeyCode::Char('y') => {
            if let Some(q) = st.queue.get(st.selected_queue)
                && !q.terms_gated
            {
                let _ = db.set_queue_status(&q.req_id, "approved");
                st.refresh(db)?;
            }
        }
        KeyCode::Char('n') => {
            if let Some(q) = st.queue.get(st.selected_queue) {
                let _ = db.set_queue_status(&q.req_id, "rejected");
                st.refresh(db)?;
            }
        }
        _ => {}
    }
    Ok(true)
}

pub fn draw_dashboard(f: &mut Frame, st: &mut TuiState) {
    let accent = ThemePalette::color_rgb(&st.palette.accent);
    let fg = ThemePalette::color_rgb(&st.palette.foreground);
    let warn = ThemePalette::color_rgb(&st.palette.yellow);
    let danger = ThemePalette::color_rgb(&st.palette.red);
    let ok = ThemePalette::color_rgb(&st.palette.green);

    let outer = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(3),
            Constraint::Length(if st.search_strip_visible() { 3 } else { 0 }),
            Constraint::Min(10),
            Constraint::Length(2),
        ])
        .split(f.area());
    let (strip_area, body_area, footer_area) = (outer[1], outer[2], outer[3]);

    let mode_label = match st.zoomed_tab {
        None => "MULTI-PANE DASHBOARD",
        Some(0) => "1 DROPS (ZOOM)",
        Some(1) => "2 INSPECT (ZOOM)",
        Some(2) => "3 SWARM (ZOOM)",
        _ => "4 LIBRARY & QUEUE (ZOOM)",
    };
    let vet_badge = if st.vetting_enabled {
        Span::styled(" [■ Vetting ON] ", Style::default().fg(ok).add_modifier(Modifier::BOLD))
    } else {
        Span::styled(" [⚠ Vetting OFF · UNVETTED] ", Style::default().fg(warn).add_modifier(Modifier::BOLD))
    };
    let header = Paragraph::new(Line::from(vec![
        Span::styled(" OMOG ", Style::default().fg(accent).add_modifier(Modifier::BOLD)),
        Span::raw(format!(" {mode_label} | scope:{} | filter:{} ", st.scope_filter, st.vetting_filter)),
        vet_badge,
    ]))
    .block(Block::default().borders(Borders::ALL).border_style(Style::default().fg(accent)));
    f.render_widget(header, outer[0]);

    if st.search_strip_visible() {
        render_search_strip(f, strip_area, st);
    }

    match st.zoomed_tab {
        None => {
            let cols = Layout::default()
                .direction(Direction::Horizontal)
                .constraints([Constraint::Percentage(52), Constraint::Percentage(48)])
                .split(body_area);
            let left = Layout::default()
                .direction(Direction::Vertical)
                .constraints([Constraint::Percentage(56), Constraint::Percentage(44)])
                .split(cols[0]);
            // Right column: Inspect, Agent Queue, Library, Storage/Quarantine.
            // Storage only needs ~6 rows, so cap it and give spare height to the lists.
            let right = Layout::default()
                .direction(Direction::Vertical)
                .constraints([
                    Constraint::Fill(4),
                    Constraint::Fill(3),
                    Constraint::Fill(3),
                    Constraint::Max(7),
                ])
                .split(cols[1]);

            render_drops_pane(f, left[0], st, accent, fg, warn);
            render_swarm_pane(f, left[1], st, accent, fg, danger, warn);
            render_inspect_pane(f, right[0], st, accent, fg, warn);
            render_queue_pane(f, right[1], st, accent, fg, warn);
            render_library_pane(f, right[2], st, accent, fg, warn);
            render_storage_and_quarantine_pane(f, right[3], st, accent, ok, warn, danger);
        }
        Some(0) => render_drops_pane(f, body_area, st, accent, fg, warn),
        Some(1) => render_inspect_pane(f, body_area, st, accent, fg, warn),
        Some(2) => render_swarm_pane(f, body_area, st, accent, fg, danger, warn),
        _ => {
            let cols = Layout::default()
                .direction(Direction::Horizontal)
                .constraints([Constraint::Percentage(50), Constraint::Percentage(50)])
                .split(body_area);
            render_queue_pane(f, cols[0], st, accent, fg, warn);
            render_library_pane(f, cols[1], st, accent, fg, warn);
        }
    }

    let footer = Paragraph::new(Line::from(Span::styled(
        &st.status_msg,
        Style::default().fg(fg),
    )))
    .wrap(Wrap { trim: true });
    f.render_widget(footer, footer_area);
}

/// High-contrast strip directly under the header: live search bar while typing,
/// or the kept-filter pill after Enter. Inverted accent colours so it cannot be missed.
fn render_search_strip(f: &mut Frame, area: Rect, st: &TuiState) {
    let accent = ThemePalette::color_rgb(&st.palette.accent);
    let bg = ThemePalette::color_rgb(&st.palette.background);
    let yellow = ThemePalette::color_rgb(&st.palette.yellow);
    let inverted = Style::default().fg(bg).bg(accent).add_modifier(Modifier::BOLD);
    let count_style = if st.search_filter_active() && st.drops.is_empty() {
        Style::default().fg(bg).bg(yellow).add_modifier(Modifier::BOLD)
    } else {
        inverted
    };
    let q = st.search_query.trim();
    let line = if st.search_mode {
        Line::from(vec![
            Span::styled(format!(" / Search: {}█ ", st.search_query), inverted),
            Span::styled(format!("  [ {} ]  ", st.search_match_label()), count_style),
            Span::styled("  Enter: keep · Esc: clear · Ctrl+U: clear text ", inverted),
        ])
    } else {
        Line::from(vec![
            Span::styled(format!(" ★ filter: \"{q}\" "), inverted),
            Span::styled(format!("  · {} · ", st.search_match_label()), count_style),
            Span::styled("  Esc: clear filter · /: edit search ", inverted),
        ])
    };
    let title = if st.search_mode { " SEARCH " } else { " FILTER ACTIVE " };
    let para = Paragraph::new(line).style(inverted).block(
        Block::default()
            .title(Span::styled(title, Style::default().fg(accent).add_modifier(Modifier::BOLD)))
            .borders(Borders::ALL)
            .border_type(BorderType::Thick)
            .border_style(Style::default().fg(accent).add_modifier(Modifier::BOLD)),
    );
    f.render_widget(para, area);
}

/// Border + title styling: the active pane gets a bold accent border and a "▶" marker.
fn pane_block(
    st: &TuiState,
    pane: Pane,
    title: String,
    accent: ratatui::style::Color,
    fg: ratatui::style::Color,
) -> Block<'static> {
    let active = st.is_pane_active(pane);
    let (marker, style) = if active {
        ("▶ ", Style::default().fg(accent).add_modifier(Modifier::BOLD))
    } else {
        ("  ", Style::default().fg(fg))
    };
    Block::default()
        .title(Span::styled(format!("{marker}{title} "), style))
        .borders(Borders::ALL)
        .border_style(style)
}

fn highlight_style(accent: ratatui::style::Color, active: bool) -> Style {
    if active {
        Style::default()
            .fg(accent)
            .add_modifier(Modifier::BOLD | Modifier::REVERSED)
    } else {
        Style::default().add_modifier(Modifier::BOLD | Modifier::UNDERLINED)
    }
}

/// Render a table statefully with the pane's persistent TableState.
#[allow(clippy::too_many_arguments)]
fn render_pane_table(
    f: &mut Frame,
    area: Rect,
    st: &mut TuiState,
    pane: Pane,
    block: Block<'static>,
    header: Vec<&'static str>,
    widths: Vec<Constraint>,
    rows: Vec<Row<'static>>,
    accent: ratatui::style::Color,
) {
    let active = st.is_pane_active(pane);
    let table = Table::new(rows, widths)
        .header(Row::new(header).style(Style::default().add_modifier(Modifier::BOLD)))
        .block(block)
        .row_highlight_style(highlight_style(accent, active))
        .highlight_symbol(if active { "▸ " } else { "· " });
    f.render_stateful_widget(table, area, st.pane_table_state_mut(pane));
}

fn render_drops_pane(
    f: &mut Frame,
    area: Rect,
    st: &mut TuiState,
    accent: ratatui::style::Color,
    fg: ratatui::style::Color,
    warn: ratatui::style::Color,
) {
    let rows: Vec<Row<'static>> = st
        .drops
        .iter()
        .map(|item| {
            let style = if item.vetting_status == "unvetted" {
                Style::default().fg(warn)
            } else {
                Style::default().fg(fg)
            };
            Row::new(vec![
                Cell::from(format!("{}/{}", item.org, item.name)),
                Cell::from(item.item_type.clone()),
                Cell::from(item.version.clone()),
                Cell::from(item.vetting_status.clone()),
            ])
            .style(style)
        })
        .collect();
    let filtering = st.search_filter_active();
    let title = if filtering {
        format!("1 Drops ({} · search \"{}\")", st.search_match_label(), st.search_query.trim())
    } else {
        format!("1 Drops ({})", st.drops.len())
    };
    let block = pane_block(st, Pane::Drops, title, accent, fg);
    if filtering && st.drops.is_empty() {
        // Clear, centered, high-contrast empty state.
        let inner = block.inner(area);
        f.render_widget(block, area);
        st.drops_state.select(None);
        *st.drops_state.offset_mut() = 0;
        let msg = format!("No matches for \"{}\" — press Esc to clear", st.search_query.trim());
        let hint = "Backspace: edit search · Ctrl+U: clear text";
        let lines = vec![
            Line::from(Span::styled(
                format!(" {msg} "),
                Style::default().fg(warn).add_modifier(Modifier::BOLD | Modifier::REVERSED),
            )),
            Line::from(Span::styled(hint, Style::default().fg(fg).add_modifier(Modifier::BOLD))),
        ];
        let h = 2.min(inner.height);
        let y = inner.y + inner.height.saturating_sub(h) / 2;
        let mid = Rect { x: inner.x, y, width: inner.width, height: h };
        f.render_widget(Paragraph::new(lines).alignment(Alignment::Center), mid);
        return;
    }
    render_pane_table(
        f,
        area,
        st,
        Pane::Drops,
        block,
        vec!["Item", "Type", "Version", "Vetting"],
        vec![
            Constraint::Percentage(46),
            Constraint::Percentage(16),
            Constraint::Percentage(18),
            Constraint::Percentage(20),
        ],
        rows,
        accent,
    );
}

fn render_swarm_pane(
    f: &mut Frame,
    area: Rect,
    st: &mut TuiState,
    accent: ratatui::style::Color,
    fg: ratatui::style::Color,
    danger: ratatui::style::Color,
    warn: ratatui::style::Color,
) {
    let rows: Vec<Row<'static>> = st
        .transfers
        .iter()
        .map(|t| {
            let style = if t.stage == "quarantined" {
                Style::default().fg(danger)
            } else if t.vetting_status == "unvetted" {
                Style::default().fg(warn)
            } else {
                Style::default().fg(fg)
            };
            let qflag = if t.quarantine_report.is_some() { " [Space: why?]" } else { "" };
            Row::new(vec![
                Cell::from(format!("{}{qflag}", t.id)),
                Cell::from(t.stage.clone()),
                Cell::from(t.vetting_status.clone()),
                Cell::from(format!("{:.2}", t.ratio)),
            ])
            .style(style)
        })
        .collect();
    let block = pane_block(st, Pane::Swarm, format!("3 Swarm ({})", st.transfers.len()), accent, fg);
    render_pane_table(
        f,
        area,
        st,
        Pane::Swarm,
        block,
        vec!["Transfer", "Stage", "Vetting", "Ratio"],
        vec![
            Constraint::Percentage(44),
            Constraint::Percentage(20),
            Constraint::Percentage(20),
            Constraint::Percentage(16),
        ],
        rows,
        accent,
    );
}

fn render_inspect_pane(
    f: &mut Frame,
    area: Rect,
    st: &mut TuiState,
    accent: ratatui::style::Color,
    fg: ratatui::style::Color,
    warn: ratatui::style::Color,
) {
    let n = st.pane_len(Pane::Inspect);
    let block = pane_block(
        st,
        Pane::Inspect,
        format!("2 Inspect · Quant Matrix ({n})"),
        accent,
        fg,
    );
    let inner = block.inner(area);
    f.render_widget(block, area);
    let parts = Layout::default()
        .direction(Direction::Vertical)
        .constraints([Constraint::Length(2), Constraint::Min(1)])
        .split(inner);

    let mut lines = Vec::new();
    if let Some(ref view) = st.inspected {
        lines.push(Line::from(Span::styled(
            format!("{} / {} ({})", view.item.org, view.item.name, view.item.version),
            Style::default().fg(accent).add_modifier(Modifier::BOLD),
        )));
        let reason = st
            .drop_match_reasons
            .get(st.selected_drop)
            .and_then(|r| r.as_deref())
            .filter(|_| {
                st.drops
                    .get(st.selected_drop)
                    .is_some_and(|d| d.id == view.item.id)
            });
        if let Some(reason) = reason {
            lines.push(Line::from(vec![
                Span::styled(
                    format!(" {reason} "),
                    Style::default()
                        .fg(warn)
                        .add_modifier(Modifier::BOLD | Modifier::REVERSED),
                ),
                Span::raw(format!(
                    "  Type: {} | Category: {} | Vetting: {}",
                    view.item.item_type, view.item.category, view.item.vetting_status
                )),
            ]));
        } else {
            lines.push(Line::from(format!(
                "Type: {} | Category: {} | Trust: {} | Vetting: {}",
                view.item.item_type, view.item.category, view.item.trust_source, view.item.vetting_status
            )));
        }
    } else {
        lines.push(Line::from("No item selected."));
    }
    f.render_widget(Paragraph::new(lines), parts[0]);

    let rows: Vec<Row<'static>> = st
        .inspected
        .as_ref()
        .map(|view| {
            view.variants
                .iter()
                .map(|v| {
                    let flags = format!(
                        "{}{}{}",
                        if v.terms_gated { " [terms_gated]" } else { "" },
                        if v.has_pickle { " [pickle-warning]" } else { "" },
                        if v.magnet_v2_only { " [v2-only]" } else { "" }
                    );
                    let style = if v.has_pickle || v.terms_gated {
                        Style::default().fg(warn)
                    } else {
                        Style::default().fg(fg)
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
    let active = st.is_pane_active(Pane::Inspect);
    let table = Table::new(
        rows,
        [
            Constraint::Percentage(34),
            Constraint::Percentage(18),
            Constraint::Percentage(20),
            Constraint::Percentage(28),
        ],
    )
    .header(
        Row::new(vec!["Quant", "VRAM", "Seeds/Leech", "Flags"])
            .style(Style::default().add_modifier(Modifier::BOLD)),
    )
    .row_highlight_style(highlight_style(accent, active))
    .highlight_symbol(if active { "▸ " } else { "· " });
    f.render_stateful_widget(table, parts[1], &mut st.inspect_state);
}

fn render_queue_pane(
    f: &mut Frame,
    area: Rect,
    st: &mut TuiState,
    accent: ratatui::style::Color,
    fg: ratatui::style::Color,
    warn: ratatui::style::Color,
) {
    let rows: Vec<Row<'static>> = st
        .queue
        .iter()
        .map(|q| {
            let style = if q.terms_gated {
                Style::default().fg(warn)
            } else {
                Style::default().fg(fg)
            };
            Row::new(vec![
                Cell::from(q.status.clone()),
                Cell::from(q.agent_id.clone()),
                Cell::from(q.variant_id.clone()),
                Cell::from(q.peer_health.clone()),
            ])
            .style(style)
        })
        .collect();
    let block = pane_block(
        st,
        Pane::Queue,
        format!("4 Agent Queue ({})", st.queue.len()),
        accent,
        fg,
    );
    render_pane_table(
        f,
        area,
        st,
        Pane::Queue,
        block,
        vec!["Status", "Agent", "Variant", "Peers"],
        vec![
            Constraint::Percentage(22),
            Constraint::Percentage(26),
            Constraint::Percentage(32),
            Constraint::Percentage(20),
        ],
        rows,
        accent,
    );
}

fn render_library_pane(
    f: &mut Frame,
    area: Rect,
    st: &mut TuiState,
    accent: ratatui::style::Color,
    fg: ratatui::style::Color,
    warn: ratatui::style::Color,
) {
    let rows: Vec<Row<'static>> = st
        .library
        .iter()
        .map(|e| {
            let style = if e.vetting_status == "unvetted" || e.vetting_status == "quarantined" {
                Style::default().fg(warn)
            } else {
                Style::default().fg(fg)
            };
            Row::new(vec![
                Cell::from(e.id.clone()),
                Cell::from(e.item_type.clone()),
                Cell::from(e.vetting_status.clone()),
                Cell::from(if e.seeding_active { "seeding" } else { "" }.to_string()),
            ])
            .style(style)
        })
        .collect();
    let block = pane_block(
        st,
        Pane::Library,
        format!("Library ({})", st.library.len()),
        accent,
        fg,
    );
    render_pane_table(
        f,
        area,
        st,
        Pane::Library,
        block,
        vec!["Entry", "Type", "Vetting", "Seed"],
        vec![
            Constraint::Percentage(44),
            Constraint::Percentage(18),
            Constraint::Percentage(22),
            Constraint::Percentage(16),
        ],
        rows,
        accent,
    );
}

fn render_storage_and_quarantine_pane(
    f: &mut Frame,
    area: Rect,
    st: &TuiState,
    accent: ratatui::style::Color,
    ok: ratatui::style::Color,
    warn: ratatui::style::Color,
    danger: ratatui::style::Color,
) {
    let mut lines = vec![
        Line::from(Span::styled(
            if st.vetting_enabled {
                "Scan gate   ■ ON (default) — malicious-code & header vetting active"
            } else {
                "Scan gate   ⚠ OFF — promoted/seeded items auto-tagged UNVETTED"
            },
            Style::default().fg(if st.vetting_enabled { ok } else { warn }),
        )),
        Line::from(format!(
            "Give-back   {} · opt-in · caps 3.0 ratio · 500 GB",
            if st.give_back_enabled { "ON" } else { "OFF" }
        )),
    ];

    if let Some(tx) = st.transfers.get(st.selected_transfer)
        && let Some(ref qr) = tx.quarantine_report
    {
        if st.quarantine_expanded {
            lines.push(Line::from(Span::styled(
                format!("▾ Quarantined: {} ({})", qr.failing_file, qr.check_name),
                Style::default().fg(danger).add_modifier(Modifier::BOLD),
            )));
            lines.push(Line::from(format!("  Reason: {}", qr.reason)));
            lines.push(Line::from("  Next: inspect report, keep quarantined, or delete via CLI/Web."));
        } else {
            lines.push(Line::from(Span::styled(
                format!("▸ Quarantined ({}) — press Space for why", qr.failing_file),
                Style::default().fg(danger),
            )));
        }
    }

    let para = Paragraph::new(lines).wrap(Wrap { trim: true }).block(
        Block::default()
            .title(" Storage, Safety Gate & Quarantine ")
            .borders(Borders::ALL)
            .border_style(Style::default().fg(accent)),
    );
    f.render_widget(para, area);
}

pub fn run_tui(cfg: &OmogConfig, db: &Database) -> Result<()> {
    let mut st = TuiState::load(cfg, db)?;
    enable_raw_mode()?;
    let mut stdout = io::stdout();
    execute!(stdout, EnterAlternateScreen)?;
    let backend = ratatui::backend::CrosstermBackend::new(stdout);
    let mut terminal = Terminal::new(backend)?;

    let res = (|| -> Result<()> {
        loop {
            terminal.draw(|f| draw_dashboard(f, &mut st))?;
            if event::poll(Duration::from_millis(200))?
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

/// Interactive 4-Step First-Run Setup Wizard in ratatui (`omog setup` / `omog init`).
/// Includes multi-step confirmation overlay requiring typed "DISABLE VETTING" if user tries to turn vetting OFF.
pub fn run_setup_wizard_tui(cfg: &mut OmogConfig, db: &Database) -> Result<bool> {
    let palette = ThemePalette::load_for_mode(&cfg.default_theme_mode, &cfg.omarchy_theme_dir);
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
            // Descending release timestamps keep insertion order stable (ORDER BY release_ts DESC).
            release_ts: format!("2026-01-01T00:00:{:02}Z", 59 - i),
            min_vram_gb: 1.0,
            vetting_status: "vetted".into(),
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
            quarantine_report: None,
        }
    }

    /// In-memory DB with N rows in every pane (no network, no downloads).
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

    fn draw(term: &mut Terminal<TestBackend>, st: &mut TuiState) -> String {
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

    fn small_terminal() -> Terminal<TestBackend> {
        Terminal::new(TestBackend::new(80, 14)).unwrap()
    }

    /// Text shown in the pane for the row at display index i.
    fn needle(st: &TuiState, pane: Pane, i: usize) -> String {
        match pane {
            Pane::Drops => format!("org/{}", st.drops[i].name),
            Pane::Inspect => {
                let v = &st.inspected.as_ref().unwrap().variants[i];
                v.quant_label.clone().unwrap_or_else(|| v.id.clone())
            }
            Pane::Swarm => st.transfers[i].id.clone(),
            Pane::Queue => st.queue[i].variant_id.clone(),
            Pane::Library => st.library[i].id.clone(),
        }
    }

    /// (pane, zoomed tab)
    const PANES: [(Pane, usize); 5] = [
        (Pane::Drops, 0),
        (Pane::Inspect, 1),
        (Pane::Swarm, 2),
        (Pane::Queue, 3),
        (Pane::Library, 3),
    ];

    /// Dashboard panes are short, so use a normal-height terminal there; zoomed tabs use 80x14.
    fn terminal_for(zoom: Option<usize>) -> Terminal<TestBackend> {
        match zoom {
            None => Terminal::new(TestBackend::new(120, 40)).unwrap(),
            Some(_) => small_terminal(),
        }
    }

    fn focus(st: &mut TuiState, pane: Pane, zoom: Option<usize>) {
        st.zoomed_tab = zoom;
        st.focused_pane = pane;
    }

    #[test]
    fn seeded_lists_have_expected_lengths_and_order() {
        let db = seeded_db(N);
        let st = loaded(&db);
        for pane in Pane::ALL {
            assert_eq!(st.pane_len(pane), N, "{pane:?}");
        }
        assert_eq!(st.drops[0].name, "model-00");
    }

    #[test]
    fn arrow_down_past_viewport_scrolls_every_pane_in_dashboard_and_zoom() {
        let db = seeded_db(N);
        for (pane, zoom_tab) in PANES {
            for zoom in [None, Some(zoom_tab)] {
                let mut st = loaded(&db);
                focus(&mut st, pane, zoom);
                let mut term = terminal_for(zoom);
                let first = needle(&st, pane, 0);
                let last = needle(&st, pane, N - 1);
                let screen = draw(&mut term, &mut st);
                assert!(screen.contains(&first), "{pane:?} {zoom:?}: first row visible initially\n{screen}");
                assert!(!screen.contains(&last), "{pane:?} {zoom:?}: last row should start off-screen\n{screen}");
                assert_eq!(st.pane_table_state(pane).offset(), 0);

                for _ in 0..(N - 1) {
                    st.move_down(&db).unwrap();
                }
                assert_eq!(st.pane_selected(pane), N - 1, "{pane:?} {zoom:?}");
                let screen = draw(&mut term, &mut st);
                assert!(
                    st.pane_table_state(pane).offset() > 0,
                    "{pane:?} {zoom:?}: viewport offset should advance\n{screen}"
                );
                assert!(
                    screen.contains(&last),
                    "{pane:?} {zoom:?}: selected last row must be visible\n{screen}"
                );
                assert_eq!(st.pane_table_state(pane).selected(), Some(N - 1));

                // Up one row keeps the selection visible; Home scrolls back to the top.
                st.move_up(&db).unwrap();
                let screen = draw(&mut term, &mut st);
                assert!(screen.contains(&needle(&st, pane, N - 2)), "{screen}");
                st.move_home(&db).unwrap();
                let screen = draw(&mut term, &mut st);
                assert_eq!(st.pane_table_state(pane).offset(), 0, "{pane:?} {zoom:?}\n{screen}");
                assert!(screen.contains(&first), "{pane:?} {zoom:?}: first row back in view\n{screen}");

                // Up from the middle also scrolls back up.
                st.move_end(&db).unwrap();
                draw(&mut term, &mut st);
                for _ in 0..N {
                    st.move_up(&db).unwrap();
                    draw(&mut term, &mut st);
                }
                assert_eq!(st.pane_table_state(pane).offset(), 0, "{pane:?} {zoom:?}");
            }
        }
    }

    #[test]
    fn stepping_down_one_row_at_a_time_keeps_selection_visible() {
        let db = seeded_db(N);
        for (pane, zoom_tab) in PANES {
            for zoom in [None, Some(zoom_tab)] {
                let mut st = loaded(&db);
                focus(&mut st, pane, zoom);
                let mut term = terminal_for(zoom);
                draw(&mut term, &mut st);
                for i in 1..N {
                    st.move_down(&db).unwrap();
                    let screen = draw(&mut term, &mut st);
                    assert!(
                        screen.contains(&needle(&st, pane, i)),
                        "{pane:?} {zoom:?}: row {i} scrolled out of view\n{screen}"
                    );
                }
                for i in (0..(N - 1)).rev() {
                    st.move_up(&db).unwrap();
                    let screen = draw(&mut term, &mut st);
                    assert!(
                        screen.contains(&needle(&st, pane, i)),
                        "{pane:?} {zoom:?}: row {i} scrolled out of view going up\n{screen}"
                    );
                }
                assert_eq!(st.pane_table_state(pane).offset(), 0);
            }
        }
    }

    #[test]
    fn page_and_home_end_keys_work_on_long_lists() {
        let db = seeded_db(N);
        let mut st = loaded(&db);
        let mut term = small_terminal();
        st.zoomed_tab = Some(0);
        st.page_down(&db).unwrap();
        assert_eq!(st.selected_drop, PAGE_STEP);
        st.page_down(&db).unwrap();
        assert_eq!(st.selected_drop, 2 * PAGE_STEP);
        st.page_down(&db).unwrap();
        assert_eq!(st.selected_drop, N - 1, "PageDown clamps at the end");
        let screen = draw(&mut term, &mut st);
        assert!(screen.contains("org/model-23"), "{screen}");
        assert!(st.drops_state.offset() > 0);
        st.page_up(&db).unwrap();
        assert_eq!(st.selected_drop, N - 1 - PAGE_STEP);
        st.move_end(&db).unwrap();
        assert_eq!(st.selected_drop, N - 1);
        st.move_home(&db).unwrap();
        assert_eq!(st.selected_drop, 0);
        let screen = draw(&mut term, &mut st);
        assert_eq!(st.drops_state.offset(), 0);
        assert!(screen.contains("org/model-00"), "{screen}");
    }

    #[test]
    fn navigation_never_panics_on_empty_or_short_lists() {
        for n in [0usize, 1, 3] {
            let db = seeded_db(n);
            for (pane, zoom_tab) in PANES {
                for zoom in [None, Some(zoom_tab)] {
                    let mut st = loaded(&db);
                    focus(&mut st, pane, zoom);
                    let mut term = terminal_for(zoom);
                    for _ in 0..3 {
                        st.move_down(&db).unwrap();
                        st.page_down(&db).unwrap();
                        st.move_end(&db).unwrap();
                        draw(&mut term, &mut st);
                        st.move_up(&db).unwrap();
                        st.page_up(&db).unwrap();
                        st.move_home(&db).unwrap();
                        draw(&mut term, &mut st);
                    }
                    let len = st.pane_len(pane);
                    assert!(st.pane_selected(pane) < len.max(1));
                    assert!(st.pane_table_state(pane).offset() < len.max(1));
                }
            }
        }
    }

    #[test]
    fn filter_change_resets_selection_and_offset_cleanly() {
        let db = seeded_db(N);
        let mut st = loaded(&db);
        // v2 default vetting filter is V (vetted); start from A (all) for this scenario.
        st.vetting_filter = "all".into();
        st.refresh(&db).unwrap();
        let mut term = small_terminal();
        st.zoomed_tab = Some(0);
        st.move_end(&db).unwrap();
        draw(&mut term, &mut st);
        assert!(st.drops_state.offset() > 0);
        st.cycle_vetting_filter(); // all -> vetted (same rows, but jump back to top)
        st.reset_filtered_panes();
        st.refresh(&db).unwrap();
        assert_eq!(st.selected_drop, 0);
        let screen = draw(&mut term, &mut st);
        assert_eq!(st.drops_state.offset(), 0);
        assert!(screen.contains("org/model-00"), "{screen}");

        // Shrink to an empty list: selection and offset clamp without panicking.
        st.move_end(&db).unwrap();
        draw(&mut term, &mut st);
        st.cycle_vetting_filter(); // vetted -> unvetted (no rows)
        st.reset_filtered_panes();
        st.refresh(&db).unwrap();
        let screen = draw(&mut term, &mut st);
        assert!(st.drops.is_empty());
        assert_eq!(st.selected_drop, 0);
        assert_eq!(st.drops_state.offset(), 0, "{screen}");
        assert_eq!(st.drops_state.selected(), None);
    }

    #[test]
    fn tab_cycles_focused_pane_and_arrows_follow_focus() {
        let db = seeded_db(N);
        let mut st = loaded(&db);
        assert_eq!(st.active_pane(), Pane::Drops);
        st.cycle_focus(false);
        assert_eq!(st.active_pane(), Pane::Inspect);
        st.move_down(&db).unwrap();
        assert_eq!(st.selected_inspect, 1);
        assert_eq!(st.selected_drop, 0, "drops untouched while inspect focused");
        st.cycle_focus(false);
        assert_eq!(st.active_pane(), Pane::Swarm);
        st.cycle_focus(true);
        assert_eq!(st.active_pane(), Pane::Inspect);
        st.cycle_focus(true);
        st.cycle_focus(true);
        assert_eq!(st.active_pane(), Pane::Library);

        st.zoomed_tab = Some(3);
        st.focused_pane = Pane::Drops;
        assert_eq!(st.active_pane(), Pane::Queue);
        st.cycle_focus(false);
        assert_eq!(st.active_pane(), Pane::Library);
        st.zoomed_tab = Some(2);
        assert_eq!(st.active_pane(), Pane::Swarm);
    }

    // ---- Slash search (/) ------------------------------------------------

    fn press(st: &mut TuiState, db: &Database, code: KeyCode) {
        assert!(handle_key(st, db, code, KeyModifiers::NONE).unwrap());
    }

    fn type_text(st: &mut TuiState, db: &Database, text: &str) {
        for c in text.chars() {
            press(st, db, KeyCode::Char(c));
        }
    }

    /// Seeded DB (N = 24 models) plus one extra "unsloth" item that sorts last.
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
        let mut term = terminal_for(None);
        assert_eq!(st.drops.len(), TOTAL);
        let screen = draw(&mut term, &mut st);
        assert!(!screen.contains("/ Search:"), "no search bar before /\n{screen}");

        // Move away from Drops first: / must bring focus back to Drops.
        st.focused_pane = Pane::Swarm;
        st.move_end(&db).unwrap();
        press(&mut st, &db, KeyCode::Char('/'));
        assert!(st.search_mode);
        assert_eq!(st.focused_pane, Pane::Drops);
        let screen = draw(&mut term, &mut st);
        assert!(screen.contains("/ Search:"), "{screen}");
        assert!(screen.contains(&format!("[ {TOTAL} / {TOTAL} matches ]")), "{screen}");
        assert!(screen.contains("Enter: keep · Esc: clear"), "{screen}");

        type_text(&mut st, &db, "unsloth");
        assert_eq!(st.drops.len(), 1);
        assert_eq!(st.selected_drop, 0);
        assert_eq!(st.drops_state.offset(), 0);
        assert_eq!(st.inspected.as_ref().map(|v| v.item.org.as_str()), Some("unsloth"));
        let screen = draw(&mut term, &mut st);
        assert!(screen.contains("/ Search: unsloth"), "{screen}");
        assert!(screen.contains(&format!("[ 1 / {TOTAL} matches ]")), "search bar count\n{screen}");
        assert!(screen.contains(&format!("1 / {TOTAL} matches")), "{screen}");
        assert!(screen.contains("unsloth/Qwen3-32B-GGUF"), "match visible\n{screen}");
        assert!(!screen.contains("org/model-00"), "non-matches filtered out\n{screen}");
        assert!(screen.contains("unsloth/Qwen3-32B-GGUF (") || screen.contains("unsloth / Qwen3-32B-GGUF"), "inspect synced\n{screen}");

        // Case-insensitive, and matches slug/id as well as org/name.
        press(&mut st, &db, KeyCode::Backspace);
        type_text(&mut st, &db, "x");
        assert_eq!(st.search_query, "unslotx");
        assert!(st.drops.is_empty());
        handle_key(&mut st, &db, KeyCode::Char('u'), KeyModifiers::CONTROL).unwrap();
        assert_eq!(st.search_query, "");
        assert_eq!(st.drops.len(), TOTAL);
        type_text(&mut st, &db, "UNSLOTH-QWEN3");
        assert_eq!(st.drops.len(), 1, "slug/id match, case-insensitive");
    }

    #[test]
    fn slash_search_zero_matches_shows_count_and_empty_state() {
        let db = search_db();
        let mut st = loaded(&db);
        let mut term = terminal_for(None);
        press(&mut st, &db, KeyCode::Char('/'));
        type_text(&mut st, &db, "zzzz-no-match");
        assert!(st.drops.is_empty());
        assert!(st.inspected.is_none());
        let screen = draw(&mut term, &mut st);
        assert!(screen.contains(&format!("[ 0 / {TOTAL} matches ]")), "{screen}");
        assert!(screen.contains("No matches for \"zzzz-no-match\" — press Esc to clear"), "{screen}");

        // Esc leaves search and restores the full list.
        press(&mut st, &db, KeyCode::Esc);
        assert!(!st.search_mode);
        assert_eq!(st.drops.len(), TOTAL);
        let screen = draw(&mut term, &mut st);
        assert!(!screen.contains("No matches"), "{screen}");
        assert!(screen.contains("org/model-00"), "{screen}");
    }

    #[test]
    fn enter_keeps_filter_pill_visible_and_esc_clears_it() {
        let db = search_db();
        // Add a second unsloth item so arrow navigation inside the kept filter is meaningful.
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
        let mut term = terminal_for(None);
        press(&mut st, &db, KeyCode::Char('/'));
        type_text(&mut st, &db, "unsloth");
        press(&mut st, &db, KeyCode::Enter);
        assert!(!st.search_mode);
        assert_eq!(st.search_query, "unsloth");
        assert_eq!(st.drops.len(), 2);
        let screen = draw(&mut term, &mut st);
        assert!(screen.contains("filter: \"unsloth\""), "{screen}");
        assert!(screen.contains(&format!("2 / {total} matches")), "{screen}");
        assert!(screen.contains("Esc: clear filter"), "{screen}");
        assert!(!screen.contains("/ Search:"), "{screen}");

        // Normal navigation works while the filter is kept.
        assert_eq!(st.selected_drop, 0);
        press(&mut st, &db, KeyCode::Enter);
        press(&mut st, &db, KeyCode::Down);
        assert_eq!(st.selected_drop, 1);
        press(&mut st, &db, KeyCode::Char('j'));
        assert_eq!(st.selected_drop, 1, "clamped at end of filtered list");
        press(&mut st, &db, KeyCode::Char('k'));
        assert_eq!(st.selected_drop, 0);
        press(&mut st, &db, KeyCode::Tab);
        assert_eq!(st.focused_pane, Pane::Inspect);
        press(&mut st, &db, KeyCode::Char(' '));
        assert_eq!(st.drops.len(), 2, "filter still applied");
        let screen = draw(&mut term, &mut st);
        assert!(screen.contains("filter: \"unsloth\""), "pill persists\n{screen}");
        assert!(!screen.contains("org/model-00"), "{screen}");

        // Esc in normal mode clears the kept filter and restores the full list.
        press(&mut st, &db, KeyCode::Esc);
        assert!(st.search_query.is_empty());
        assert_eq!(st.drops.len(), total);
        assert_eq!(st.selected_drop, 0);
        assert_eq!(st.drops_state.offset(), 0);
        let screen = draw(&mut term, &mut st);
        assert!(!screen.contains("★ filter:"), "{screen}");
        assert!(screen.contains("org/model-00"), "{screen}");
    }

    #[test]
    fn slash_while_zoomed_elsewhere_brings_drops_into_view() {
        let db = search_db();
        for tab in [Some(1usize), Some(2), Some(3)] {
            let mut st = loaded(&db);
            st.zoomed_tab = tab;
            let mut term = terminal_for(None);
            let screen = draw(&mut term, &mut st);
            assert!(!screen.contains("Drops ("), "tab {tab:?}: Drops hidden before /\n{screen}");
            press(&mut st, &db, KeyCode::Char('/'));
            assert_eq!(st.zoomed_tab, None, "tab {tab:?}");
            assert_eq!(st.focused_pane, Pane::Drops);
            type_text(&mut st, &db, "unsloth");
            let screen = draw(&mut term, &mut st);
            assert!(screen.contains("Drops ("), "tab {tab:?}: Drops visible\n{screen}");
            assert!(screen.contains("/ Search: unsloth"), "{screen}");
            assert!(screen.contains("unsloth/Qwen3-32B-GGUF"), "{screen}");
        }
        // Zoomed on Drops itself stays zoomed on Drops.
        let mut st = loaded(&db);
        st.zoomed_tab = Some(0);
        press(&mut st, &db, KeyCode::Char('/'));
        assert_eq!(st.zoomed_tab, Some(0));
    }

    #[test]
    fn slash_search_ranks_direct_matches_first_and_shows_matched_in_hint() {
        let db = search_db();
        let mut tagged = catalog_item(N + 1);
        tagged.id = "model:mradermacher/tagged".into();
        tagged.slug = "mradermacher-tagged".into();
        tagged.org = "mradermacher".into();
        tagged.name = "tagged".into();
        tagged.repo_id = "mradermacher/tagged".into();
        tagged.tags_json = r#"["gguf","unsloth"]"#.into();
        // Newest release: would have sorted first under plain release_ts ordering.
        tagged.release_ts = "2027-01-01T00:00:00Z".into();
        db.upsert_catalog_item(&tagged).unwrap();

        let mut st = loaded(&db);
        press(&mut st, &db, KeyCode::Char('/'));
        type_text(&mut st, &db, "unsloth");
        assert_eq!(st.drops.len(), 2);
        assert_eq!(st.drops[0].org, "unsloth", "direct org match ranks first");
        assert_eq!(st.drops[1].org, "mradermacher");
        assert_eq!(st.drop_match_reasons[0], None);
        assert_eq!(st.drop_match_reasons[1].as_deref(), Some("Matched in tags: unsloth"));

        // Same order and reasons as the shared DB search used by the Web UI.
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

        let mut terminal = terminal_for(None);
        let screen = draw(&mut terminal, &mut st);
        assert!(!screen.contains("Matched in"), "dashboard: no hint while a direct match is selected");
        press(&mut st, &db, KeyCode::Enter);
        press(&mut st, &db, KeyCode::Down);
        assert_eq!(st.selected_drop, 1);
        let screen = draw(&mut terminal, &mut st);
        assert!(screen.contains("Matched in tags: unsloth"), "{screen}");

        press(&mut st, &db, KeyCode::Esc);
        assert!(st.drop_match_reasons.iter().all(|r| r.is_none()));
    }
}
