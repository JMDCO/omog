use crate::config::{DISABLE_VETTING_PHRASE, OmogConfig, validate_vetting_override};
use crate::db::{
    AgentQueueItem, CatalogItem, Database, InspectView, LibraryEntry, SeedRule, TransferRecord,
};
use crate::error::Result;
use crate::theme::ThemePalette;
use ratatui::crossterm::event::{self, Event, KeyCode, KeyEventKind};
use ratatui::crossterm::execute;
use ratatui::crossterm::terminal::{
    EnterAlternateScreen, LeaveAlternateScreen, disable_raw_mode, enable_raw_mode,
};
use ratatui::layout::{Constraint, Direction, Layout, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Cell, Clear, Paragraph, Row, Table, Wrap};
use ratatui::{Frame, Terminal};
use std::io;
use std::time::Duration;

pub struct TuiState {
    /// None = locked multi-pane dashboard default; Some(0..=3) = full-screen tab zoom.
    pub zoomed_tab: Option<usize>,
    pub scope_filter: String,   // "all" | "model" | "dataset" | "tool"
    pub vetting_filter: String, // "all" | "vetted" | "unvetted"
    pub search_mode: bool,
    pub search_query: String,
    pub selected_drop: usize,
    pub selected_transfer: usize,
    pub selected_queue: usize,
    pub quarantine_expanded: bool,
    pub drops: Vec<CatalogItem>,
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
            vetting_filter: "all".into(),
            search_mode: false,
            search_query: String::new(),
            selected_drop: 0,
            selected_transfer: 0,
            selected_queue: 0,
            quarantine_expanded: false,
            drops: vec![],
            inspected: None,
            transfers: vec![],
            seed_rules: vec![],
            queue: vec![],
            library: vec![],
            vetting_enabled: cfg.vetting_enabled,
            give_back_enabled: cfg.give_back_enabled,
            status_msg: "0 dash · 1-4 tabs · / search · f scope · v vet-filter · j/k move · Space quarantine · y/n queue · s give-back · q quit".into(),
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
        self.drops = db.list_catalog_filtered(
            Some(&self.scope_filter),
            q,
            Some(&self.vetting_filter),
        )?;
        if self.selected_drop >= self.drops.len() {
            self.selected_drop = self.drops.len().saturating_sub(1);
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
        Ok(())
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
}

fn draw_dashboard(f: &mut Frame, st: &TuiState) {
    let accent = ThemePalette::color_rgb(&st.palette.accent);
    let fg = ThemePalette::color_rgb(&st.palette.foreground);
    let warn = ThemePalette::color_rgb(&st.palette.yellow);
    let danger = ThemePalette::color_rgb(&st.palette.red);
    let ok = ThemePalette::color_rgb(&st.palette.green);

    let outer = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(3),
            Constraint::Min(10),
            Constraint::Length(2),
        ])
        .split(f.area());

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
        if st.search_mode {
            Span::styled(format!(" /{}", st.search_query), Style::default().fg(accent))
        } else {
            Span::raw("")
        },
    ]))
    .block(Block::default().borders(Borders::ALL).border_style(Style::default().fg(accent)));
    f.render_widget(header, outer[0]);

    match st.zoomed_tab {
        None => {
            let cols = Layout::default()
                .direction(Direction::Horizontal)
                .constraints([Constraint::Percentage(52), Constraint::Percentage(48)])
                .split(outer[1]);
            let left = Layout::default()
                .direction(Direction::Vertical)
                .constraints([Constraint::Percentage(56), Constraint::Percentage(44)])
                .split(cols[0]);
            let right = Layout::default()
                .direction(Direction::Vertical)
                .constraints([
                    Constraint::Percentage(38),
                    Constraint::Percentage(28),
                    Constraint::Percentage(34),
                ])
                .split(cols[1]);

            render_drops_pane(f, left[0], st, accent, fg, warn);
            render_swarm_pane(f, left[1], st, accent, fg, danger, warn);
            render_inspect_pane(f, right[0], st, accent, fg, warn);
            render_queue_pane(f, right[1], st, accent, fg, warn);
            render_storage_and_quarantine_pane(f, right[2], st, accent, ok, warn, danger);
        }
        Some(0) => render_drops_pane(f, outer[1], st, accent, fg, warn),
        Some(1) => render_inspect_pane(f, outer[1], st, accent, fg, warn),
        Some(2) => render_swarm_pane(f, outer[1], st, accent, fg, danger, warn),
        _ => render_queue_pane(f, outer[1], st, accent, fg, warn),
    }

    let footer = Paragraph::new(Line::from(Span::styled(
        &st.status_msg,
        Style::default().fg(fg),
    )));
    f.render_widget(footer, outer[2]);
}

fn render_drops_pane(
    f: &mut Frame,
    area: Rect,
    st: &TuiState,
    accent: ratatui::style::Color,
    fg: ratatui::style::Color,
    warn: ratatui::style::Color,
) {
    let rows = st.drops.iter().enumerate().map(|(i, item)| {
        let marker = if i == st.selected_drop { "▸ " } else { "  " };
        let style = if i == st.selected_drop {
            Style::default().fg(accent).add_modifier(Modifier::BOLD)
        } else if item.vetting_status == "unvetted" {
            Style::default().fg(warn)
        } else {
            Style::default().fg(fg)
        };
        Row::new(vec![
            Cell::from(format!("{marker}{}/{}", item.org, item.name)),
            Cell::from(item.item_type.clone()),
            Cell::from(item.version.clone()),
            Cell::from(item.vetting_status.clone()),
        ])
        .style(style)
    });
    let table = Table::new(
        rows,
        [
            Constraint::Percentage(46),
            Constraint::Percentage(16),
            Constraint::Percentage(18),
            Constraint::Percentage(20),
        ],
    )
    .header(
        Row::new(vec!["Item", "Type", "Version", "Vetting"])
            .style(Style::default().add_modifier(Modifier::BOLD)),
    )
    .block(
        Block::default()
            .title(format!(" 1 Drops ({}) ", st.drops.len()))
            .borders(Borders::ALL)
            .border_style(Style::default().fg(accent)),
    );
    f.render_widget(table, area);
}

fn render_swarm_pane(
    f: &mut Frame,
    area: Rect,
    st: &TuiState,
    accent: ratatui::style::Color,
    fg: ratatui::style::Color,
    danger: ratatui::style::Color,
    warn: ratatui::style::Color,
) {
    let rows = st.transfers.iter().enumerate().map(|(i, t)| {
        let marker = if i == st.selected_transfer { "▸ " } else { "  " };
        let style = if t.stage == "quarantined" {
            Style::default().fg(danger)
        } else if t.vetting_status == "unvetted" {
            Style::default().fg(warn)
        } else {
            Style::default().fg(fg)
        };
        let qflag = if t.quarantine_report.is_some() { " [Space: why?]" } else { "" };
        Row::new(vec![
            Cell::from(format!("{marker}{}{qflag}", t.id)),
            Cell::from(t.stage.clone()),
            Cell::from(t.vetting_status.clone()),
            Cell::from(format!("{:.2}", t.ratio)),
        ])
        .style(style)
    });
    let table = Table::new(
        rows,
        [
            Constraint::Percentage(44),
            Constraint::Percentage(20),
            Constraint::Percentage(20),
            Constraint::Percentage(16),
        ],
    )
    .header(
        Row::new(vec!["Transfer", "Stage", "Vetting", "Ratio"])
            .style(Style::default().add_modifier(Modifier::BOLD)),
    )
    .block(
        Block::default()
            .title(format!(" 3 Swarm ({}) ", st.transfers.len()))
            .borders(Borders::ALL)
            .border_style(Style::default().fg(accent)),
    );
    f.render_widget(table, area);
}

fn render_inspect_pane(
    f: &mut Frame,
    area: Rect,
    st: &TuiState,
    accent: ratatui::style::Color,
    fg: ratatui::style::Color,
    warn: ratatui::style::Color,
) {
    let mut lines = Vec::new();
    if let Some(ref view) = st.inspected {
        lines.push(Line::from(Span::styled(
            format!("{} / {} ({})", view.item.org, view.item.name, view.item.version),
            Style::default().fg(accent).add_modifier(Modifier::BOLD),
        )));
        lines.push(Line::from(format!(
            "Type: {} | Category: {} | Trust: {} | Vetting: {}",
            view.item.item_type, view.item.category, view.item.trust_source, view.item.vetting_status
        )));
        for v in &view.variants {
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
            lines.push(Line::from(Span::styled(
                format!(
                    "  {} · {:.1} GB VRAM · {} seeds / {} leech{}",
                    v.quant_label.as_deref().unwrap_or(&v.id),
                    v.est_vram_gb,
                    v.seeds,
                    v.leechers,
                    flags
                ),
                style,
            )));
        }
    } else {
        lines.push(Line::from("No item selected."));
    }
    let para = Paragraph::new(lines).wrap(Wrap { trim: true }).block(
        Block::default()
            .title(" 2 Inspect · Quant Matrix ")
            .borders(Borders::ALL)
            .border_style(Style::default().fg(accent)),
    );
    f.render_widget(para, area);
}

fn render_queue_pane(
    f: &mut Frame,
    area: Rect,
    st: &TuiState,
    accent: ratatui::style::Color,
    fg: ratatui::style::Color,
    warn: ratatui::style::Color,
) {
    let mut lines = Vec::new();
    if st.queue.is_empty() {
        lines.push(Line::from("No pending agent requests."));
    } else {
        for (i, q) in st.queue.iter().enumerate() {
            let mark = if i == st.selected_queue { "▸ " } else { "  " };
            let style = if q.terms_gated {
                Style::default().fg(warn)
            } else {
                Style::default().fg(fg)
            };
            lines.push(Line::from(Span::styled(
                format!("{mark}[{}] {} -> {} ({})", q.status, q.agent_id, q.variant_id, q.peer_health),
                style,
            )));
        }
    }
    let para = Paragraph::new(lines).wrap(Wrap { trim: true }).block(
        Block::default()
            .title(format!(" 4 Agent Queue ({}) · Library ({}) ", st.queue.len(), st.library.len()))
            .borders(Borders::ALL)
            .border_style(Style::default().fg(accent)),
    );
    f.render_widget(para, area);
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
            terminal.draw(|f| draw_dashboard(f, &st))?;
            if event::poll(Duration::from_millis(200))?
                && let Event::Key(key) = event::read()?
                && key.kind == KeyEventKind::Press
            {
                if st.search_mode {
                    match key.code {
                        KeyCode::Esc | KeyCode::Enter => {
                            st.search_mode = false;
                            st.refresh(db)?;
                        }
                        KeyCode::Backspace => {
                            st.search_query.pop();
                            st.refresh(db)?;
                        }
                        KeyCode::Char(c) => {
                            st.search_query.push(c);
                            st.refresh(db)?;
                        }
                        _ => {}
                    }
                    continue;
                }
                match key.code {
                    KeyCode::Char('q') => break,
                    KeyCode::Char('0') => st.zoomed_tab = None,
                    KeyCode::Char('1') => st.zoomed_tab = if st.zoomed_tab == Some(0) { None } else { Some(0) },
                    KeyCode::Char('2') => st.zoomed_tab = if st.zoomed_tab == Some(1) { None } else { Some(1) },
                    KeyCode::Char('3') => st.zoomed_tab = if st.zoomed_tab == Some(2) { None } else { Some(2) },
                    KeyCode::Char('4') => st.zoomed_tab = if st.zoomed_tab == Some(3) { None } else { Some(3) },
                    KeyCode::Char('/') => {
                        st.search_mode = true;
                        st.search_query.clear();
                    }
                    KeyCode::Char('f') => {
                        st.cycle_scope();
                        st.refresh(db)?;
                    }
                    KeyCode::Char('v') => {
                        st.cycle_vetting_filter();
                        st.refresh(db)?;
                    }
                    KeyCode::Char('j') | KeyCode::Down => {
                        if st.selected_drop + 1 < st.drops.len() {
                            st.selected_drop += 1;
                            st.refresh(db)?;
                        }
                    }
                    KeyCode::Char('k') | KeyCode::Up => {
                        if st.selected_drop > 0 {
                            st.selected_drop -= 1;
                            st.refresh(db)?;
                        }
                    }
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
