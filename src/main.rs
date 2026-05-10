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

// ── Tab ──────────────────────────────────────────────────────────────────────

#[derive(Clone, Copy, PartialEq)]
enum Tab { Profiles, Denials, Processes }

impl Tab {
    fn next(self) -> Self {
        match self { Self::Profiles => Self::Denials, Self::Denials => Self::Processes, Self::Processes => Self::Profiles }
    }
    fn prev(self) -> Self {
        match self { Self::Profiles => Self::Processes, Self::Denials => Self::Profiles, Self::Processes => Self::Denials }
    }
    fn index(self) -> usize {
        match self { Self::Profiles => 0, Self::Denials => 1, Self::Processes => 2 }
    }
}

// ── Profile mode ─────────────────────────────────────────────────────────────

#[derive(Clone, Copy, PartialEq)]
enum ProfileMode { Enforce, Complain, Audit, Disable, Kill }

impl ProfileMode {
    fn label(self) -> &'static str {
        match self { Self::Enforce => "ENFORCE", Self::Complain => "COMPLAIN", Self::Audit => "AUDIT", Self::Disable => "DISABLE", Self::Kill => "KILL" }
    }
    fn color(self) -> Color {
        match self { Self::Enforce => Color::Green, Self::Complain => Color::Yellow, Self::Audit => Color::Cyan, Self::Disable => Color::DarkGray, Self::Kill => Color::Red }
    }
    fn aa_cmd(self) -> Option<&'static str> {
        match self { Self::Enforce => Some("aa-enforce"), Self::Complain => Some("aa-complain"), Self::Audit => Some("aa-audit"), Self::Disable => Some("aa-disable"), Self::Kill => None }
    }
}

// ── Mode filter ───────────────────────────────────────────────────────────────

#[derive(Clone, Copy, PartialEq)]
enum ModeFilter { All, Enforce, Complain, Audit, Disable, Kill }

impl ModeFilter {
    fn next(self) -> Self {
        match self { Self::All => Self::Enforce, Self::Enforce => Self::Complain, Self::Complain => Self::Audit, Self::Audit => Self::Disable, Self::Disable => Self::Kill, Self::Kill => Self::All }
    }
    fn label(self) -> &'static str {
        match self { Self::All => "All", Self::Enforce => "Enforce", Self::Complain => "Complain", Self::Audit => "Audit", Self::Disable => "Disable", Self::Kill => "Kill" }
    }
    fn matches(self, m: ProfileMode) -> bool {
        match self { Self::All => true, Self::Enforce => m == ProfileMode::Enforce, Self::Complain => m == ProfileMode::Complain, Self::Audit => m == ProfileMode::Audit, Self::Disable => m == ProfileMode::Disable, Self::Kill => m == ProfileMode::Kill }
    }
}

// ── UI state ──────────────────────────────────────────────────────────────────

#[derive(PartialEq)]
enum InputState { Normal, Searching, Help }

// ── Data ──────────────────────────────────────────────────────────────────────

struct StatusMsg { text: String, color: Color, born: Instant }

struct DenialEntry {
    timestamp: String,
    decision: String,
    profile: String,
    operation: String,
    resource: String,
    comm: String,
    pid: String,
    requested: String,
    denied: String,
}

impl DenialEntry {
    fn color(&self) -> Color {
        match self.decision.as_str() { "DENIED" => Color::Red, "ALLOWED" => Color::Green, "AUDIT" => Color::Cyan, _ => Color::DarkGray }
    }
    fn short_resource(&self) -> &str {
        if self.resource.len() > 38 { self.resource.rsplit('/').next().unwrap_or(&self.resource) } else { &self.resource }
    }
}

struct ProcessEntry {
    pids: Vec<u32>,
    comm: String,
    profile: String,
    mode: ProfileMode,
}

// ── App ───────────────────────────────────────────────────────────────────────

struct App {
    tab: Tab,
    // Profiles
    profiles: Vec<(String, ProfileMode)>,
    filtered: Vec<usize>,
    profiles_state: ListState,
    filter: ModeFilter,
    search: String,
    // Denials
    denials: Vec<DenialEntry>,
    denials_state: ListState,
    denials_loaded: bool,
    // Processes
    processes: Vec<ProcessEntry>,
    processes_state: ListState,
    // UI
    input_state: InputState,
    status: Option<StatusMsg>,
}

impl App {
    fn new() -> Self {
        App {
            tab: Tab::Profiles,
            profiles: Vec::new(), filtered: Vec::new(), profiles_state: ListState::default(),
            filter: ModeFilter::All, search: String::new(),
            denials: Vec::new(), denials_state: ListState::default(), denials_loaded: false,
            processes: Vec::new(), processes_state: ListState::default(),
            input_state: InputState::Normal, status: None,
        }
    }

    fn set_status(&mut self, text: String, color: Color) {
        self.status = Some(StatusMsg { text, color, born: Instant::now() });
    }

    fn tick(&mut self) {
        if self.status.as_ref().map(|s| s.born.elapsed() > Duration::from_secs(5)).unwrap_or(false) {
            self.status = None;
        }
    }

    fn apply_filter(&mut self) {
        let q = self.search.to_lowercase();
        let f = self.filter;
        self.filtered = self.profiles.iter().enumerate()
            .filter(|(_, (n, m))| f.matches(*m) && (q.is_empty() || n.to_lowercase().contains(&q)))
            .map(|(i, _)| i).collect();
        if self.filtered.is_empty() {
            self.profiles_state.select(None);
        } else {
            let cur = self.profiles_state.selected().unwrap_or(0);
            self.profiles_state.select(Some(cur.min(self.filtered.len() - 1)));
        }
    }

    fn load_all(&mut self) -> Result<()> {
        let out = Command::new("aa-status").output()
            .context("Failed to run aa-status. Is apparmor-utils installed?")?;
        if !out.status.success() {
            return Err(anyhow::anyhow!("aa-status failed — run as root?"));
        }
        let stdout = String::from_utf8_lossy(&out.stdout).into_owned();
        self.profiles.clear();
        self.processes.clear();
        let mut mode: Option<ProfileMode> = None;

        for line in stdout.lines() {
            let t = line.trim();
            if t.contains("are in enforce mode") { mode = Some(ProfileMode::Enforce); continue; }
            else if t.contains("are in complain mode") { mode = Some(ProfileMode::Complain); continue; }
            else if t.contains("are in kill mode") { mode = Some(ProfileMode::Kill); continue; }
            else if t.contains("are in audit mode") { mode = Some(ProfileMode::Audit); continue; }
            else if t.contains("are unconfined") || t.contains("are in disabled mode") { mode = Some(ProfileMode::Disable); continue; }
            let Some(m) = mode else { continue };
            if t.is_empty() || (!t.starts_with('/') && !t.starts_with('{')) { continue; }
            if t.contains('(') {
                if let (Some(op), Some(cl)) = (t.find('('), t.rfind(')')) {
                    let path = t[..op].trim().to_string();
                    let pids = t[op+1..cl].split_whitespace().filter_map(|s| s.parse().ok()).collect();
                    let comm = path.rsplit('/').next().unwrap_or(&path).to_string();
                    self.processes.push(ProcessEntry { pids, comm, profile: path, mode: m });
                }
            } else {
                self.profiles.push((t.to_string(), m));
            }
        }
        self.profiles.sort_by(|a, b| a.0.cmp(&b.0));
        self.apply_filter();
        if !self.filtered.is_empty() && self.profiles_state.selected().is_none() {
            self.profiles_state.select(Some(0));
        }
        if !self.processes.is_empty() && self.processes_state.selected().is_none() {
            self.processes_state.select(Some(0));
        }
        Ok(())
    }

    fn load_denials(&mut self) -> Result<()> {
        // Try journalctl kernel messages first
        let raw = Command::new("journalctl")
            .args(["-k", "--no-pager", "-n", "600", "-o", "short-iso"])
            .output()
            .ok()
            .filter(|o| o.status.success())
            .map(|o| String::from_utf8_lossy(&o.stdout).into_owned());

        // Fallback to dmesg
        let raw = match raw {
            Some(s) if s.to_lowercase().contains("apparmor=") => s,
            _ => Command::new("dmesg").output()
                .map(|o| String::from_utf8_lossy(&o.stdout).into_owned())
                .unwrap_or_default(),
        };

        self.denials.clear();
        for line in raw.lines() {
            if !line.to_lowercase().contains("apparmor=") { continue; }
            if let Some(e) = parse_denial(line) { self.denials.push(e); }
        }
        self.denials.reverse(); // newest first
        self.denials_loaded = true;
        if self.denials.is_empty() {
            self.denials_state.select(None);
        } else if self.denials_state.selected().is_none() {
            self.denials_state.select(Some(0));
        }
        Ok(())
    }

    fn switch_tab(&mut self, tab: Tab) {
        self.input_state = InputState::Normal;
        self.tab = tab;
        if tab == Tab::Denials && !self.denials_loaded {
            match self.load_denials() {
                Ok(_) => {
                    let n = self.denials.len();
                    if n == 0 { self.set_status("No AppArmor events found in log".into(), Color::DarkGray); }
                    else { self.set_status(format!("Loaded {} log entries", n), Color::Green); }
                }
                Err(e) => self.set_status(format!("Error: {}", e), Color::Red),
            }
        }
    }

    fn next(&mut self) {
        match self.tab {
            Tab::Profiles => list_next(&mut self.profiles_state, self.filtered.len()),
            Tab::Denials  => list_next(&mut self.denials_state, self.denials.len()),
            Tab::Processes => list_next(&mut self.processes_state, self.processes.len()),
        }
    }

    fn previous(&mut self) {
        match self.tab {
            Tab::Profiles  => list_prev(&mut self.profiles_state, self.filtered.len()),
            Tab::Denials   => list_prev(&mut self.denials_state, self.denials.len()),
            Tab::Processes => list_prev(&mut self.processes_state, self.processes.len()),
        }
    }

    fn selected_profile(&self) -> Option<(String, ProfileMode)> {
        self.profiles_state.selected()
            .and_then(|fi| self.filtered.get(fi))
            .and_then(|&idx| self.profiles.get(idx))
            .map(|(n, m)| (n.clone(), *m))
    }

    fn change_mode(&mut self, new: ProfileMode) -> Result<()> {
        let (name, _) = match self.selected_profile() { Some(x) => x, None => return Ok(()) };
        let cmd = match new.aa_cmd() { Some(c) => c, None => return Ok(()) };
        let ok = Command::new("sudo").args([cmd, &name]).status()
            .with_context(|| format!("Failed to run {}", cmd))?.success();
        if ok {
            let label = new.label().to_owned();
            self.load_all()?;
            self.set_status(format!("{} → {}", name, label), Color::Green);
        } else {
            self.set_status(format!("{} failed — check sudo permissions", cmd), Color::Red);
        }
        Ok(())
    }

    fn reload_apparmor(&mut self) -> Result<()> {
        let ok = Command::new("sudo").args(["systemctl", "reload", "apparmor"]).status()
            .context("Failed to reload AppArmor service")?.success();
        if ok { self.load_all()?; self.set_status("AppArmor service reloaded".into(), Color::Green); }
        else { self.set_status("Reload failed — check systemd logs".into(), Color::Red); }
        Ok(())
    }

    fn edit_profile(&mut self) -> Result<()> {
        let (name, _) = match self.selected_profile() { Some(x) => x, None => return Ok(()) };
        let path = Self::config_path(&name);
        Command::new("sudo").args([find_editor(), &path]).status()?;
        self.reload_apparmor()
    }

    fn cycle_filter(&mut self) {
        self.filter = self.filter.next();
        self.apply_filter();
        let l = self.filter.label().to_owned();
        self.set_status(format!("Filter: {}", l), Color::Cyan);
    }

    fn config_path(name: &str) -> String {
        if name.starts_with('/') { format!("/etc/apparmor.d/{}", name[1..].replace('/', ".")) }
        else { format!("/etc/apparmor.d/{}", name) }
    }
}

// ── Helpers ───────────────────────────────────────────────────────────────────

fn find_editor() -> &'static str {
    if std::path::Path::new("/usr/bin/nano").exists() || std::path::Path::new("/bin/nano").exists() { "nano" } else { "vim" }
}

fn kv(line: &str, key: &str) -> String {
    let quoted = format!("{}=\"", key);
    if let Some(s) = line.find(&quoted) {
        let rest = &line[s + quoted.len()..];
        if let Some(e) = rest.find('"') { return rest[..e].to_string(); }
    }
    let bare = format!("{}=", key);
    if let Some(s) = line.find(&bare) {
        let rest = &line[s + bare.len()..];
        let e = rest.find(|c: char| c.is_whitespace()).unwrap_or(rest.len());
        return rest[..e].to_string();
    }
    String::new()
}

fn parse_denial(line: &str) -> Option<DenialEntry> {
    let decision = kv(line, "apparmor");
    if decision.is_empty() { return None; }
    let timestamp = line.split_whitespace().next().unwrap_or("").to_string();
    Some(DenialEntry {
        timestamp, decision,
        profile: kv(line, "profile"), operation: kv(line, "operation"),
        resource: kv(line, "name"), comm: kv(line, "comm"),
        pid: kv(line, "pid"), requested: kv(line, "requested_mask"),
        denied: kv(line, "denied_mask"),
    })
}

fn list_next(state: &mut ListState, len: usize) {
    if len == 0 { return; }
    let i = state.selected().map_or(0, |i| if i >= len - 1 { 0 } else { i + 1 });
    state.select(Some(i));
}

fn list_prev(state: &mut ListState, len: usize) {
    if len == 0 { return; }
    let i = state.selected().map_or(0, |i| if i == 0 { len - 1 } else { i - 1 });
    state.select(Some(i));
}

fn centered_rect(px: u16, py: u16, r: Rect) -> Rect {
    let v = Layout::default().direction(Direction::Vertical)
        .constraints([Constraint::Percentage((100-py)/2), Constraint::Percentage(py), Constraint::Percentage((100-py)/2)])
        .split(r);
    Layout::default().direction(Direction::Horizontal)
        .constraints([Constraint::Percentage((100-px)/2), Constraint::Percentage(px), Constraint::Percentage((100-px)/2)])
        .split(v[1])[1]
}

fn sk(key: &'static str) -> Span<'static> {
    Span::styled(key, Style::default().fg(Color::Yellow).add_modifier(Modifier::BOLD))
}
fn sd(text: &'static str) -> Span<'static> {
    Span::styled(text, Style::default().fg(Color::DarkGray))
}

// ── Render ────────────────────────────────────────────────────────────────────

fn render(f: &mut Frame, app: &mut App) {
    let size = f.area();
    let tab = app.tab;
    let is_help = app.input_state == InputState::Help;
    let is_searching = app.input_state == InputState::Searching;

    let layout = Layout::default().direction(Direction::Vertical)
        .constraints([Constraint::Length(3), Constraint::Min(5), Constraint::Length(4), Constraint::Length(1)])
        .split(size);

    // ── Tab bar / header ──────────────────────────────────────────────────
    let tabs_row = {
        let names = ["Profiles", "Denials", "Processes"];
        let mut spans: Vec<Span> = vec![Span::raw("  ")];
        for (i, name) in names.iter().enumerate() {
            let label = format!("[{}] {} ", i + 1, name);
            if i == tab.index() {
                spans.push(Span::styled(label, Style::default().fg(Color::Black).bg(Color::Cyan).add_modifier(Modifier::BOLD)));
            } else {
                spans.push(Span::styled(label, Style::default().fg(Color::DarkGray)));
            }
            spans.push(Span::raw("  "));
        }
        Line::from(spans)
    };

    let stats_row: Line = match tab {
        Tab::Profiles => {
            let search_span: Span = if !app.search.is_empty() {
                Span::styled(format!("  │  \"{}\"", app.search), Style::default().fg(Color::Magenta))
            } else { Span::raw("") };
            Line::from(vec![
                Span::raw("  "),
                Span::styled(format!("{} profiles", app.profiles.len()), Style::default().fg(Color::Cyan)),
                Span::styled("  │  Filter: ", Style::default().fg(Color::DarkGray)),
                Span::styled(app.filter.label().to_owned(), Style::default().fg(Color::Yellow)),
                Span::styled(format!("  ({} shown)", app.filtered.len()), Style::default().fg(Color::DarkGray)),
                search_span,
            ])
        }
        Tab::Denials => Line::from(vec![
            Span::raw("  "),
            Span::styled(format!("{} entries", app.denials.len()), Style::default().fg(Color::Cyan)),
            Span::styled("  │  source: journalctl -k / dmesg", Style::default().fg(Color::DarkGray)),
        ]),
        Tab::Processes => Line::from(vec![
            Span::raw("  "),
            Span::styled(format!("{} confined processes", app.processes.len()), Style::default().fg(Color::Cyan)),
        ]),
    };

    f.render_widget(
        Paragraph::new(vec![tabs_row, stats_row]).block(
            Block::default()
                .title(format!(" AppArmor Profile Manager  v{} ", VERSION))
                .borders(Borders::ALL)
                .border_style(Style::default().fg(Color::Blue))
                .title_style(Style::default().fg(Color::White).add_modifier(Modifier::BOLD)),
        ),
        layout[0],
    );

    // ── Content ───────────────────────────────────────────────────────────
    match tab {
        Tab::Profiles  => render_profiles(f, app, layout[1]),
        Tab::Denials   => render_denials(f, app, layout[1]),
        Tab::Processes => render_processes(f, app, layout[1]),
    }

    // ── Footer ────────────────────────────────────────────────────────────
    let footer: Vec<Line> = if is_searching {
        vec![
            Line::from(""),
            Line::from(vec![Span::raw("  Type to filter  "), sk("[Backspace]"), Span::raw(" delete  "), sk("[Enter/Esc]"), Span::raw(" done")]),
            Line::from(""),
        ]
    } else {
        match tab {
            Tab::Profiles => vec![
                Line::from(vec![Span::raw("  "), sk("[↑↓/jk]"), sd(" Navigate  "), sk("[e]"), sd(" Enforce  "), sk("[c]"), sd(" Complain  "), sk("[a]"), sd(" Audit  "), sk("[d]"), sd(" Disable  "), sk("[v]"), sd(" Edit")]),
                Line::from(vec![Span::raw("  "), sk("[r]"), sd(" Refresh  "), sk("[R]"), sd(" Reload svc  "), sk("[f]"), sd(" Filter  "), sk("[/]"), sd(" Search  "), sk("[Tab/←→]"), sd(" Tabs  "), sk("[?]"), sd(" Help  "), sk("[q]"), sd(" Quit")]),
            ],
            Tab::Denials => vec![
                Line::from(vec![Span::raw("  "), sk("[↑↓/jk]"), sd(" Navigate  "), sk("[r]"), sd(" Refresh  "), sk("[Tab/←→]"), sd(" Tabs  "), sk("[?]"), sd(" Help  "), sk("[q]"), sd(" Quit")]),
                Line::from(vec![Span::raw("  "), sd("AppArmor audit events — DENIED/ALLOWED/AUDIT from journalctl or dmesg")]),
            ],
            Tab::Processes => vec![
                Line::from(vec![Span::raw("  "), sk("[↑↓/jk]"), sd(" Navigate  "), sk("[r]"), sd(" Refresh  "), sk("[Tab/←→]"), sd(" Tabs  "), sk("[?]"), sd(" Help  "), sk("[q]"), sd(" Quit")]),
                Line::from(vec![Span::raw("  "), sd("Currently running processes with an active AppArmor profile")]),
            ],
        }
    };

    f.render_widget(
        Paragraph::new(footer).block(Block::default().borders(Borders::ALL).border_style(Style::default().fg(Color::DarkGray))),
        layout[2],
    );

    // ── Status bar ────────────────────────────────────────────────────────
    let status_line = match &app.status {
        Some(s) => Line::from(vec![
            Span::styled(" ● ", Style::default().fg(s.color)),
            Span::styled(s.text.clone(), Style::default().fg(s.color)),
        ]),
        None => Line::from(Span::styled(" Ready", Style::default().fg(Color::DarkGray))),
    };
    f.render_widget(Paragraph::new(status_line), layout[3]);

    // ── Help overlay ──────────────────────────────────────────────────────
    if is_help { render_help(f, size); }
}

// ── Profiles tab ──────────────────────────────────────────────────────────────

fn render_profiles(f: &mut Frame, app: &mut App, area: Rect) {
    let chunks = Layout::default().direction(Direction::Horizontal)
        .constraints([Constraint::Percentage(60), Constraint::Percentage(40)]).split(area);

    let is_searching = app.input_state == InputState::Searching;
    let search = app.search.clone();
    let shown = app.filtered.len();
    let total = app.profiles.len();

    let items: Vec<ListItem> = app.filtered.iter().map(|&idx| {
        let (name, mode) = &app.profiles[idx];
        ListItem::new(Line::from(vec![
            Span::raw(" "),
            Span::styled(name.clone(), Style::default().fg(Color::White)),
            Span::raw("  "),
            Span::styled(format!("[{}]", mode.label()), Style::default().fg(mode.color()).add_modifier(Modifier::BOLD)),
        ]))
    }).collect();

    let title = if is_searching { format!(" Profiles — \"{}\" ({}/{}) ", search, shown, total) }
                else { format!(" Profiles ({}/{}) ", shown, total) };

    // Snapshot selected before mutable render call
    let sel: Option<(String, ProfileMode)> = app.profiles_state.selected()
        .and_then(|fi| app.filtered.get(fi))
        .and_then(|&idx| app.profiles.get(idx))
        .map(|(n, m)| (n.clone(), *m));

    f.render_stateful_widget(
        List::new(items)
            .block(Block::default().title(title).borders(Borders::ALL)
                .border_style(Style::default().fg(Color::Blue))
                .title_style(Style::default().fg(Color::Cyan).add_modifier(Modifier::BOLD)))
            .highlight_style(Style::default().bg(Color::DarkGray).add_modifier(Modifier::BOLD))
            .highlight_symbol("▶ "),
        chunks[0], &mut app.profiles_state,
    );

    let editor = find_editor();
    let detail: Vec<Line> = match sel {
        Some((ref name, mode)) => {
            let cfg = App::config_path(name);
            vec![
                Line::from(vec![Span::styled(" Mode   ", Style::default().fg(Color::DarkGray)), Span::styled(mode.label(), Style::default().fg(mode.color()).add_modifier(Modifier::BOLD))]),
                Line::from(""),
                Line::from(Span::styled(" Profile", Style::default().fg(Color::DarkGray))),
                Line::from(Span::styled(format!(" {}", name), Style::default().fg(Color::White))),
                Line::from(""),
                Line::from(Span::styled(" Config ", Style::default().fg(Color::DarkGray))),
                Line::from(Span::styled(format!(" {}", cfg), Style::default().fg(Color::Cyan))),
                Line::from(""),
                Line::from(Span::styled(" ─────────────────────", Style::default().fg(Color::DarkGray))),
                Line::from(""),
                Line::from(Span::styled(" Set mode:", Style::default().fg(Color::DarkGray))),
                Line::from(vec![sk(" [e]"), Span::styled(" Enforce   ", Style::default().fg(Color::White)), sk("[c]"), Span::styled(" Complain", Style::default().fg(Color::White))]),
                Line::from(vec![sk(" [a]"), Span::styled(" Audit     ", Style::default().fg(Color::White)), sk("[d]"), Span::styled(" Disable", Style::default().fg(Color::White))]),
                Line::from(""),
                Line::from(vec![sk(" [v]"), Span::styled(format!(" Edit in {}", editor), Style::default().fg(Color::White))]),
            ]
        }
        None => vec![
            Line::from(""),
            Line::from(Span::styled(" No profile selected", Style::default().fg(Color::DarkGray))),
            Line::from(""),
            Line::from(Span::styled(" Use ↑↓ or j/k to navigate", Style::default().fg(Color::DarkGray))),
        ],
    };

    f.render_widget(
        Paragraph::new(detail)
            .block(Block::default().title(" Details ").borders(Borders::ALL)
                .border_style(Style::default().fg(Color::Blue))
                .title_style(Style::default().fg(Color::Cyan).add_modifier(Modifier::BOLD)))
            .wrap(Wrap { trim: false }),
        chunks[1],
    );
}

// ── Denials tab ───────────────────────────────────────────────────────────────

fn render_denials(f: &mut Frame, app: &mut App, area: Rect) {
    let chunks = Layout::default().direction(Direction::Horizontal)
        .constraints([Constraint::Percentage(60), Constraint::Percentage(40)]).split(area);

    let items: Vec<ListItem> = app.denials.iter().map(|d| {
        ListItem::new(Line::from(vec![
            Span::raw(" "),
            Span::styled(format!("[{:>7}]", d.decision), Style::default().fg(d.color()).add_modifier(Modifier::BOLD)),
            Span::raw("  "),
            Span::styled(format!("{:<16}", if d.comm.is_empty() { "?" } else { &d.comm }), Style::default().fg(Color::White)),
            Span::raw("  "),
            Span::styled(format!("{:<10}", if d.operation.is_empty() { "?" } else { &d.operation }), Style::default().fg(Color::Yellow)),
            Span::raw("  "),
            Span::styled(d.short_resource().to_string(), Style::default().fg(Color::DarkGray)),
        ]))
    }).collect();

    let sel_idx = app.denials_state.selected();
    let sel: Option<&DenialEntry> = sel_idx.and_then(|i| app.denials.get(i));
    // Clone what we need before mutable borrow
    let detail_data: Option<(String,String,String,String,String,String,String,String,String,Color)> = sel.map(|d| (
        d.timestamp.clone(), d.decision.clone(), d.profile.clone(),
        d.operation.clone(), d.resource.clone(), d.comm.clone(),
        d.pid.clone(), d.requested.clone(), d.denied.clone(), d.color(),
    ));

    f.render_stateful_widget(
        List::new(items)
            .block(Block::default().title(format!(" AppArmor Log Events ({}) ", app.denials.len())).borders(Borders::ALL)
                .border_style(Style::default().fg(Color::Blue))
                .title_style(Style::default().fg(Color::Cyan).add_modifier(Modifier::BOLD)))
            .highlight_style(Style::default().bg(Color::DarkGray).add_modifier(Modifier::BOLD))
            .highlight_symbol("▶ "),
        chunks[0], &mut app.denials_state,
    );

    let detail: Vec<Line> = match detail_data {
        Some((ts, decision, profile, operation, resource, comm, pid, req, denied, col)) => {
            let short_prof = profile.rsplit('/').next().unwrap_or(&profile).to_string();
            vec![
                Line::from(vec![Span::styled(" Decision  ", Style::default().fg(Color::DarkGray)), Span::styled(decision, Style::default().fg(col).add_modifier(Modifier::BOLD))]),
                Line::from(""),
                Line::from(vec![Span::styled(" Time      ", Style::default().fg(Color::DarkGray)), Span::styled(ts, Style::default().fg(Color::White))]),
                Line::from(""),
                Line::from(vec![Span::styled(" Process   ", Style::default().fg(Color::DarkGray)), Span::styled(format!("{} (PID {})", comm, pid), Style::default().fg(Color::White))]),
                Line::from(""),
                Line::from(vec![Span::styled(" Operation ", Style::default().fg(Color::DarkGray)), Span::styled(operation, Style::default().fg(Color::Yellow))]),
                Line::from(""),
                Line::from(Span::styled(" Resource  ", Style::default().fg(Color::DarkGray))),
                Line::from(Span::styled(format!(" {}", resource), Style::default().fg(Color::Cyan))),
                Line::from(""),
                Line::from(vec![Span::styled(" Profile   ", Style::default().fg(Color::DarkGray)), Span::styled(short_prof, Style::default().fg(Color::White))]),
                Line::from(""),
                Line::from(vec![
                    Span::styled(" Mask      ", Style::default().fg(Color::DarkGray)),
                    Span::styled("req=", Style::default().fg(Color::DarkGray)),
                    Span::styled(req, Style::default().fg(Color::Yellow)),
                    Span::raw("  "),
                    Span::styled("denied=", Style::default().fg(Color::DarkGray)),
                    Span::styled(denied, Style::default().fg(Color::Red)),
                ]),
                Line::from(""),
                Line::from(Span::styled(" ─────────────────────", Style::default().fg(Color::DarkGray))),
                Line::from(""),
                Line::from(Span::styled(" To fix:", Style::default().fg(Color::DarkGray))),
                Line::from(Span::styled("  1. Switch profile → Complain", Style::default().fg(Color::White))),
                Line::from(Span::styled("  2. Reproduce the action", Style::default().fg(Color::White))),
                Line::from(Span::styled("  3. Run sudo aa-logprof", Style::default().fg(Color::Cyan))),
            ]
        }
        None => {
            if app.denials.is_empty() {
                vec![
                    Line::from(""),
                    Line::from(Span::styled(" No AppArmor events found", Style::default().fg(Color::DarkGray))),
                    Line::from(""),
                    Line::from(Span::styled(" System may be clean, or", Style::default().fg(Color::DarkGray))),
                    Line::from(Span::styled(" log rotation cleared entries.", Style::default().fg(Color::DarkGray))),
                    Line::from(""),
                    Line::from(Span::styled(" Press [r] to refresh", Style::default().fg(Color::DarkGray))),
                ]
            } else {
                vec![Line::from(""), Line::from(Span::styled(" Select an entry", Style::default().fg(Color::DarkGray)))]
            }
        }
    };

    f.render_widget(
        Paragraph::new(detail)
            .block(Block::default().title(" Event Details ").borders(Borders::ALL)
                .border_style(Style::default().fg(Color::Blue))
                .title_style(Style::default().fg(Color::Cyan).add_modifier(Modifier::BOLD)))
            .wrap(Wrap { trim: false }),
        chunks[1],
    );
}

// ── Processes tab ─────────────────────────────────────────────────────────────

fn render_processes(f: &mut Frame, app: &mut App, area: Rect) {
    let chunks = Layout::default().direction(Direction::Horizontal)
        .constraints([Constraint::Percentage(60), Constraint::Percentage(40)]).split(area);

    let items: Vec<ListItem> = app.processes.iter().map(|p| {
        let pid_str = if p.pids.is_empty() { "?".to_string() }
            else { p.pids.iter().map(|id| id.to_string()).collect::<Vec<_>>().join(", ") };
        ListItem::new(Line::from(vec![
            Span::raw(" "),
            Span::styled(format!("PID {:>7}  ", pid_str), Style::default().fg(Color::DarkGray)),
            Span::styled(format!("{:<22}", p.comm), Style::default().fg(Color::White)),
            Span::styled(format!("[{}]", p.mode.label()), Style::default().fg(p.mode.color()).add_modifier(Modifier::BOLD)),
        ]))
    }).collect();

    let sel_data: Option<(Vec<u32>, String, String, ProfileMode)> = app.processes_state.selected()
        .and_then(|i| app.processes.get(i))
        .map(|p| (p.pids.clone(), p.comm.clone(), p.profile.clone(), p.mode));

    f.render_stateful_widget(
        List::new(items)
            .block(Block::default().title(format!(" Confined Processes ({}) ", app.processes.len())).borders(Borders::ALL)
                .border_style(Style::default().fg(Color::Blue))
                .title_style(Style::default().fg(Color::Cyan).add_modifier(Modifier::BOLD)))
            .highlight_style(Style::default().bg(Color::DarkGray).add_modifier(Modifier::BOLD))
            .highlight_symbol("▶ "),
        chunks[0], &mut app.processes_state,
    );

    let detail: Vec<Line> = match sel_data {
        Some((pids, comm, profile, mode)) => {
            let pid_str = if pids.is_empty() { "unknown".to_string() }
                else { pids.iter().map(|id| id.to_string()).collect::<Vec<_>>().join(", ") };
            vec![
                Line::from(vec![Span::styled(" Mode    ", Style::default().fg(Color::DarkGray)), Span::styled(mode.label(), Style::default().fg(mode.color()).add_modifier(Modifier::BOLD))]),
                Line::from(""),
                Line::from(vec![Span::styled(" Process ", Style::default().fg(Color::DarkGray)), Span::styled(comm, Style::default().fg(Color::White))]),
                Line::from(""),
                Line::from(vec![Span::styled(" PID(s)  ", Style::default().fg(Color::DarkGray)), Span::styled(pid_str, Style::default().fg(Color::Cyan))]),
                Line::from(""),
                Line::from(Span::styled(" Profile ", Style::default().fg(Color::DarkGray))),
                Line::from(Span::styled(format!(" {}", profile), Style::default().fg(Color::White))),
                Line::from(""),
                Line::from(Span::styled(" ─────────────────────", Style::default().fg(Color::DarkGray))),
                Line::from(""),
                Line::from(Span::styled(" Switch to [1] Profiles", Style::default().fg(Color::DarkGray))),
                Line::from(Span::styled(" tab to manage this profile", Style::default().fg(Color::DarkGray))),
            ]
        }
        None => {
            if app.processes.is_empty() {
                vec![
                    Line::from(""),
                    Line::from(Span::styled(" No confined processes", Style::default().fg(Color::DarkGray))),
                    Line::from(""),
                    Line::from(Span::styled(" Processes appear here when", Style::default().fg(Color::DarkGray))),
                    Line::from(Span::styled(" a matching profile is loaded", Style::default().fg(Color::DarkGray))),
                    Line::from(""),
                    Line::from(Span::styled(" Press [r] to refresh", Style::default().fg(Color::DarkGray))),
                ]
            } else {
                vec![Line::from(""), Line::from(Span::styled(" Select a process", Style::default().fg(Color::DarkGray)))]
            }
        }
    };

    f.render_widget(
        Paragraph::new(detail)
            .block(Block::default().title(" Process Details ").borders(Borders::ALL)
                .border_style(Style::default().fg(Color::Blue))
                .title_style(Style::default().fg(Color::Cyan).add_modifier(Modifier::BOLD)))
            .wrap(Wrap { trim: false }),
        chunks[1],
    );
}

// ── Help overlay ──────────────────────────────────────────────────────────────

fn render_help(f: &mut Frame, size: Rect) {
    let area = centered_rect(66, 84, size);
    f.render_widget(Clear, area);
    let editor = find_editor();
    let help: Vec<Line> = vec![
        Line::from(Span::styled(" Tabs", Style::default().fg(Color::Yellow).add_modifier(Modifier::BOLD))),
        Line::from(vec![Span::styled("  1 / 2 / 3  ", Style::default().fg(Color::Cyan)), Span::raw("Jump to Profiles / Denials / Processes")]),
        Line::from(vec![Span::styled("  Tab / ← →  ", Style::default().fg(Color::Cyan)), Span::raw("Cycle between tabs")]),
        Line::from(""),
        Line::from(Span::styled(" Navigation (all tabs)", Style::default().fg(Color::Yellow).add_modifier(Modifier::BOLD))),
        Line::from(vec![Span::styled("  ↑↓ / j k  ", Style::default().fg(Color::Cyan)), Span::raw("Move through list")]),
        Line::from(""),
        Line::from(Span::styled(" Profiles Tab", Style::default().fg(Color::Yellow).add_modifier(Modifier::BOLD))),
        Line::from(vec![Span::styled("  e  ", Style::default().fg(Color::Green).add_modifier(Modifier::BOLD)), Span::raw("Set → "), Span::styled("Enforce", Style::default().fg(Color::Green))]),
        Line::from(vec![Span::styled("  c  ", Style::default().fg(Color::Yellow).add_modifier(Modifier::BOLD)), Span::raw("Set → "), Span::styled("Complain", Style::default().fg(Color::Yellow))]),
        Line::from(vec![Span::styled("  a  ", Style::default().fg(Color::Cyan).add_modifier(Modifier::BOLD)), Span::raw("Set → "), Span::styled("Audit", Style::default().fg(Color::Cyan))]),
        Line::from(vec![Span::styled("  d  ", Style::default().fg(Color::DarkGray).add_modifier(Modifier::BOLD)), Span::raw("Disable profile")]),
        Line::from(vec![Span::styled("  v  ", Style::default().fg(Color::Magenta).add_modifier(Modifier::BOLD)), Span::raw(format!("Edit config in {} — AppArmor auto-reloads after save", editor))]),
        Line::from(vec![Span::styled("  r  ", Style::default().fg(Color::White)), Span::raw("Refresh profile list from aa-status")]),
        Line::from(vec![Span::styled("  R  ", Style::default().fg(Color::White)), Span::raw("Reload AppArmor service (systemctl reload apparmor)")]),
        Line::from(vec![Span::styled("  f  ", Style::default().fg(Color::Yellow)), Span::raw("Cycle mode filter: All → Enforce → Complain → Audit → Disable → Kill")]),
        Line::from(vec![Span::styled("  /  ", Style::default().fg(Color::Yellow)), Span::raw("Search profiles by name (live filter — type and it updates)")]),
        Line::from(vec![Span::styled("  Esc  ", Style::default().fg(Color::White)), Span::raw("Clear search and reset filter")]),
        Line::from(""),
        Line::from(Span::styled(" Denials Tab", Style::default().fg(Color::Yellow).add_modifier(Modifier::BOLD))),
        Line::from(vec![Span::raw("  Shows AppArmor audit events (DENIED / ALLOWED / AUDIT)")]),
        Line::from(vec![Span::raw("  Source: journalctl -k, fallback to dmesg")]),
        Line::from(vec![Span::styled("  r  ", Style::default().fg(Color::White)), Span::raw("Reload events from log")]),
        Line::from(""),
        Line::from(Span::styled(" Processes Tab", Style::default().fg(Color::Yellow).add_modifier(Modifier::BOLD))),
        Line::from(vec![Span::raw("  Shows currently running processes with an AppArmor profile")]),
        Line::from(vec![Span::styled("  r  ", Style::default().fg(Color::White)), Span::raw("Refresh process list")]),
        Line::from(""),
        Line::from(vec![Span::styled("  q  ", Style::default().fg(Color::Red).add_modifier(Modifier::BOLD)), Span::raw("Quit    "), Span::styled("  ?  ", Style::default().fg(Color::White)), Span::raw("Close help")]),
        Line::from(""),
        Line::from(vec![
            Span::styled(" Colors: ", Style::default().fg(Color::DarkGray)),
            Span::styled("ENFORCE ", Style::default().fg(Color::Green)),
            Span::styled("COMPLAIN ", Style::default().fg(Color::Yellow)),
            Span::styled("AUDIT ", Style::default().fg(Color::Cyan)),
            Span::styled("DISABLE ", Style::default().fg(Color::DarkGray)),
            Span::styled("KILL / DENIED ", Style::default().fg(Color::Red)),
        ]),
    ];
    f.render_widget(
        Paragraph::new(help)
            .block(Block::default().title(" Help — Keyboard Shortcuts ").borders(Borders::ALL)
                .border_style(Style::default().fg(Color::Yellow))
                .title_style(Style::default().fg(Color::Yellow).add_modifier(Modifier::BOLD)))
            .wrap(Wrap { trim: false }),
        area,
    );
}

// ── Main ──────────────────────────────────────────────────────────────────────

fn main() -> Result<()> {
    enable_raw_mode()?;
    let mut stdout = io::stdout();
    execute!(stdout, EnterAlternateScreen)?;
    let backend = CrosstermBackend::new(stdout);
    let mut terminal = Terminal::new(backend)?;

    let mut app = App::new();
    match app.load_all() {
        Ok(_) => app.set_status(format!("Loaded {} profiles, {} processes", app.profiles.len(), app.processes.len()), Color::Green),
        Err(e) => app.set_status(format!("Error: {}", e), Color::Red),
    }

    loop {
        app.tick();
        terminal.draw(|f| render(f, &mut app))?;

        if event::poll(Duration::from_millis(100))? {
            if let Event::Key(key) = event::read()? {
                match app.input_state {
                    InputState::Help => { app.input_state = InputState::Normal; }
                    InputState::Searching => match key.code {
                        KeyCode::Esc | KeyCode::Enter => { app.input_state = InputState::Normal; }
                        KeyCode::Backspace => { app.search.pop(); app.apply_filter(); }
                        KeyCode::Char(c) => { app.search.push(c); app.apply_filter(); }
                        _ => {}
                    },
                    InputState::Normal => match key.code {
                        KeyCode::Char('q') => break,
                        KeyCode::Char('?') => app.input_state = InputState::Help,
                        KeyCode::Tab | KeyCode::Right => { let t = app.tab.next(); app.switch_tab(t); }
                        KeyCode::BackTab | KeyCode::Left => { let t = app.tab.prev(); app.switch_tab(t); }
                        KeyCode::Char('1') => app.switch_tab(Tab::Profiles),
                        KeyCode::Char('2') => app.switch_tab(Tab::Denials),
                        KeyCode::Char('3') => app.switch_tab(Tab::Processes),
                        KeyCode::Down | KeyCode::Char('j') => app.next(),
                        KeyCode::Up   | KeyCode::Char('k') => app.previous(),
                        _ => match app.tab {
                            Tab::Profiles => match key.code {
                                KeyCode::Char('/') => app.input_state = InputState::Searching,
                                KeyCode::Char('f') => app.cycle_filter(),
                                KeyCode::Esc => { app.search.clear(); app.filter = ModeFilter::All; app.apply_filter(); app.set_status("Filter cleared".into(), Color::DarkGray); }
                                KeyCode::Char('e') => { if let Err(e) = app.change_mode(ProfileMode::Enforce)  { app.set_status(format!("Error: {}", e), Color::Red); } }
                                KeyCode::Char('c') => { if let Err(e) = app.change_mode(ProfileMode::Complain) { app.set_status(format!("Error: {}", e), Color::Red); } }
                                KeyCode::Char('a') => { if let Err(e) = app.change_mode(ProfileMode::Audit)    { app.set_status(format!("Error: {}", e), Color::Red); } }
                                KeyCode::Char('d') => { if let Err(e) = app.change_mode(ProfileMode::Disable)  { app.set_status(format!("Error: {}", e), Color::Red); } }
                                KeyCode::Char('v') => { if let Err(e) = app.edit_profile()   { app.set_status(format!("Error: {}", e), Color::Red); } }
                                KeyCode::Char('R') => { if let Err(e) = app.reload_apparmor() { app.set_status(format!("Error: {}", e), Color::Red); } }
                                KeyCode::Char('r') => match app.load_all() {
                                    Ok(_) => app.set_status(format!("Refreshed — {} profiles", app.profiles.len()), Color::Green),
                                    Err(e) => app.set_status(format!("Error: {}", e), Color::Red),
                                },
                                _ => {}
                            },
                            Tab::Denials => match key.code {
                                KeyCode::Char('r') => match app.load_denials() {
                                    Ok(_) => app.set_status(format!("Refreshed — {} entries", app.denials.len()), Color::Green),
                                    Err(e) => app.set_status(format!("Error: {}", e), Color::Red),
                                },
                                _ => {}
                            },
                            Tab::Processes => match key.code {
                                KeyCode::Char('r') => match app.load_all() {
                                    Ok(_) => app.set_status(format!("Refreshed — {} processes", app.processes.len()), Color::Green),
                                    Err(e) => app.set_status(format!("Error: {}", e), Color::Red),
                                },
                                _ => {}
                            },
                        },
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
