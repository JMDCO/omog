use crate::config::OmogConfig;
use crate::db::{AgentQueueItem, CatalogItem, Database, InspectView, LibraryEntry, TransferRecord};
use crate::error::Result;
use crate::theme::ThemePalette;
use ratatui::crossterm::event::{self, Event, KeyCode, KeyEventKind};
use ratatui::crossterm::execute;
use ratatui::crossterm::terminal::{EnterAlternateScreen, LeaveAlternateScreen, disable_raw_mode, enable_raw_mode};
use ratatui::layout::{Constraint, Direction, Layout};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Cell, Paragraph, Row, Table, Tabs};
use ratatui::{Frame, Terminal};
use std::io;
use std::time::Duration;

pub struct TuiState {
    pub tab: usize, // 0=Drops, 1=Inspect, 2=Swarm, 3=Library
    pub asset_filter: String, // "all" | "weight" | "tool"
    pub selected_drop: usize,
    pub selected_queue: usize,
    pub drops: Vec<CatalogItem>,
    pub inspected: Option<InspectView>,
    pub transfers: Vec<TransferRecord>,
    pub queue: Vec<AgentQueueItem>,
    pub library: Vec<LibraryEntry>,
    pub status_msg: String,
    pub palette: ThemePalette,
}

impl TuiState {
    pub fn load(cfg: &OmogConfig, db: &Database) -> Result<Self> {
        let palette = ThemePalette::load_for_mode(&cfg.default_theme_mode, &cfg.omarchy_theme_dir);
        let mut st = Self {
            tab: 0,
            asset_filter: "all".into(),
            selected_drop: 0,
            selected_queue: 0,
            drops: vec![],
            inspected: None,
            transfers: vec![],
            queue: vec![],
            library: vec![],
            status_msg: "1-4 tabs | a/w/t filter | j/k move | y/n approve/reject queue | q quit".into(),
            palette,
        };
        st.refresh(db)?;
        Ok(st)
    }

    pub fn refresh(&mut self, db: &Database) -> Result<()> {
        self.drops = db.list_catalog(Some(&self.asset_filter), None)?;
        if self.selected_drop >= self.drops.len() {
            self.selected_drop = self.drops.len().saturating_sub(1);
        }
        self.inspected = self
            .drops
            .get(self.selected_drop)
            .and_then(|item| db.inspect_item(&item.id).ok());
        self.transfers = db.list_transfers()?;
        self.queue = db.list_queue()?;
        if self.selected_queue >= self.queue.len() {
            self.selected_queue = self.queue.len().saturating_sub(1);
        }
        self.library = db.list_library(Some(&self.asset_filter))?;
        Ok(())
    }
}

pub fn run_tui(cfg: &OmogConfig, db: &Database) -> Result<()> {
    enable_raw_mode()?;
    let mut stdout = io::stdout();
    execute!(stdout, EnterAlternateScreen)?;
    let backend = ratatui::backend::CrosstermBackend::new(stdout);
    let mut terminal = Terminal::new(backend)?;
    let mut state = TuiState::load(cfg, db)?;

    let loop_res: Result<()> = (|| {
        loop {
            terminal.draw(|f| draw_ui(f, &state))?;
            if event::poll(Duration::from_millis(200))?
                && let Event::Key(key) = event::read()?
                && key.kind == KeyEventKind::Press
            {
                match key.code {
                    KeyCode::Char('q') => break,
                    KeyCode::Char('1') => state.tab = 0,
                    KeyCode::Char('2') => state.tab = 1,
                    KeyCode::Char('3') => state.tab = 2,
                    KeyCode::Char('4') => state.tab = 3,
                    KeyCode::Char('a') => {
                        state.asset_filter = "all".into();
                        state.refresh(db)?;
                    }
                    KeyCode::Char('w') => {
                        state.asset_filter = "weight".into();
                        state.refresh(db)?;
                    }
                    KeyCode::Char('t') => {
                        state.asset_filter = "tool".into();
                        state.refresh(db)?;
                    }
                    KeyCode::Down | KeyCode::Char('j') => {
                        if state.tab == 3 && !state.queue.is_empty() {
                            state.selected_queue = (state.selected_queue + 1).min(state.queue.len() - 1);
                        } else if !state.drops.is_empty() {
                            state.selected_drop = (state.selected_drop + 1).min(state.drops.len() - 1);
                            state.refresh(db)?;
                        }
                    }
                    KeyCode::Up | KeyCode::Char('k') => {
                        if state.tab == 3 {
                            state.selected_queue = state.selected_queue.saturating_sub(1);
                        } else {
                            state.selected_drop = state.selected_drop.saturating_sub(1);
                            state.refresh(db)?;
                        }
                    }
                    KeyCode::Char('y') if state.tab == 3 => {
                        if let Some(q) = state.queue.get(state.selected_queue) {
                            let id = q.req_id.clone();
                            let _ = db.set_queue_status(&id, "approved");
                            state.status_msg = format!("Approved {id}");
                            state.refresh(db)?;
                        }
                    }
                    KeyCode::Char('n') if state.tab == 3 => {
                        if let Some(q) = state.queue.get(state.selected_queue) {
                            let id = q.req_id.clone();
                            let _ = db.set_queue_status(&id, "rejected");
                            state.status_msg = format!("Rejected {id}");
                            state.refresh(db)?;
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
    loop_res
}

pub fn draw_ui(f: &mut Frame, st: &TuiState) {
    let bg = ThemePalette::hex_to_ratatui(&st.palette.bg);
    let fg = ThemePalette::hex_to_ratatui(&st.palette.fg);
    let accent = ThemePalette::hex_to_ratatui(&st.palette.accent);
    let muted = ThemePalette::hex_to_ratatui(&st.palette.fg_muted);
    let ok = ThemePalette::hex_to_ratatui(&st.palette.ok);
    let warn = ThemePalette::hex_to_ratatui(&st.palette.warn);

    let base_style = Style::default().bg(bg).fg(fg);
    f.render_widget(Block::default().style(base_style), f.area());

    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([Constraint::Length(3), Constraint::Min(6), Constraint::Length(3)])
        .split(f.area());

    let titles = ["1 Drops", "2 Inspect", "3 Swarm", "4 Library & Queue"]
        .into_iter()
        .map(|t| Line::from(Span::styled(t, Style::default().fg(fg))))
        .collect::<Vec<_>>();
    let tabs = Tabs::new(titles)
        .block(Block::default().borders(Borders::ALL).title(format!(
            " OMOG [filter: {} | theme: {} ({})] ",
            st.asset_filter, st.palette.name, st.palette.source
        )))
        .select(st.tab)
        .highlight_style(Style::default().fg(accent).add_modifier(Modifier::BOLD));
    f.render_widget(tabs, chunks[0]);

    match st.tab {
        0 => {
            let rows: Vec<Row> = st
                .drops
                .iter()
                .enumerate()
                .map(|(i, item)| {
                    let style = if i == st.selected_drop {
                        Style::default().fg(accent).add_modifier(Modifier::BOLD)
                    } else {
                        base_style
                    };
                    Row::new(vec![
                        Cell::from(item.asset_type.clone()),
                        Cell::from(format!("{}/{}", item.org, item.name)),
                        Cell::from(item.license.clone()),
                        Cell::from(format!("{:.1} GB", item.min_vram_gb)),
                        Cell::from(item.source_adapter.clone()),
                    ])
                    .style(style)
                })
                .collect();
            let table = Table::new(
                rows,
                [
                    Constraint::Length(8),
                    Constraint::Percentage(42),
                    Constraint::Length(16),
                    Constraint::Length(10),
                    Constraint::Length(16),
                ],
            )
            .header(Row::new(["Type", "Asset", "License", "Min VRAM", "Source"]).style(Style::default().fg(muted)))
            .block(Block::default().borders(Borders::ALL).title(" Drops "));
            f.render_widget(table, chunks[1]);
        }
        1 => {
            if let Some(ref view) = st.inspected {
                let rows: Vec<Row> = view
                    .variants
                    .iter()
                    .map(|v| {
                        let flags = match (v.terms_gated, v.has_pickle) {
                            (true, true) => "TERMS+PICKLE",
                            (true, false) => "TERMS-GATED",
                            (false, true) => "HAS-PICKLE",
                            (false, false) => "CLEAN",
                        };
                        Row::new(vec![
                            Cell::from(v.quant_label.clone().unwrap_or_else(|| "default".into())),
                            Cell::from(format!("{:.2} GB", v.size_bytes as f64 / 1e9)),
                            Cell::from(format!("{:.1} GB (+{:.2} KV)", v.est_vram_gb, v.est_kv_gb_per_8k)),
                            Cell::from(format!("{}S / {}L", v.seeds, v.leechers)),
                            Cell::from(flags).style(if v.terms_gated || v.has_pickle { Style::default().fg(warn) } else { Style::default().fg(ok) }),
                        ])
                    })
                    .collect();
                let table = Table::new(
                    rows,
                    [
                        Constraint::Length(14),
                        Constraint::Length(12),
                        Constraint::Length(22),
                        Constraint::Length(12),
                        Constraint::Length(16),
                    ],
                )
                .header(Row::new(["Quant", "Size", "Est VRAM", "Swarm", "Safety"]).style(Style::default().fg(muted)))
                .block(Block::default().borders(Borders::ALL).title(format!(" Quant Matrix: {}/{} ", view.item.org, view.item.name)));
                f.render_widget(table, chunks[1]);
            } else {
                f.render_widget(
                    Paragraph::new("Select an item on Drops tab.").block(Block::default().borders(Borders::ALL).title(" Inspect ")),
                    chunks[1],
                );
            }
        }
        2 => {
            let rows: Vec<Row> = st
                .transfers
                .iter()
                .map(|t| {
                    Row::new(vec![
                        Cell::from(t.id.clone()),
                        Cell::from(t.stage.clone()),
                        Cell::from(t.target_tier.clone()),
                        Cell::from(format!("{:.2}", t.ratio)),
                    ])
                })
                .collect();
            let table = Table::new(
                rows,
                [Constraint::Percentage(30), Constraint::Length(14), Constraint::Length(16), Constraint::Length(10)],
            )
            .header(Row::new(["ID", "Stage", "Tier", "Ratio"]).style(Style::default().fg(muted)))
            .block(Block::default().borders(Borders::ALL).title(" Swarm & Give-Back Seeding "));
            f.render_widget(table, chunks[1]);
        }
        _ => {
            let rows: Vec<Row> = st
                .queue
                .iter()
                .enumerate()
                .map(|(i, q)| {
                    let style = if i == st.selected_queue {
                        Style::default().fg(accent).add_modifier(Modifier::BOLD)
                    } else {
                        base_style
                    };
                    Row::new(vec![
                        Cell::from(q.req_id.clone()),
                        Cell::from(q.agent_id.clone()),
                        Cell::from(q.variant_id.clone()),
                        Cell::from(if q.fits_rig { "FITS" } else { "OVER" }),
                        Cell::from(q.status.clone()),
                    ])
                    .style(style)
                })
                .collect();
            let table = Table::new(
                rows,
                [
                    Constraint::Length(16),
                    Constraint::Length(12),
                    Constraint::Percentage(36),
                    Constraint::Length(8),
                    Constraint::Length(14),
                ],
            )
            .header(Row::new(["Req ID", "Agent", "Variant", "VRAM", "Status"]).style(Style::default().fg(muted)))
            .block(Block::default().borders(Borders::ALL).title(format!(" Agent Queue ({}) | Library ({}) ", st.queue.len(), st.library.len())));
            f.render_widget(table, chunks[1]);
        }
    }

    let footer = Paragraph::new(st.status_msg.as_str())
        .style(Style::default().fg(muted))
        .block(Block::default().borders(Borders::ALL));
    f.render_widget(footer, chunks[2]);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::adapters::seed_offline_catalog;
    use ratatui::backend::TestBackend;

    #[test]
    fn tui_renders_all_four_tabs_cleanly() {
        let cfg = OmogConfig::default();
        let db = Database::open_in_memory().unwrap();
        seed_offline_catalog(&db).unwrap();
        let mut st = TuiState::load(&cfg, &db).unwrap();
        let backend = TestBackend::new(100, 30);
        let mut terminal = Terminal::new(backend).unwrap();
        for tab in 0..4 {
            st.tab = tab;
            terminal.draw(|f| draw_ui(f, &st)).unwrap();
        }
    }
}
