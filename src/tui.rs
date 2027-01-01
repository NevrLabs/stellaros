//! The screens: look, choose, and only then change. They end before anything is changed, so what `setup` says stays readable.

use crate::disks::{self, Disk, Wipe};
use crate::machine::{self, Check, GB, Level};
use crate::parts::{self, Part, State};
use crate::{Result, quote, upgrade};
use ratatui::crossterm::event::{
    self, DisableBracketedPaste, EnableBracketedPaste, Event, KeyCode, KeyEventKind, KeyModifiers,
};
use ratatui::crossterm::execute;
use ratatui::layout::{Constraint::*, Layout, Rect};
use ratatui::style::{Color, Style, Stylize};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Cell, Clear, Gauge, Padding, Paragraph, Row, Table, Wrap};
use ratatui::{Frame, widgets::TableState};

const BG: Color = Color::Rgb(16, 18, 27);
const PANEL: Color = Color::Rgb(24, 27, 40);
const HERE: Color = Color::Rgb(44, 50, 76);
const LINE: Color = Color::Rgb(62, 68, 96);
const TEXT: Color = Color::Rgb(214, 218, 235);
const DIM: Color = Color::Rgb(130, 137, 168);
const ACC: Color = Color::Rgb(138, 173, 244);
const BAR: Color = Color::Rgb(74, 100, 168);
const OK: Color = Color::Rgb(134, 214, 142);
const WARN: Color = Color::Rgb(240, 198, 116);
const BAD: Color = Color::Rgb(240, 113, 120);
const TABS: [&str; 4] = ["Check", "Disks", "Choose", "Review"];
/// Three columns of boxes.
const GROUPS: [&[&str]; 3] = [&["Screens"], &["Dependencies", "Browsers"], &["Running it"]];
const UPGRADE: &str = "sudo stellaros upgrade";

/// What the person chose, in the words of `setup`.
#[derive(Debug, PartialEq, Eq)]
pub struct Plan {
    pub user: String,
    pub size: Option<u64>,
    /// Its path, and the serial number they typed.
    pub disk: Option<(String, String)>,
    pub with: String,
}
impl Plan {
    pub fn command(&self) -> String {
        let mut c = format!("sudo stellaros setup --user {}", quote(&self.user));
        if let Some(n) = self.size {
            c += &format!(" --size {n}");
        }
        if let Some((path, id)) = &self.disk {
            c += &format!(" --disk {} --wipe {}", quote(path), quote(id));
        }
        if !self.with.is_empty() {
            c += &format!(" --with {}", self.with);
        }
        c
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum End {
    Quit,
    Upgrade,
    Apply(Plan),
}

/// Where the agents' files go.
#[derive(PartialEq, Eq, Debug)]
enum Place {
    /// They have a disk already.
    There,
    Unknown,
    Part,
    Whole(usize),
}

struct App {
    user: String,
    root: bool,
    about: String,
    checks: Vec<Check>,
    disks: Vec<Disk>,
    parts: Vec<(&'static Part, State, bool)>,
    place: Place,
    /// GB of this system's disk for the agents, and how many there are to give.
    size: u64,
    room: u64,
    tab: usize,
    rows: [usize; 4],
    /// The serial number as far as it is typed, while the question is open.
    typed: Option<String>,
    /// The window as it was last drawn had no room for the screens, so nobody saw what a key would do.
    small: bool,
    /// `setup` puts this version in place of an installed one.
    renews: bool,
    nix: bool,
    /// The service that renews what came from our list is there.
    daily: bool,
}

pub fn start(user: String) -> Result<End> {
    let mut app = App::look(user)?;
    let mut screen = ratatui::init();
    // Else a line break in pasted text is an Enter, and Enter under Review applies.
    let _ = execute!(std::io::stdout(), EnableBracketedPaste);
    let end = loop {
        match screen.draw(|f| app.draw(f)) {
            Ok(drawn) => app.small = too_small(drawn.area),
            Err(e) => break Err(e.into()),
        }
        match event::read() {
            Ok(Event::Key(k)) if k.kind == KeyEventKind::Press => {
                if k.code == KeyCode::Char('c') && k.modifiers.contains(KeyModifiers::CONTROL) {
                    break Ok(End::Quit);
                }
                if let Some(end) = app.key(k.code) {
                    break Ok(end);
                }
            }
            Ok(Event::Paste(text)) if !app.small => {
                if let Some(typed) = &mut app.typed {
                    typed.push_str(&text.trim().replace(char::is_control, ""));
                }
            }
            Ok(_) => {}
            Err(e) => break Err(e.into()),
        }
    };
    let _ = execute!(std::io::stdout(), DisableBracketedPaste);
    ratatui::restore();
    end
}

impl App {
    fn look(user: String) -> Result<App> {
        let room = machine::room(0)? / GB;
        let cores = std::thread::available_parallelism().map_or(1, usize::from);
        let memory = machine::memory_gb("MemTotal:");
        let checks = machine::check(&user);
        let worst = checks.iter().map(|c| c.level).max();
        let first = checks.iter().position(|c| Some(c.level) == worst);
        Ok(App {
            root: machine::is_root(),
            about: format!("{} · {cores} cores · {memory:.0} GB ", upgrade::release().2),
            checks,
            disks: disks::list()?,
            parts: parts::list(&user)
                .into_iter()
                .map(|(p, s)| (p, s.clone(), p.advised && s == State::Off))
                .collect(),
            place: if machine::agents_have_disk() {
                Place::There
            } else {
                Place::Unknown
            },
            // Half of what there is: the rest is for swap, programs, and whatever comes.
            size: (room / 2).clamp(1, 200),
            room,
            user,
            tab: 0,
            rows: [first.unwrap_or(0), 0, 0, 0],
            typed: None,
            small: false,
            renews: machine::renews_itself()?,
            nix: std::path::Path::new(parts::NIX).exists(),
            daily: parts::renews_daily(),
        })
    }

    /// The first row under Disks is a part of this system's disk, unless the agents have one.
    fn first_disk(&self) -> usize {
        usize::from(self.place != Place::There)
    }
    fn disk_here(&self) -> Option<(usize, &Disk)> {
        let i = self.rows[1].checked_sub(self.first_disk())?;
        self.disks.get(i).map(|d| (i, d))
    }
    fn can_upgrade(&self) -> bool {
        self.checks
            .iter()
            .any(|c| c.advice.as_deref() == Some(UPGRADE))
    }
    fn plan(&self) -> Plan {
        let with = self.parts.iter().filter(|(_, _, on)| *on);
        Plan {
            user: self.user.clone(),
            size: (self.place == Place::Part).then_some(self.size),
            disk: match self.place {
                Place::Whole(i) => Some((self.disks[i].path.clone(), self.disks[i].id.clone())),
                _ => None,
            },
            with: with.map(|(p, ..)| p.id).collect::<Vec<_>>().join(","),
        }
    }
    /// Why nothing can be applied yet.
    fn missing(&self) -> Option<&'static str> {
        if !self.root {
            Some("Only root can change the machine. Quit, and start this with sudo.")
        } else if self.user == "root" {
            Some("Agents must not run as root. Quit, and start with --user NAME.")
        } else if self.place == Place::Unknown {
            Some("Agents have no disk yet. Choose one under Disks.")
        } else {
            None
        }
    }

    fn key(&mut self, key: KeyCode) -> Option<End> {
        if self.small {
            return (key == KeyCode::Char('q')).then_some(End::Quit);
        }
        if let Some(typed) = &mut self.typed {
            match key {
                KeyCode::Esc => self.typed = None,
                KeyCode::Backspace => drop(typed.pop()),
                KeyCode::Char(c) => typed.push(c),
                KeyCode::Enter => {
                    let typed = typed.clone();
                    if let Some((i, _)) = self.disk_here().filter(|(_, d)| d.id == typed) {
                        self.place = Place::Whole(i);
                        self.typed = None;
                    }
                }
                _ => {}
            }
            return None;
        }
        let rows = [
            self.checks.len(),
            self.disks.len() + self.first_disk(),
            self.parts.len(),
            self.changes().len(),
        ][self.tab];
        let row = &mut self.rows[self.tab];
        match (self.tab, key) {
            (_, KeyCode::Char('q')) => return Some(End::Quit),
            (_, KeyCode::Right) => self.tab = (self.tab + 1).min(3),
            (_, KeyCode::Left) => self.tab = self.tab.saturating_sub(1),
            (_, KeyCode::Char(c @ '1'..='4')) => self.tab = c as usize - '1' as usize,
            (_, KeyCode::Down) => *row = (*row + 1).min(rows.saturating_sub(1)),
            (_, KeyCode::Up) => *row = row.saturating_sub(1),
            (0, KeyCode::Char('r')) => self.checks = machine::check(&self.user),
            (0, KeyCode::Char('u')) if self.can_upgrade() => return Some(End::Upgrade),
            (1, KeyCode::Char(' ') | KeyCode::Enter) => match self.disk_here() {
                Some((_, d)) if self.place != Place::There && d.wipe == Wipe::Asks => {
                    self.typed = Some(String::new());
                }
                None if self.place != Place::There && self.room > 0 => self.place = Place::Part,
                _ => {}
            },
            (1, KeyCode::Char(c @ ('+' | '=' | '-'))) if self.disk_here().is_none() => {
                let step = if self.room >= 100 { 10 } else { 1 };
                let new = if c == '-' {
                    self.size.saturating_sub(step)
                } else {
                    self.size + step
                };
                self.size = new.clamp(1, self.room.max(1));
            }
            (2, KeyCode::Char(' ') | KeyCode::Enter) => {
                if let Some((_, State::Off, on)) = self.parts.get_mut(self.rows[2]) {
                    *on = !*on;
                }
            }
            (2, KeyCode::Char('a')) => {
                for (p, state, on) in &mut self.parts {
                    *on = p.advised && *state == State::Off;
                }
            }
            (3, KeyCode::Enter) if self.missing().is_none() => {
                return Some(End::Apply(self.plan()));
            }
            _ => {}
        }
        if self.tab != 3 {
            // Review opens at its top: a disk that is wiped comes first there.
            self.rows[3] = 0;
        }
        None
    }

    /// Sign, what, where, and how to undo it.
    fn changes(&self) -> Vec<(char, String, String, &'static str)> {
        // Only what `setup` puts right: for the rest, the advice is something else.
        let fixes = |name: &str| {
            self.checks
                .iter()
                .any(|c| c.name == name && c.advice.as_deref() == Some(machine::SETUP))
        };
        let unfit = |c: &Check| c.name == "storage" && c.level != Level::Ok;
        let mut v = vec![];
        match self.place {
            Place::Whole(i) => {
                let d = &self.disks[i];
                let name = if d.model.is_empty() {
                    &d.path
                } else {
                    &d.model
                };
                v.push(('-', format!("Wipe {name}"), d.path.clone(), "no way back"));
                let all = format!("{} for the agents", size(d.size));
                v.push(('+', all, machine::AGENTS.into(), "remove fstab line"));
            }
            Place::Part => {
                let what = format!("Reserve {} GB for agents", self.size);
                v.push(('+', what, "agents.btrfs".into(), "delete it last"));
                let what = "Attach it at every start".into();
                v.push(('+', what, "systemd".into(), "disable service"));
                let what = "Install stellaros itself".into();
                v.push(('+', what, "/usr/local/bin".into(), "delete that file"));
            }
            Place::There => {
                if self.checks.iter().any(unfit) {
                    let what = "Set up the agents' folder".into();
                    v.push(('~', what, machine::AGENTS.into(), "none needed"));
                }
                if fixes("at the start") {
                    let what = "Attach it at every start".into();
                    v.push(('~', what, "systemd".into(), "disable service"));
                }
                if fixes("image") {
                    let what = "Reserve its space again".into();
                    v.push(('~', what, "agents.btrfs".into(), "none needed"));
                }
                if self.renews {
                    let what = "Renew stellaros itself".into();
                    v.push(('~', what, "/usr/local/bin".into(), "run the old one"));
                }
            }
            Place::Unknown => {}
        }
        if fixes("tools") {
            let what = "Install git, btrfs-progs".into();
            v.push(('+', what, "packages".into(), "remove them"));
        }
        if fixes("kernel settings") {
            let what = "Raise kernel limits".into();
            v.push(('~', what, "90-stellaros.conf".into(), "delete that file"));
        }
        let programs = |(p, _, on): &(&Part, State, bool)| *on && !p.programs.is_empty();
        let programs = self.parts.iter().any(programs);
        if programs && !self.nix {
            let what = "Install Nix".into();
            v.push(('+', what, "/nix".into(), "see the README"));
        }
        for (p, _, on) in &self.parts {
            if *on {
                v.push(('+', p.name.into(), p.place.into(), p.undo));
            }
        }
        let updates = |(p, state, on): &(&Part, State, bool)| {
            p.id == "updates" && (*on || *state == State::On)
        };
        if programs && !self.daily && self.parts.iter().any(updates) {
            let what = "Renew these every day".into();
            v.push(('+', what, "systemd".into(), "see the README"));
        }
        v
    }

    fn draw(&self, f: &mut Frame) {
        f.render_widget(Block::new().style(Style::new().bg(BG).fg(TEXT)), f.area());
        if too_small(f.area()) {
            let small = "This window is too small. It needs 80 columns and 24 lines. q quits.";
            f.render_widget(Paragraph::new(small).wrap(Wrap { trim: true }), f.area());
            return;
        }
        let parts = [Length(1), Length(1), Fill(1), Length(1)];
        let [top, _, body, bottom] = Layout::vertical(parts).areas(f.area());
        let mut s = vec![" StellarOS ".fg(BG).bg(ACC).bold(), "  ".into()];
        for (i, t) in TABS.iter().enumerate() {
            let t = format!(" {} {t} ", i + 1);
            s.push(if i == self.tab {
                t.fg(ACC).bold().underlined()
            } else {
                t.fg(DIM)
            });
        }
        let tabs = Line::from(s);
        let [l, r] = Layout::horizontal([Length(tabs.width() as u16 + 1), Fill(1)]).areas(top);
        f.render_widget(tabs, l);
        let mut about = self.about.as_str();
        if Line::from(about).width() > r.width.into() {
            about = about.split(" · ").next().unwrap_or_default();
        }
        f.render_widget(Line::from(about.fg(DIM)).right_aligned(), r);
        let keys: &[(&str, &str)] = match self.tab {
            0 if self.can_upgrade() => &[("r", "check again"), ("u", "upgrade")],
            0 => &[("r", "check again")],
            1 if self.place == Place::There => &[],
            1 if self.disk_here().is_none() => &[("space", "use"), ("+ -", "how much")],
            1 => &[("space", "use")],
            2 => &[("space", "on/off"), ("a", "advised")],
            _ if self.missing().is_none() => &[("enter", "apply")],
            _ => &[],
        };
        let mut k = vec![Span::from(" ")];
        let always = [("up/down", "move"), ("left/right", "screen")];
        for (a, b) in keys.iter().chain(&always).chain(&[("q", "quit")]) {
            k.push(format!(" {a} ").fg(BG).bg(DIM));
            k.push(format!(" {b}  ").fg(TEXT));
        }
        f.render_widget(Line::from(k), bottom);
        match self.tab {
            0 => self.draw_check(f, body),
            1 => self.draw_disks(f, body),
            2 => self.draw_choose(f, body),
            _ => self.draw_review(f, body),
        }
        if self.typed.is_some() {
            self.draw_question(f);
        }
    }

    fn draw_check(&self, f: &mut Frame, area: Rect) {
        let [l, r] = Layout::horizontal([Percentage(60), Percentage(40)])
            .spacing(1)
            .areas(area);
        let [list, sum] = Layout::vertical([Fill(1), Length(6)]).areas(l);
        let rows = self.checks.iter().map(|c| {
            let (word, color) = level(c.level);
            Row::new([
                Cell::from(word.fg(color)),
                Cell::from(c.name.bold()),
                Cell::from(c.found.as_str().fg(DIM)),
            ])
        });
        let widths = [Length(6), Length(17), Fill(1)];
        self.table(f, list, Table::new(rows, widths), "This machine");
        let count = |l| self.checks.iter().filter(|c| c.level == l).count();
        let (good, all) = (count(Level::Ok), self.checks.len().max(1));
        let g = panel("Ready for agents");
        let inner = g.inner(sum);
        f.render_widget(g, sum);
        let [_, bar, _, words] =
            Layout::vertical([Length(1), Length(1), Length(1), Fill(1)]).areas(inner);
        let label = format!("{good} of {all} · {}%", good * 100 / all);
        f.render_widget(
            Gauge::default()
                .ratio(good as f64 / all as f64)
                .use_unicode(false)
                .label(label.fg(TEXT).bold())
                .gauge_style(Style::new().fg(BAR).bg(BG)),
            bar,
        );
        f.render_widget(
            Line::from(vec![
                format!("{good} ready").fg(OK),
                format!("    {} to look at", count(Level::Warn)).fg(WARN),
                format!("    {} in the way", count(Level::Fail)).fg(BAD),
            ]),
            words,
        );
        let Some(c) = self.checks.get(self.rows[0]) else {
            return;
        };
        let mut text = vec![
            Line::from(c.found.as_str().fg(level(c.level).1).bold()),
            "".into(),
        ];
        if let Some(a) = &c.advice {
            text.extend([
                Line::from("What to do".bold()),
                a.as_str().into(),
                "".into(),
            ]);
        }
        text.push(Line::from(
            "Nothing changes until you apply it under Review.".fg(DIM),
        ));
        say(f, r, panel(c.name), text);
    }

    fn draw_disks(&self, f: &mut Frame, area: Rect) {
        let mut rows = vec![];
        if self.place != Place::There {
            let (word, color) = match self.place {
                Place::Part => ("chosen", ACC),
                _ if self.room == 0 => ("no room", BAD),
                _ => ("not needed", OK),
            };
            rows.push(Row::new([
                Cell::from("a part".bold()),
                Cell::from("of this system's disk".fg(DIM)),
                Cell::from(format!("{} GB", self.size)),
                Cell::from("reserved as one file"),
                Cell::from(""),
                Cell::from(word.fg(color).bold()),
            ]));
        }
        for (i, d) in self.disks.iter().enumerate() {
            let (word, color) = match &d.wipe {
                _ if self.place == Place::Whole(i) => ("will be wiped", ACC),
                Wipe::Asks => ("if you confirm", WARN),
                Wipe::Never(_) => ("never", BAD),
            };
            let used = d.used.map_or(String::new(), |u| {
                let p = (u * 100 / d.size.max(1)).min(100) as usize;
                let full = p / 10;
                format!("{}{} {p:>3}%", "█".repeat(full), "░".repeat(10 - full))
            });
            rows.push(Row::new([
                Cell::from(d.path.trim_start_matches("/dev/").to_owned().bold()),
                Cell::from(d.model.as_str().fg(DIM)),
                Cell::from(size(d.size)),
                Cell::from(d.holds.as_str()),
                Cell::from(used.fg(ACC)),
                Cell::from(word.fg(color).bold()),
            ]));
        }
        let high = (rows.len() as u16 + 4).min(area.height.saturating_sub(9));
        let [a, b] = Layout::vertical([Length(high), Fill(1)]).areas(area);
        let bar = if area.width < 100 { 0 } else { 15 };
        let widths = [
            Length(8),
            Length(21),
            Length(7),
            Fill(1),
            Length(bar),
            Length(14),
        ];
        let head = Row::new(["Disk", "Model", "Size", "What is on it", "Used", "Wiped"]);
        let table = Table::new(rows, widths).header(head.fg(DIM).bottom_margin(1));
        self.table(f, a, table, "Disks");

        let [l, r] = Layout::horizontal([Percentage(50), Percentage(50)])
            .spacing(1)
            .areas(b);
        let Some((i, d)) = self.disk_here() else {
            let text = vec![
                Line::from(vec![
                    format!("{} GB", self.size).fg(ACC).bold(),
                    format!(" of {} GB that can be given away", self.room).into(),
                ]),
                "".into(),
                "Your files stay where they are. The space is reserved now, so nobody can fill it up later."
                    .into(),
                "".into(),
                Line::from("At least 20% of this disk stays free for the system.".fg(DIM)),
            ];
            say(f, l, panel("A part of this system's disk"), text);
            let text = vec![
                "Agents get btrfs, so that a copy of a whole repo is made at once and shares its unchanged files."
                    .into(),
                "".into(),
                "The easy way: nothing is wiped. A disk of their own is faster, if you have one to spare."
                    .into(),
            ];
            return say(f, r, panel("Why"), text);
        };
        let mut text = vec![
            Line::from(vec![
                d.model.as_str().bold(),
                "  ".into(),
                size(d.size).into(),
            ]),
            Line::from(vec!["Serial number  ".fg(DIM), d.id.as_str().into()]),
            "".into(),
            d.holds.as_str().into(),
        ];
        text.extend(d.parts.iter().map(|p| Line::from(p.as_str().fg(DIM))));
        say(f, l, panel(&format!("On {}", d.path)), text);
        let first = match &d.wipe {
            _ if self.place == Place::Whole(i) => Line::from(
                "Everything on it will be gone, once you apply it under Review."
                    .fg(BAD)
                    .bold(),
            ),
            _ if self.place == Place::There => {
                Line::from("Agents have a disk already, so this one is left alone.".fg(OK))
            }
            Wipe::Never(why) => Line::from(why.as_str().fg(BAD).bold()),
            Wipe::Asks => Line::from(
                "Only after you type its serial number, also if it looks empty.".fg(WARN),
            ),
        };
        let text = vec![
            first,
            "".into(),
            Line::from("Never, whatever you type:".bold()),
            "the disk this system runs from, and any disk in use: mounted, swap, RAID, LVM, ZFS, or used by a container."
                .into(),
        ];
        say(f, r, panel("May it be wiped?"), text);
    }

    fn draw_question(&self, f: &mut Frame) {
        let (Some(typed), Some((_, d))) = (&self.typed, self.disk_here()) else {
            return;
        };
        let [_, m, _] = Layout::vertical([Fill(1), Length(12), Fill(1)]).areas(f.area());
        let [_, m, _] = Layout::horizontal([Fill(1), Length(66), Fill(1)]).areas(m);
        let hint = if *typed == d.id {
            Line::from("That is it. Enter chooses this disk.".fg(OK))
        } else if d.id.starts_with(typed.as_str()) {
            Line::from("It is only wiped at the end, under Review.".fg(DIM))
        } else {
            Line::from("That does not match.".fg(BAD).bold())
        };
        let text = vec![
            Line::from(vec![
                "Everything on ".into(),
                format!("{} ", d.model).bold(),
                format!("({}, {}) ", d.path, size(d.size)).bold(),
                "will be gone.".into(),
            ]),
            Line::from("There is no undo and no trash for this.".fg(BAD).bold()),
            "".into(),
            Line::from(vec!["Serial number   ".fg(DIM), d.id.as_str().bold()]),
            Line::from(vec![
                "Type it here    ".fg(DIM),
                typed.as_str().fg(ACC).bold(),
                "_".fg(ACC),
            ]),
            "".into(),
            hint,
            "".into(),
            Line::from(vec![
                " enter ".fg(BG).bg(DIM),
                " choose it   ".into(),
                " esc ".fg(BG).bg(DIM),
                " keep the disk".into(),
            ]),
        ];
        f.render_widget(Clear, m);
        let b = panel("Wipe this disk?").border_style(Style::new().fg(BAD));
        say(f, m, b, text);
    }

    fn draw_choose(&self, f: &mut Frame, area: Rect) {
        let [boxes, more] = Layout::vertical([Fill(1), Length(6)]).areas(area);
        let columns: [Rect; 3] = Layout::horizontal([Fill(1); 3]).spacing(1).areas(boxes);
        let boxes = GROUPS.iter().zip(columns).flat_map(|(groups, column)| {
            let mut high: Vec<_> = groups
                .iter()
                .map(|g| {
                    Length(2 + 2 * self.parts.iter().filter(|(p, ..)| p.group == *g).count() as u16)
                })
                .collect();
            high.pop();
            high.push(Fill(1));
            groups
                .iter()
                .zip(Layout::vertical(high).split(column).to_vec())
        });
        for (group, area) in boxes {
            let mut text = vec![];
            for (i, (p, state, on)) in self.parts.iter().enumerate() {
                if p.group != *group {
                    continue;
                }
                let (mark, note) = match state {
                    State::On => ("[x] ".fg(DIM), "there already"),
                    State::No(_) => (" -  ".fg(BAD), "not possible here"),
                    State::Off if *on => ("[x] ".fg(OK), p.short),
                    State::Off => ("[ ] ".fg(DIM), p.short),
                };
                let line = Line::from(vec![mark, p.name.bold()]);
                text.push(if i == self.rows[2] {
                    line.bg(HERE)
                } else {
                    line
                });
                text.push(Line::from(format!("    {note}").fg(DIM)));
            }
            say(f, area, panel(group), text);
        }
        if let Some((p, state, _)) = self.parts.get(self.rows[2]) {
            let mut text = vec![Line::from(p.about)];
            if let State::No(why) = state {
                text.push(Line::from(why.as_str().fg(WARN)));
            }
            text.push(Line::from(format!("To undo it: {}.", p.undo).fg(DIM)));
            say(f, more, panel(p.name), text);
        }
    }

    fn draw_review(&self, f: &mut Frame, area: Rect) {
        let plan = self.plan();
        let narrow = area.width < 112;
        let [top, command] = Layout::vertical([Fill(1), Length(5)]).areas(area);
        let [l, r] = Layout::horizontal([Fill(1), Length(if narrow { 26 } else { 34 })])
            .spacing(1)
            .areas(top);
        let changes = self.changes();
        // Borders, the head, and the line under it.
        let fits = usize::from(l.height.saturating_sub(4));
        let title = match changes.len() {
            0 => "Nothing to change".into(),
            1 => "1 change".into(),
            n if n > fits => format!("{n} changes, up/down shows all"),
            n => format!("{n} changes"),
        };
        let rows = changes.iter().map(|(sign, what, place, undo)| {
            let color = match sign {
                '-' => BAD,
                '~' => WARN,
                _ => OK,
            };
            Row::new([
                Cell::from(sign.to_string().fg(color).bold()),
                Cell::from(what.as_str().bold()),
                Cell::from(place.as_str().fg(DIM)),
                Cell::from(*undo),
            ])
        });
        let head = Row::new(["", "Change", "Where", "Undo"]);
        let place = if narrow { Length(0) } else { Fill(1) };
        let table = Table::new(rows, [Length(1), Length(26), place, Length(17)])
            .header(head.fg(DIM).bottom_margin(1));
        self.table(f, l, table, &title);
        let wiped = match self.place {
            Place::Whole(i) => self.disks[i].path.as_str().fg(BAD).bold(),
            _ => "none".fg(OK).bold(),
        };
        let mut text = vec![
            Line::from(vec!["Disks wiped  ".fg(DIM), wiped]),
            Line::from(vec!["Agents run as  ".fg(DIM), self.user.as_str().bold()]),
            "".into(),
        ];
        text.push(match self.missing() {
            Some(why) => Line::from(why.fg(WARN).bold()),
            None => Line::from(
                "If a step fails, it stops there and says why. Running it again continues.".fg(DIM),
            ),
        });
        say(f, r, panel("In short"), text);
        let text = vec![Line::from(plan.command().fg(ACC))];
        say(f, command, panel("The same as a command"), text);
    }

    fn table(&self, f: &mut Frame, area: Rect, t: Table, title: &str) {
        let mut here = TableState::new().with_selected(self.rows[self.tab]);
        let t = t
            .column_spacing(2)
            .row_highlight_style(Style::new().bg(HERE))
            .block(panel(title));
        f.render_stateful_widget(t, area, &mut here);
    }
}

fn too_small(window: Rect) -> bool {
    window.width < 80 || window.height < 24
}
fn panel(title: &str) -> Block<'static> {
    Block::bordered()
        .border_style(Style::new().fg(LINE))
        .title(format!(" {title} ").fg(ACC).bold())
        .style(Style::new().bg(PANEL).fg(TEXT))
        .padding(Padding::horizontal(1))
}
fn say(f: &mut Frame, area: Rect, block: Block, text: Vec<Line>) {
    let p = Paragraph::new(text).wrap(Wrap { trim: false }).block(block);
    f.render_widget(p, area);
}
fn level(l: Level) -> (&'static str, Color) {
    match l {
        Level::Ok => ("ready", OK),
        Level::Warn => ("look", WARN),
        Level::Fail => ("stop", BAD),
    }
}
/// As disks are sold: 1 TB is 1000 GB.
fn size(bytes: u64) -> String {
    let gb = bytes as f64 / 1e9;
    if gb >= 1000.0 {
        format!("{:.1} TB", gb / 1000.0)
    } else {
        format!("{gb:.0} GB")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use KeyCode::{Char, Down, Enter, Esc};
    use ratatui::{Terminal, backend::TestBackend};

    fn app() -> App {
        let disk = |path: &str, id: &str, wipe| Disk::example(path, id, wipe);
        App {
            user: "me".into(),
            root: true,
            about: "Ubuntu".into(),
            checks: vec![
                machine::ok("system", "Ubuntu 26.04"),
                machine::bad("tools", Level::Fail, "missing: git", machine::SETUP),
            ],
            disks: vec![
                disk("/dev/sda", "S1", Wipe::Never("in use".into())),
                disk("/dev/sdb", "S2", Wipe::Asks),
            ],
            parts: parts::PARTS
                .iter()
                .map(|p| (p, State::Off, false))
                .collect(),
            place: Place::Unknown,
            size: 50,
            room: 90,
            tab: 0,
            rows: [0; 4],
            typed: None,
            small: false,
            renews: false,
            nix: false,
            daily: false,
        }
    }
    fn press(a: &mut App, keys: &[KeyCode]) -> Option<End> {
        keys.iter().fold(None, |_, k| a.key(*k))
    }
    fn seen(a: &App, w: u16, h: u16) -> String {
        let mut t = Terminal::new(TestBackend::new(w, h)).unwrap();
        t.draw(|f| a.draw(f)).unwrap();
        t.backend().to_string()
    }

    #[test]
    fn a_disk_is_chosen_only_with_its_own_serial_number() {
        let mut a = app();
        // In use: there is not even a question.
        press(&mut a, &[Char('2'), Down, Char(' '), Enter]);
        assert_eq!((&a.typed, &a.place), (&None, &Place::Unknown));
        // The other disk's number, half of it, nothing, and a change of mind.
        for wrong in ["S1", "S", ""] {
            press(&mut a, &[Down, Char(' ')]);
            wrong.chars().for_each(|c| drop(a.key(Char(c))));
            assert_eq!(press(&mut a, &[Enter]), None);
            assert_eq!(a.place, Place::Unknown);
            press(&mut a, &[Esc]);
        }
        // q and digits are typed, they do not quit or leave.
        press(&mut a, &[Char(' '), Char('q'), Char('1')]);
        assert_eq!((a.typed.as_deref(), a.tab), (Some("q1"), 1));
        press(&mut a, &[Esc, Char(' '), Char('S'), Char('2'), Enter]);
        assert_eq!(a.place, Place::Whole(1));
        assert!(seen(&a, 110, 30).contains("will be wiped"));
        let Some(End::Apply(plan)) = press(&mut a, &[Char('4'), Enter]) else {
            panic!("not applied")
        };
        assert_eq!(plan.disk, Some(("/dev/sdb".into(), "S2".into())));
        assert_eq!(plan.size, None);
    }

    #[test]
    fn nothing_is_applied_too_early() {
        let mut a = app();
        assert_eq!(press(&mut a, &[Char('4'), Enter]), None); // no disk yet
        press(
            &mut a,
            &[Char('2'), Char('-'), Char(' '), Char('3'), Char(' ')],
        );
        assert_eq!(
            a.plan().command(),
            "sudo stellaros setup --user me --size 49 --with x11"
        );
        a.root = false;
        assert_eq!(press(&mut a, &[Char('4'), Enter]), None);
        a.root = true;
        a.user = "root".into();
        assert_eq!(press(&mut a, &[Enter]), None);
        a.user = "me".into();
        // Too small to show what would happen: only q does something.
        a.small = true;
        assert_eq!(press(&mut a, &[Enter]), None);
        assert_eq!(press(&mut a, &[Char('1')]), None);
        assert_eq!((press(&mut a, &[Char('q')]), a.tab), (Some(End::Quit), 3));
        a.small = false;
        assert!(matches!(press(&mut a, &[Enter]), Some(End::Apply(_))));
    }

    #[test]
    fn review_shows_every_change_also_in_a_small_window() {
        let mut a = app();
        a.checks.push(machine::bad(
            "kernel settings",
            Level::Warn,
            "low",
            machine::SETUP,
        ));
        a.parts.iter_mut().for_each(|p| p.2 = true);
        (a.place, a.tab) = (Place::Part, 3);
        // More than fit at once: it says so, and going down shows each.
        assert!(seen(&a, 80, 24).contains("17 changes, up/down shows all"));
        for (i, (_, what, ..)) in a.changes().into_iter().enumerate() {
            let s = seen(&a, 80, 24);
            assert!(a.rows[3] == i && s.contains(&what), "{what} is not in\n{s}");
            press(&mut a, &[Down]);
        }
        press(&mut a, &[Char('1'), Char('4')]);
        assert_eq!(a.rows[3], 0);
        a.place = Place::There;
        let s = seen(&a, 80, 24);
        assert!(!s.contains("Renew") && !s.contains("the agents' folder"));
        a.checks
            .push(machine::bad("storage", Level::Fail, "root's", "chown"));
        assert!(seen(&a, 80, 24).contains("Set up the agents' folder"));
        // Only what `setup` does: it cannot delete a copy of the image.
        a.checks.push(machine::bad(
            "image",
            Level::Fail,
            "shared",
            "delete the copy",
        ));
        assert!(!seen(&a, 80, 24).contains("Reserve its space"));
        a.checks.push(machine::bad(
            "at the start",
            Level::Warn,
            "",
            machine::SETUP,
        ));
        assert!(seen(&a, 80, 24).contains("Attach it at every start"));
        a.renews = true;
        assert!(seen(&a, 80, 24).contains("Renew stellaros itself"));
    }

    #[test]
    fn the_command_is_safe_to_copy() {
        let plan = Plan {
            user: "me".into(),
            size: None,
            disk: Some(("/dev/sdb".into(), "x'; reboot #".into())),
            with: String::new(),
        };
        assert_eq!(
            plan.command(),
            r"sudo stellaros setup --user me --disk /dev/sdb --wipe 'x'\''; reboot #'"
        );
    }

    #[test]
    fn a_disk_the_agents_have_is_left_alone() {
        let mut a = app();
        a.place = Place::There;
        press(&mut a, &[Char('2'), Down, Char(' '), Char('+')]);
        assert_eq!((&a.typed, &a.place, a.size), (&None, &Place::There, 50));
    }

    #[test]
    fn every_screen_draws_at_every_size() {
        for (w, h) in [(1, 1), (79, 24), (80, 24), (112, 30), (250, 70)] {
            let mut a = app();
            for tab in 0..4 {
                a.tab = tab;
                for row in 0..9 {
                    a.rows[tab] = row;
                    seen(&a, w, h);
                }
            }
            (a.tab, a.rows[1], a.typed) = (1, 2, Some("S".into()));
            let s = seen(&a, w, h);
            assert_eq!(s.contains("keep the disk"), w >= 80);
        }
    }

    #[test]
    fn a_small_window_shows_what_matters() {
        let mut a = app();
        a.about = "Ubuntu 26.04.1 LTS · 2 cores · 3 GB ".into();
        a.checks[0].advice = Some(UPGRADE.into());
        for tab in 0..4 {
            a.tab = tab;
            let s = seen(&a, 80, 24);
            assert!(
                s.contains(" q  quit") && s.contains("Ubuntu 26.04.1 LTS"),
                "{s}"
            );
        }
        a.tab = 1;
        assert!(seen(&a, 80, 24).contains("ext4 \"photos\""));
        a.tab = 0;
        assert_eq!(a.key(Char('u')), Some(End::Upgrade));
    }

    #[test]
    fn every_part_has_its_box() {
        assert!(
            parts::PARTS
                .iter()
                .all(|p| GROUPS.concat().contains(&p.group))
        );
        let mut a = app();
        a.tab = 2;
        let s = seen(&a, 80, 24);
        assert!(
            parts::PARTS
                .iter()
                .all(|p| s.contains(p.name) && s.contains(p.short)),
            "{s}"
        );
    }
}
