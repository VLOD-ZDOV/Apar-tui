use anyhow::{Context, Result};
use crossterm::{
    event::{self, Event, KeyCode},
    execute,
    terminal::{disable_raw_mode, enable_raw_mode, EnterAlternateScreen, LeaveAlternateScreen},
};
use ratatui::{
    backend::CrosstermBackend,
    layout::{Constraint, Direction, Layout, Rect},
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::{Block, Borders, Clear, List, ListItem, ListState, Paragraph, Wrap},
    Frame, Terminal,
};
use std::io;
use std::process::Command;
use std::time::{Duration, Instant};

const VERSION: &str = env!("CARGO_PKG_VERSION");

// ── Profile mode ────────────────────────────────────────────────────────────

#[derive(Clone, Copy, PartialEq)]
enum ProfileMode {
    Enforce,
    Complain,
    Audit,
    Disable,
    Kill,
}

impl ProfileMode {
    fn label(self) -> &'static str {
        match self {
            Self::Enforce => "ENFORCE",
            Self::Complain => "COMPLAIN",
            Self::Audit => "AUDIT",
            Self::Disable => "DISABLE",
            Self::Kill => "KILL",
        }
    }

    fn color(self) -> Color {
        match self {
            Self::Enforce => Color::Green,
            Self::Complain => Color::Yellow,
            Self::Audit => Color::Cyan,
            Self::Disable => Color::DarkGray,
            Self::Kill => Color::Red,
        }
    }

    fn aa_command(self) -> Option<&'static str> {
        match self {
            Self::Enforce => Some("aa-enforce"),
            Self::Complain => Some("aa-complain"),
            Self::Audit => Some("aa-audit"),
            Self::Disable => Some("aa-disable"),
            Self::Kill => None,
        }
    }
}

// ── Mode filter ─────────────────────────────────────────────────────────────

#[derive(Clone, Copy, PartialEq)]
enum ModeFilter {
    All,
    Enforce,
    Complain,
    Audit,
    Disable,
    Kill,
}

impl ModeFilter {
    fn next(self) -> Self {
        match self {
            Self::All => Self::Enforce,
            Self::Enforce => Self::Complain,
            Self::Complain => Self::Audit,
            Self::Audit => Self::Disable,
            Self::Disable => Self::Kill,
            Self::Kill => Self::All,
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::All => "All",
            Self::Enforce => "Enforce",
            Self::Complain => "Complain",
            Self::Audit => "Audit",
            Self::Disable => "Disable",
            Self::Kill => "Kill",
        }
    }

    fn matches(self, mode: ProfileMode) -> bool {
        match self {
            Self::All => true,
            Self::Enforce => mode == ProfileMode::Enforce,
            Self::Complain => mode == ProfileMode::Complain,
            Self::Audit => mode == ProfileMode::Audit,
            Self::Disable => mode == ProfileMode::Disable,
            Self::Kill => mode == ProfileMode::Kill,
        }
    }
}

// ── Input state ─────────────────────────────────────────────────────────────

#[derive(PartialEq)]
enum InputState {
    Normal,
    Searching,
    Help,
}

// ── Status message ───────────────────────────────────────────────────────────

struct StatusMsg {
    text: String,
    color: Color,
    born: Instant,
}

// ── Application ─────────────────────────────────────────────────────────────

struct App {
    profiles: Vec<(String, ProfileMode)>,
    filtered: Vec<usize>,
    list_state: ListState,
    filter: ModeFilter,
    search: String,
    input_state: InputState,
    status: Option<StatusMsg>,
}

impl App {
    fn new() -> Self {
        App {
            profiles: Vec::new(),
            filtered: Vec::new(),
            list_state: ListState::default(),
            filter: ModeFilter::All,
            search: String::new(),
            input_state: InputState::Normal,
            status: None,
        }
    }

    fn set_status(&mut self, text: String, color: Color) {
        self.status = Some(StatusMsg { text, color, born: Instant::now() });
    }

    fn tick(&mut self) {
        if let Some(ref s) = self.status {
            if s.born.elapsed() > Duration::from_secs(5) {
                self.status = None;
            }
        }
    }

    fn apply_filter(&mut self) {
        let query = self.search.to_lowercase();
        let filter = self.filter;
        self.filtered = self
            .profiles
            .iter()
            .enumerate()
            .filter(|(_, (name, mode))| {
                filter.matches(*mode)
                    && (query.is_empty() || name.to_lowercase().contains(&query))
            })
            .map(|(i, _)| i)
            .collect();

        if self.filtered.is_empty() {
            self.list_state.select(None);
        } else {
            let cur = self.list_state.selected().unwrap_or(0);
            self.list_state.select(Some(cur.min(self.filtered.len() - 1)));
        }
    }

    fn load_profiles(&mut self) -> Result<()> {
        let output = Command::new("aa-status")
            .output()
            .context("Failed to run aa-status. Is apparmor-utils installed?")?;

        if !output.status.success() {
            return Err(anyhow::anyhow!(
                "aa-status exited with error — run as root?"
            ));
        }

        let stdout = String::from_utf8_lossy(&output.stdout);
        self.profiles.clear();
        let mut current_mode: Option<ProfileMode> = None;

        for line in stdout.lines() {
            let trimmed = line.trim_end();
            if trimmed.contains("profiles are in enforce mode") {
                current_mode = Some(ProfileMode::Enforce);
            } else if trimmed.contains("profiles are in complain mode") {
                current_mode = Some(ProfileMode::Complain);
            } else if trimmed.contains("profiles are in kill mode") {
                current_mode = Some(ProfileMode::Kill);
            } else if trimmed.contains("profiles are in audit mode") {
                current_mode = Some(ProfileMode::Audit);
            } else if trimmed.contains("profiles are unconfined")
                || trimmed.contains("profiles are in disabled mode")
            {
                current_mode = Some(ProfileMode::Disable);
            } else {
                let p = trimmed.trim();
                if !p.is_empty() && (p.starts_with('/') || p.starts_with('{')) {
                    if let Some(mode) = current_mode {
                        self.profiles.push((p.to_string(), mode));
                    }
                }
            }
        }

        self.profiles.sort_by(|a, b| a.0.cmp(&b.0));
        self.apply_filter();
        Ok(())
    }

    fn next(&mut self) {
        if self.filtered.is_empty() {
            return;
        }
        let i = self.list_state.selected().map_or(0, |i| {
            if i >= self.filtered.len() - 1 { 0 } else { i + 1 }
        });
        self.list_state.select(Some(i));
    }

    fn previous(&mut self) {
        if self.filtered.is_empty() {
            return;
        }
        let i = self.list_state.selected().map_or(0, |i| {
            if i == 0 { self.filtered.len() - 1 } else { i - 1 }
        });
        self.list_state.select(Some(i));
    }

    fn selected(&self) -> Option<(&str, ProfileMode)> {
        self.list_state
            .selected()
            .and_then(|fi| self.filtered.get(fi))
            .and_then(|&idx| self.profiles.get(idx))
            .map(|(n, m)| (n.as_str(), *m))
    }

    fn change_mode(&mut self, new_mode: ProfileMode) -> Result<()> {
        let (name, _) = match self.selected() {
            Some(x) => x,
            None => return Ok(()),
        };
        let name = name.to_owned();

        let cmd = match new_mode.aa_command() {
            Some(c) => c,
            None => return Ok(()),
        };

        let ok = Command::new("sudo")
            .args([cmd, &name])
            .status()
            .with_context(|| format!("Failed to run {}", cmd))?
            .success();

        if ok {
            let label = new_mode.label().to_owned();
            self.load_profiles()?;
            self.set_status(format!("{} → {}", name, label), Color::Green);
        } else {
            self.set_status(format!("{} failed — check sudo permissions", cmd), Color::Red);
        }
        Ok(())
    }

    fn reload_apparmor(&mut self) -> Result<()> {
        let ok = Command::new("sudo")
            .args(["systemctl", "reload", "apparmor"])
            .status()
            .context("Failed to reload AppArmor service")?
            .success();

        if ok {
            self.load_profiles()?;
            self.set_status("AppArmor service reloaded successfully".into(), Color::Green);
        } else {
            self.set_status("Reload failed — check systemd logs".into(), Color::Red);
        }
        Ok(())
    }

    fn edit_profile(&mut self) -> Result<()> {
        let (name, _) = match self.selected() {
            Some(x) => x,
            None => return Ok(()),
        };
        let path = Self::config_path(name);
        Command::new("sudo").args(["vim", &path]).status()?;
        self.reload_apparmor()
    }

    fn cycle_filter(&mut self) {
        self.filter = self.filter.next();
        self.apply_filter();
        let label = self.filter.label().to_owned();
        self.set_status(format!("Filter: {}", label), Color::Cyan);
    }

    fn config_path(name: &str) -> String {
        if name.starts_with('/') {
            format!("/etc/apparmor.d/{}", name[1..].replace('/', "."))
        } else {
            format!("/etc/apparmor.d/{}", name)
        }
    }
}

// ── Layout helpers ───────────────────────────────────────────────────────────

fn centered_rect(pct_x: u16, pct_y: u16, r: Rect) -> Rect {
    let v = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Percentage((100 - pct_y) / 2),
            Constraint::Percentage(pct_y),
            Constraint::Percentage((100 - pct_y) / 2),
        ])
        .split(r);
    Layout::default()
        .direction(Direction::Horizontal)
        .constraints([
            Constraint::Percentage((100 - pct_x) / 2),
            Constraint::Percentage(pct_x),
            Constraint::Percentage((100 - pct_x) / 2),
        ])
        .split(v[1])[1]
}

fn span_key(key: &'static str) -> Span<'static> {
    Span::styled(key, Style::default().fg(Color::Yellow).add_modifier(Modifier::BOLD))
}

fn span_dim(text: &'static str) -> Span<'static> {
    Span::styled(text, Style::default().fg(Color::DarkGray))
}

// ── Rendering ────────────────────────────────────────────────────────────────

fn render(f: &mut Frame, app: &mut App) {
    let size = f.area();

    // Snapshot all data from app before any mutable borrows
    let total = app.profiles.len();
    let shown = app.filtered.len();
    let filter_label = app.filter.label().to_owned();
    let search_str = app.search.clone();
    let is_searching = app.input_state == InputState::Searching;
    let is_help = app.input_state == InputState::Help;
    let selected_info: Option<(String, ProfileMode)> = app
        .list_state
        .selected()
        .and_then(|fi| app.filtered.get(fi))
        .and_then(|&idx| app.profiles.get(idx))
        .map(|(n, m)| (n.clone(), *m));
    let status_info: Option<(String, Color)> =
        app.status.as_ref().map(|s| (s.text.clone(), s.color));

    let items: Vec<ListItem> = app
        .filtered
        .iter()
        .map(|&idx| {
            let (name, mode) = &app.profiles[idx];
            let badge = format!("[{}]", mode.label());
            ListItem::new(Line::from(vec![
                Span::raw(" "),
                Span::styled(name.to_string(), Style::default().fg(Color::White)),
                Span::raw("  "),
                Span::styled(
                    badge,
                    Style::default().fg(mode.color()).add_modifier(Modifier::BOLD),
                ),
            ]))
        })
        .collect();

    // ── Top-level layout ──────────────────────────────────────────────────
    let layout = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(3), // header
            Constraint::Min(5),    // content
            Constraint::Length(4), // keybind footer
            Constraint::Length(1), // status bar
        ])
        .split(size);

    // ── Header ────────────────────────────────────────────────────────────
    let search_span: Span = if !search_str.is_empty() {
        Span::styled(
            format!("  │  Search: \"{}\"", search_str),
            Style::default().fg(Color::Magenta),
        )
    } else {
        Span::raw("")
    };

    f.render_widget(
        Paragraph::new(vec![
            Line::from(vec![
                Span::styled(
                    " AppArmor ",
                    Style::default()
                        .fg(Color::White)
                        .add_modifier(Modifier::BOLD),
                ),
                Span::styled(
                    "Profile Manager",
                    Style::default().fg(Color::DarkGray),
                ),
                Span::styled(
                    format!("  v{}", VERSION),
                    Style::default().fg(Color::DarkGray),
                ),
            ]),
            Line::from(vec![
                Span::styled(
                    format!(" {} profiles", total),
                    Style::default().fg(Color::Cyan),
                ),
                Span::styled("  │  Filter: ", Style::default().fg(Color::DarkGray)),
                Span::styled(filter_label, Style::default().fg(Color::Yellow)),
                Span::styled(
                    format!("  ({} shown)", shown),
                    Style::default().fg(Color::DarkGray),
                ),
                search_span,
            ]),
        ])
        .block(
            Block::default()
                .borders(Borders::ALL)
                .border_style(Style::default().fg(Color::Blue)),
        ),
        layout[0],
    );

    // ── Content: list + detail panel ──────────────────────────────────────
    let content = Layout::default()
        .direction(Direction::Horizontal)
        .constraints([Constraint::Percentage(60), Constraint::Percentage(40)])
        .split(layout[1]);

    let list_title = if is_searching {
        format!(" Profiles — \"{}\" ({} shown) ", search_str, shown)
    } else {
        format!(" Profiles ({}/{}) ", shown, total)
    };

    let list = List::new(items)
        .block(
            Block::default()
                .title(list_title)
                .borders(Borders::ALL)
                .border_style(Style::default().fg(Color::Blue))
                .title_style(
                    Style::default()
                        .fg(Color::Cyan)
                        .add_modifier(Modifier::BOLD),
                ),
        )
        .highlight_style(
            Style::default()
                .bg(Color::DarkGray)
                .add_modifier(Modifier::BOLD),
        )
        .highlight_symbol("▶ ");

    f.render_stateful_widget(list, content[0], &mut app.list_state);

    // ── Detail panel ──────────────────────────────────────────────────────
    let detail: Vec<Line> = match selected_info {
        Some((ref name, mode)) => {
            let cfg = App::config_path(name);
            vec![
                Line::from(vec![
                    Span::styled(" Mode   ", Style::default().fg(Color::DarkGray)),
                    Span::styled(
                        mode.label(),
                        Style::default()
                            .fg(mode.color())
                            .add_modifier(Modifier::BOLD),
                    ),
                ]),
                Line::from(""),
                Line::from(Span::styled(" Profile", Style::default().fg(Color::DarkGray))),
                Line::from(Span::styled(
                    format!(" {}", name),
                    Style::default().fg(Color::White),
                )),
                Line::from(""),
                Line::from(Span::styled(" Config ", Style::default().fg(Color::DarkGray))),
                Line::from(Span::styled(
                    format!(" {}", cfg),
                    Style::default().fg(Color::Cyan),
                )),
                Line::from(""),
                Line::from(Span::styled(
                    " ─────────────────────",
                    Style::default().fg(Color::DarkGray),
                )),
                Line::from(""),
                Line::from(Span::styled(" Set mode:", Style::default().fg(Color::DarkGray))),
                Line::from(vec![
                    span_key(" [e]"),
                    Span::styled(" Enforce   ", Style::default().fg(Color::White)),
                    span_key("[c]"),
                    Span::styled(" Complain", Style::default().fg(Color::White)),
                ]),
                Line::from(vec![
                    span_key(" [a]"),
                    Span::styled(" Audit     ", Style::default().fg(Color::White)),
                    span_key("[d]"),
                    Span::styled(" Disable", Style::default().fg(Color::White)),
                ]),
                Line::from(""),
                Line::from(vec![
                    span_key(" [v]"),
                    Span::styled(" Edit in vim", Style::default().fg(Color::White)),
                ]),
            ]
        }
        None => vec![
            Line::from(""),
            Line::from(Span::styled(
                " No profile selected",
                Style::default().fg(Color::DarkGray),
            )),
            Line::from(""),
            Line::from(Span::styled(
                " Use ↑↓ or j/k to navigate",
                Style::default().fg(Color::DarkGray),
            )),
        ],
    };

    f.render_widget(
        Paragraph::new(detail)
            .block(
                Block::default()
                    .title(" Details ")
                    .borders(Borders::ALL)
                    .border_style(Style::default().fg(Color::Blue))
                    .title_style(
                        Style::default()
                            .fg(Color::Cyan)
                            .add_modifier(Modifier::BOLD),
                    ),
            )
            .wrap(Wrap { trim: false }),
        content[1],
    );

    // ── Keybind footer ────────────────────────────────────────────────────
    let footer_lines: Vec<Line> = if is_searching {
        vec![
            Line::from(""),
            Line::from(vec![
                Span::raw("  Type to filter  "),
                span_key("[Backspace]"),
                Span::raw(" delete  "),
                span_key("[Enter]"),
                Span::raw(" confirm  "),
                span_key("[Esc]"),
                Span::raw(" cancel"),
            ]),
            Line::from(""),
        ]
    } else {
        vec![
            Line::from(vec![
                Span::raw("  "),
                span_key("[↑↓/jk]"),
                span_dim(" Navigate  "),
                span_key("[e]"),
                span_dim(" Enforce  "),
                span_key("[c]"),
                span_dim(" Complain  "),
                span_key("[a]"),
                span_dim(" Audit  "),
                span_key("[d]"),
                span_dim(" Disable"),
            ]),
            Line::from(vec![
                Span::raw("  "),
                span_key("[v]"),
                span_dim(" Edit  "),
                span_key("[r]"),
                span_dim(" Refresh  "),
                span_key("[R]"),
                span_dim(" Reload  "),
                span_key("[f]"),
                span_dim(" Filter  "),
                span_key("[/]"),
                span_dim(" Search  "),
                span_key("[?]"),
                span_dim(" Help  "),
                span_key("[q]"),
                span_dim(" Quit"),
            ]),
        ]
    };

    f.render_widget(
        Paragraph::new(footer_lines).block(
            Block::default()
                .borders(Borders::ALL)
                .border_style(Style::default().fg(Color::DarkGray)),
        ),
        layout[2],
    );

    // ── Status bar ────────────────────────────────────────────────────────
    let status_line = match status_info {
        Some((text, color)) => Line::from(vec![
            Span::styled(" ● ", Style::default().fg(color)),
            Span::styled(text, Style::default().fg(color)),
        ]),
        None => Line::from(Span::styled(" Ready", Style::default().fg(Color::DarkGray))),
    };
    f.render_widget(Paragraph::new(status_line), layout[3]);

    // ── Help popup ────────────────────────────────────────────────────────
    if is_help {
        let area = centered_rect(64, 78, size);
        f.render_widget(Clear, area);

        let help: Vec<Line> = vec![
            Line::from(Span::styled(
                " Navigation",
                Style::default().fg(Color::Yellow).add_modifier(Modifier::BOLD),
            )),
            Line::from(vec![
                Span::styled("  ↑ ↓ / j k  ", Style::default().fg(Color::Cyan)),
                Span::raw("Move through profiles"),
            ]),
            Line::from(""),
            Line::from(Span::styled(
                " Mode Changes",
                Style::default().fg(Color::Yellow).add_modifier(Modifier::BOLD),
            )),
            Line::from(vec![
                Span::styled("  e  ", Style::default().fg(Color::Green).add_modifier(Modifier::BOLD)),
                Span::raw("Set selected profile to "),
                Span::styled("Enforce", Style::default().fg(Color::Green)),
            ]),
            Line::from(vec![
                Span::styled("  c  ", Style::default().fg(Color::Yellow).add_modifier(Modifier::BOLD)),
                Span::raw("Set selected profile to "),
                Span::styled("Complain", Style::default().fg(Color::Yellow)),
            ]),
            Line::from(vec![
                Span::styled("  a  ", Style::default().fg(Color::Cyan).add_modifier(Modifier::BOLD)),
                Span::raw("Set selected profile to "),
                Span::styled("Audit", Style::default().fg(Color::Cyan)),
            ]),
            Line::from(vec![
                Span::styled("  d  ", Style::default().fg(Color::DarkGray).add_modifier(Modifier::BOLD)),
                Span::raw("Disable selected profile"),
            ]),
            Line::from(""),
            Line::from(Span::styled(
                " Other Actions",
                Style::default().fg(Color::Yellow).add_modifier(Modifier::BOLD),
            )),
            Line::from(vec![
                Span::styled("  v  ", Style::default().fg(Color::Magenta).add_modifier(Modifier::BOLD)),
                Span::raw("Edit profile config in vim (then reloads AppArmor)"),
            ]),
            Line::from(vec![
                Span::styled("  r  ", Style::default().fg(Color::White)),
                Span::raw("Refresh profile list from aa-status"),
            ]),
            Line::from(vec![
                Span::styled("  R  ", Style::default().fg(Color::White)),
                Span::raw("Reload AppArmor service (systemctl reload apparmor)"),
            ]),
            Line::from(""),
            Line::from(Span::styled(
                " Filtering & Search",
                Style::default().fg(Color::Yellow).add_modifier(Modifier::BOLD),
            )),
            Line::from(vec![
                Span::styled("  f  ", Style::default().fg(Color::Yellow).add_modifier(Modifier::BOLD)),
                Span::raw("Cycle mode filter: All → Enforce → Complain → Audit → Disable → Kill"),
            ]),
            Line::from(vec![
                Span::styled("  /  ", Style::default().fg(Color::Yellow).add_modifier(Modifier::BOLD)),
                Span::raw("Search profiles by name (type to filter live)"),
            ]),
            Line::from(vec![
                Span::styled("  Esc  ", Style::default().fg(Color::White)),
                Span::raw("Clear search and filter"),
            ]),
            Line::from(""),
            Line::from(vec![
                Span::styled("  ? / any key  ", Style::default().fg(Color::White)),
                Span::styled("Close this help panel", Style::default().fg(Color::DarkGray)),
            ]),
            Line::from(vec![
                Span::styled("  q  ", Style::default().fg(Color::Red).add_modifier(Modifier::BOLD)),
                Span::raw("Quit"),
            ]),
            Line::from(""),
            Line::from(vec![
                Span::styled(
                    " Color coding: ",
                    Style::default().fg(Color::DarkGray),
                ),
                Span::styled("ENFORCE ", Style::default().fg(Color::Green)),
                Span::styled("COMPLAIN ", Style::default().fg(Color::Yellow)),
                Span::styled("AUDIT ", Style::default().fg(Color::Cyan)),
                Span::styled("DISABLE ", Style::default().fg(Color::DarkGray)),
                Span::styled("KILL", Style::default().fg(Color::Red)),
            ]),
        ];

        f.render_widget(
            Paragraph::new(help)
                .block(
                    Block::default()
                        .title(" Help — Keyboard Shortcuts ")
                        .borders(Borders::ALL)
                        .border_style(Style::default().fg(Color::Yellow))
                        .title_style(
                            Style::default()
                                .fg(Color::Yellow)
                                .add_modifier(Modifier::BOLD),
                        ),
                )
                .wrap(Wrap { trim: false }),
            area,
        );
    }
}

// ── Entry point ──────────────────────────────────────────────────────────────

fn main() -> Result<()> {
    enable_raw_mode()?;
    let mut stdout = io::stdout();
    execute!(stdout, EnterAlternateScreen)?;
    let backend = CrosstermBackend::new(stdout);
    let mut terminal = Terminal::new(backend)?;

    let mut app = App::new();
    match app.load_profiles() {
        Ok(_) => app.set_status(
            format!("Loaded {} profiles", app.profiles.len()),
            Color::Green,
        ),
        Err(e) => app.set_status(format!("Error: {}", e), Color::Red),
    }
    if !app.filtered.is_empty() {
        app.list_state.select(Some(0));
    }

    loop {
        app.tick();
        terminal.draw(|f| render(f, &mut app))?;

        if event::poll(Duration::from_millis(100))? {
            if let Event::Key(key) = event::read()? {
                match app.input_state {
                    InputState::Help => {
                        app.input_state = InputState::Normal;
                    }
                    InputState::Searching => match key.code {
                        KeyCode::Esc => {
                            app.search.clear();
                            app.apply_filter();
                            app.input_state = InputState::Normal;
                        }
                        KeyCode::Enter => {
                            app.input_state = InputState::Normal;
                        }
                        KeyCode::Backspace => {
                            app.search.pop();
                            app.apply_filter();
                        }
                        KeyCode::Char(c) => {
                            app.search.push(c);
                            app.apply_filter();
                        }
                        _ => {}
                    },
                    InputState::Normal => match key.code {
                        KeyCode::Char('q') => break,
                        KeyCode::Char('?') => app.input_state = InputState::Help,
                        KeyCode::Char('/') => app.input_state = InputState::Searching,
                        KeyCode::Char('f') => app.cycle_filter(),
                        KeyCode::Esc => {
                            app.search.clear();
                            app.filter = ModeFilter::All;
                            app.apply_filter();
                            app.set_status("Filter and search cleared".into(), Color::DarkGray);
                        }
                        KeyCode::Down | KeyCode::Char('j') => app.next(),
                        KeyCode::Up | KeyCode::Char('k') => app.previous(),
                        KeyCode::Char('e') => {
                            if let Err(e) = app.change_mode(ProfileMode::Enforce) {
                                app.set_status(format!("Error: {}", e), Color::Red);
                            }
                        }
                        KeyCode::Char('c') => {
                            if let Err(e) = app.change_mode(ProfileMode::Complain) {
                                app.set_status(format!("Error: {}", e), Color::Red);
                            }
                        }
                        KeyCode::Char('a') => {
                            if let Err(e) = app.change_mode(ProfileMode::Audit) {
                                app.set_status(format!("Error: {}", e), Color::Red);
                            }
                        }
                        KeyCode::Char('d') => {
                            if let Err(e) = app.change_mode(ProfileMode::Disable) {
                                app.set_status(format!("Error: {}", e), Color::Red);
                            }
                        }
                        KeyCode::Char('r') => match app.load_profiles() {
                            Ok(_) => app.set_status(
                                format!("Refreshed — {} profiles", app.profiles.len()),
                                Color::Green,
                            ),
                            Err(e) => app.set_status(format!("Error: {}", e), Color::Red),
                        },
                        KeyCode::Char('R') => {
                            if let Err(e) = app.reload_apparmor() {
                                app.set_status(format!("Error: {}", e), Color::Red);
                            }
                        }
                        KeyCode::Char('v') => {
                            if let Err(e) = app.edit_profile() {
                                app.set_status(format!("Error: {}", e), Color::Red);
                            }
                        }
                        _ => {}
                    },
                }
            }
        }
    }

    disable_raw_mode()?;
    execute!(terminal.backend_mut(), LeaveAlternateScreen)?;
    terminal.show_cursor()?;
    Ok(())
}
