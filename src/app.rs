use crate::collect::{FastMap, FastSet, Proc, ProcStat, System};
use crate::config;
use crate::theme::{self, Theme};
use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers, MouseButton, MouseEvent, MouseEventKind};
use ratatui::layout::Rect;
use std::cmp::Ordering;
use std::path::PathBuf;
use std::time::{Duration, Instant};

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum SortKey {
    Pid,
    User,
    Pri,
    Nice,
    Threads,
    Virt,
    Res,
    Cpu,
    Mem,
    Time,
    Read,
    Write,
    Name,
}

impl SortKey {
    pub fn default_desc(self) -> bool {
        !matches!(self, SortKey::Pid | SortKey::User | SortKey::Pri | SortKey::Nice | SortKey::Name)
    }
    /// Sorting by these needs the per-process I/O columns.
    fn is_io(self) -> bool {
        matches!(self, SortKey::Read | SortKey::Write)
    }
    pub fn label(self) -> &'static str {
        match self {
            SortKey::Pid => "PID",
            SortKey::User => "USER",
            SortKey::Pri => "PRI",
            SortKey::Nice => "NI",
            SortKey::Threads => "THR",
            SortKey::Virt => "VIRT",
            SortKey::Res => "RES",
            SortKey::Cpu => "CPU%",
            SortKey::Mem => "MEM%",
            SortKey::Time => "TIME+",
            SortKey::Read => "READ",
            SortKey::Write => "WRITE",
            SortKey::Name => "COMMAND",
        }
    }
}

pub const SIGNALS: [(i32, &str, &str); 9] = [
    (libc::SIGTERM, "SIGTERM", "ask politely to exit"),
    (libc::SIGKILL, "SIGKILL", "force kill, cannot be caught"),
    (libc::SIGINT, "SIGINT", "interrupt (Ctrl-C)"),
    (libc::SIGHUP, "SIGHUP", "hang up / reload config"),
    (libc::SIGQUIT, "SIGQUIT", "quit with core dump"),
    (libc::SIGSTOP, "SIGSTOP", "pause the process"),
    (libc::SIGCONT, "SIGCONT", "resume a paused process"),
    (libc::SIGUSR1, "SIGUSR1", "user defined 1"),
    (libc::SIGUSR2, "SIGUSR2", "user defined 2"),
];

pub enum Mode {
    Normal,
    Filter,
    /// Signal menu: highlighted signal, and the process it was opened on (pid and start time),
    /// so a refresh that moves the selection can never redirect the signal.
    Kill { sel: usize, pid: u32, start: u64 },
    Help,
    Detail { pid: u32, cwd: String, exe: String },
    /// Theme picker: search text, matching themes, highlighted match, theme to restore on Esc.
    Themes { query: String, hits: Vec<usize>, sel: usize, prev: usize },
}

#[derive(Clone, Copy)]
pub struct Row {
    pub pid: u32,
    pub depth: u8,
    pub mask: u64,
    pub last: bool,
    /// In the tree: the process has children.
    pub kids: bool,
    /// In the tree: processes hidden below this one because its branch is folded.
    pub hidden: u32,
}

pub struct App {
    pub sys: System,
    pub rows: Vec<Row>,
    pub sel: Option<u32>,
    /// The selection stays on its process once the user has picked or acted on one. Until then,
    /// and after a new sort, it stays on the first row so the top of the list is in view.
    follow: bool,
    pub scroll: usize,
    pub sort: SortKey,
    pub desc: bool,
    pub tree: bool,
    /// Folded tree branches, by pid and start time so a reused pid does not inherit it.
    folded: FastSet<(u32, u64)>,
    pub hide_kthreads: bool,
    pub filter: String,
    pub mode: Mode,
    pub theme_idx: usize,
    pub paused: bool,
    pub interval: Duration,
    pub msg: Option<(String, Instant)>,
    pub quit: bool,
    pub mouse: bool,
    /// Where the picked theme is saved; `None` in tests and headless modes.
    pub config: Option<PathBuf>,
    // hit-testing data recorded by the renderer
    pub list_area: Rect,
    pub header_cols: Vec<(u16, u16, SortKey)>,
}

impl App {
    pub fn new(interval: Duration, theme_idx: usize, mouse: bool) -> Self {
        let mut a = App {
            sys: System::new(),
            rows: Vec::new(),
            sel: None,
            follow: false,
            scroll: 0,
            sort: SortKey::Cpu,
            desc: true,
            tree: false,
            folded: FastSet::default(),
            hide_kthreads: true,
            filter: String::new(),
            mode: Mode::Normal,
            theme_idx,
            paused: false,
            interval,
            msg: None,
            quit: false,
            mouse,
            config: None,
            list_area: Rect::default(),
            header_cols: Vec::new(),
        };
        a.rebuild();
        a
    }

    pub fn theme(&self) -> Theme {
        theme::get(self.theme_idx)
    }

    pub fn refresh(&mut self) {
        if !self.paused {
            self.sys.refresh();
        }
        self.rebuild();
    }

    pub fn flash(&mut self, s: impl Into<String>) {
        self.msg = Some((s.into(), Instant::now()));
    }

    // ------------------------------------------------------- row building

    pub fn rebuild(&mut self) {
        let procs = &self.sys.procs;
        self.folded.retain(|&(pid, start)| procs.map.get(&pid).is_some_and(|p| p.start == start));
        let view = View { procs, sort: self.sort, desc: self.desc, hide_kthreads: self.hide_kthreads, folded: &self.folded };
        self.rows.clear();
        if self.filter.is_empty() && self.tree {
            view.tree_rows(&mut self.rows);
        } else {
            view.flat_rows(&self.filter.to_ascii_lowercase(), &mut self.rows);
        }

        // keep a picked selection on the same pid, fall back to the first row
        match self.sel {
            Some(pid) if self.follow && self.rows.iter().any(|r| r.pid == pid) => {}
            _ => self.sel = self.rows.first().map(|r| r.pid),
        }
    }

    fn sel_index(&self) -> usize {
        self.sel.and_then(|pid| self.rows.iter().position(|r| r.pid == pid)).unwrap_or(0)
    }

    pub fn move_sel(&mut self, delta: isize) {
        if self.rows.is_empty() {
            return;
        }
        let i = (self.sel_index() as isize + delta).clamp(0, self.rows.len() as isize - 1) as usize;
        self.sel = Some(self.rows[i].pid);
        self.follow = true;
    }

    /// Called by the renderer so the selected row is always visible.
    pub fn fit_scroll(&mut self, height: usize) {
        if height == 0 {
            return;
        }
        let i = self.sel_index();
        if i < self.scroll {
            self.scroll = i;
        } else if i >= self.scroll + height {
            self.scroll = i + 1 - height;
        }
        let max = self.rows.len().saturating_sub(height);
        self.scroll = self.scroll.min(max);
    }

    pub fn selected(&self) -> Option<&Proc> {
        self.sel.and_then(|p| self.sys.procs.map.get(&p))
    }

    fn set_sort(&mut self, key: SortKey) {
        if key.is_io() && !self.sys.procs.io_on() {
            self.show_io(true);
        }
        if self.sort == key {
            self.desc = !self.desc;
        } else {
            self.sort = key;
            self.desc = key.default_desc();
        }
        self.follow = false;
        self.rebuild();
    }

    /// Show or hide the READ and WRITE columns. A sort that would lose its column goes back to CPU.
    fn show_io(&mut self, on: bool) {
        self.sys.procs.set_io(on);
        self.flash(if on { "disk I/O shown, - means no permission" } else { "disk I/O hidden" });
        if !on && self.sort.is_io() {
            self.sort = SortKey::Cpu;
            self.desc = true;
            self.follow = false;
        }
        self.rebuild();
    }

    /// Left in the tree: fold the selected branch, or go up to the parent.
    fn fold(&mut self) {
        let Some(row) = self.rows.get(self.sel_index()).copied() else { return };
        let Some(p) = self.selected() else { return };
        let (key, ppid) = ((p.pid, p.start), p.ppid);
        self.follow = true;
        if row.kids && row.hidden == 0 {
            self.folded.insert(key);
            self.rebuild();
        } else if row.depth > 0 {
            self.sel = Some(ppid);
        }
    }

    /// Right in the tree: unfold the selected branch.
    fn unfold(&mut self) {
        let Some(p) = self.selected() else { return };
        let key = (p.pid, p.start);
        self.follow = true;
        if self.folded.remove(&key) {
            self.rebuild();
        }
    }

    fn tree_shown(&self) -> bool {
        self.tree && self.filter.is_empty()
    }

    // ------------------------------------------------------------ actions

    fn signal(&mut self, pid: u32, start: u64, sig: i32, name: &str) {
        let Some(p) = self.sys.procs.map.get(&pid).filter(|p| p.start == start) else {
            self.flash(format!("{name} not sent: process {pid} has exited"));
            return;
        };
        let pname = p.name.clone();
        let r = unsafe { libc::kill(pid as i32, sig) };
        if r == 0 {
            self.flash(format!("sent {name} to {pname} ({pid})"));
        } else {
            self.flash(format!("{name} to {pname} ({pid}) failed: {}", std::io::Error::last_os_error()));
        }
    }

    fn renice(&mut self, delta: i32) {
        let Some(p) = self.selected() else { return };
        let (pid, pname, nice) = (p.pid, p.name.clone(), p.nice);
        self.follow = true; // a second press must reach the same process
        let new = (nice + delta).clamp(-20, 19);
        let r = unsafe { libc::setpriority(libc::PRIO_PROCESS, pid as _, new) };
        if r == 0 {
            self.flash(format!("{pname} ({pid}) nice {nice} -> {new}"));
        } else {
            self.flash(format!("renice {pname} ({pid}) failed: {}", std::io::Error::last_os_error()));
        }
    }

    fn open_detail(&mut self) {
        if let Some(p) = self.selected() {
            let pid = p.pid;
            let link = |n: &str| {
                std::fs::read_link(format!("/proc/{pid}/{n}"))
                    .map(|p| p.display().to_string())
                    .unwrap_or_else(|_| "-".into())
            };
            self.mode = Mode::Detail { pid, cwd: link("cwd"), exe: link("exe") };
            self.follow = true;
        }
    }

    // -------------------------------------------------------------- input

    pub fn on_key(&mut self, k: KeyEvent) {
        let ctrl = k.modifiers.contains(KeyModifiers::CONTROL);
        if ctrl && k.code == KeyCode::Char('c') {
            self.quit = true;
            return;
        }
        match &mut self.mode {
            Mode::Filter => {
                match k.code {
                    KeyCode::Esc => {
                        self.filter.clear();
                        self.mode = Mode::Normal;
                    }
                    KeyCode::Enter => self.mode = Mode::Normal,
                    KeyCode::Backspace => {
                        self.filter.pop();
                    }
                    KeyCode::Char(c) if !ctrl => self.filter.push(c),
                    KeyCode::Up => self.move_sel(-1),
                    KeyCode::Down => self.move_sel(1),
                    _ => {}
                }
                self.rebuild();
            }
            Mode::Kill { sel, pid, start } => match k.code {
                KeyCode::Esc | KeyCode::Char('q') | KeyCode::Char('k') => self.mode = Mode::Normal,
                KeyCode::Up => *sel = sel.saturating_sub(1),
                KeyCode::Down | KeyCode::Char('j') => *sel = (*sel + 1).min(SIGNALS.len() - 1),
                KeyCode::Enter => {
                    let (sig, name, _) = SIGNALS[*sel];
                    let (pid, start) = (*pid, *start);
                    self.mode = Mode::Normal;
                    self.signal(pid, start, sig, name);
                }
                _ => {}
            },
            Mode::Help | Mode::Detail { .. } => {
                if matches!(k.code, KeyCode::Esc | KeyCode::Char('q') | KeyCode::Enter | KeyCode::Char('?') | KeyCode::F(1)) {
                    self.mode = Mode::Normal;
                }
            }
            Mode::Themes { query, hits, sel, prev } => {
                let last = hits.len().saturating_sub(1);
                match k.code {
                    KeyCode::Esc => {
                        self.theme_idx = *prev;
                        self.mode = Mode::Normal;
                        return;
                    }
                    KeyCode::Enter => {
                        self.mode = Mode::Normal;
                        let name = theme::name(self.theme_idx);
                        let saved = self.config.as_deref().map(|p| config::save_theme(p, name));
                        self.flash(match saved {
                            Some(Ok(())) => format!("theme {name} saved"),
                            Some(Err(e)) => format!("theme {name} not saved: {e}"),
                            None => format!("theme {name}"),
                        });
                        return;
                    }
                    KeyCode::Up => *sel = sel.saturating_sub(1),
                    KeyCode::Down => *sel = (*sel + 1).min(last),
                    KeyCode::PageUp => *sel = sel.saturating_sub(10),
                    KeyCode::PageDown => *sel = (*sel + 10).min(last),
                    KeyCode::Home => *sel = 0,
                    KeyCode::End => *sel = last,
                    KeyCode::Backspace | KeyCode::Char(_) if !ctrl => {
                        if let KeyCode::Char(c) = k.code {
                            query.push(c);
                        } else {
                            query.pop();
                        }
                        *hits = theme::search(query);
                        *sel = hits.iter().position(|&i| i == self.theme_idx).unwrap_or(0);
                    }
                    _ => {}
                }
                // live preview
                if let Some(&i) = hits.get(*sel) {
                    self.theme_idx = i;
                }
            }
            Mode::Normal => self.on_normal_key(k),
        }
    }

    fn on_normal_key(&mut self, k: KeyEvent) {
        let page = self.list_area.height.max(2) as isize - 1;
        match k.code {
            KeyCode::Char('q') => self.quit = true,
            KeyCode::Up => self.move_sel(-1),
            KeyCode::Down | KeyCode::Char('j') => self.move_sel(1),
            KeyCode::PageUp => self.move_sel(-page),
            KeyCode::PageDown => self.move_sel(page),
            KeyCode::Home => self.move_sel(isize::MIN / 2),
            KeyCode::End => self.move_sel(isize::MAX / 2),
            KeyCode::Char('/') | KeyCode::F(3) => self.mode = Mode::Filter,
            KeyCode::Esc => {
                if !self.filter.is_empty() {
                    self.filter.clear();
                    self.rebuild();
                }
            }
            KeyCode::Char('t') | KeyCode::F(5) => {
                self.tree = !self.tree;
                self.rebuild();
            }
            KeyCode::Left if self.tree_shown() => self.fold(),
            KeyCode::Right if self.tree_shown() => self.unfold(),
            KeyCode::Char('c') => self.set_sort(SortKey::Cpu),
            KeyCode::Char('m') => self.set_sort(SortKey::Mem),
            KeyCode::Char('p') => self.set_sort(SortKey::Pid),
            KeyCode::Char('n') => self.set_sort(SortKey::Name),
            KeyCode::Char('u') => self.set_sort(SortKey::User),
            KeyCode::Char('e') => self.set_sort(SortKey::Time),
            KeyCode::Char('R') => self.set_sort(SortKey::Read),
            KeyCode::Char('W') => self.set_sort(SortKey::Write),
            KeyCode::Char('i') => self.show_io(!self.sys.procs.io_on()),
            KeyCode::Char('r') => {
                self.desc = !self.desc;
                self.follow = false;
                self.rebuild();
            }
            KeyCode::Char('k') | KeyCode::F(9) | KeyCode::Delete => {
                if let Some(p) = self.selected() {
                    self.mode = Mode::Kill { sel: 0, pid: p.pid, start: p.start };
                    self.follow = true;
                }
            }
            KeyCode::Char('[') | KeyCode::F(7) => self.renice(-1),
            KeyCode::Char(']') | KeyCode::F(8) => self.renice(1),
            KeyCode::Char(' ') => {
                self.paused = !self.paused;
                self.flash(if self.paused { "paused" } else { "resumed" });
            }
            KeyCode::Char('K') => {
                self.hide_kthreads = !self.hide_kthreads;
                self.flash(if self.hide_kthreads { "kernel threads hidden" } else { "kernel threads shown" });
                self.rebuild();
            }
            KeyCode::Char('T') => {
                self.mode = Mode::Themes { query: String::new(), hits: theme::search(""), sel: self.theme_idx, prev: self.theme_idx };
            }
            KeyCode::Char('+') | KeyCode::Char('=') => {
                self.interval = (self.interval + Duration::from_millis(250)).min(Duration::from_secs(10));
                self.flash(format!("refresh {} ms", self.interval.as_millis()));
            }
            KeyCode::Char('-') => {
                self.interval = self.interval.saturating_sub(Duration::from_millis(250)).max(Duration::from_millis(250));
                self.flash(format!("refresh {} ms", self.interval.as_millis()));
            }
            KeyCode::Enter => self.open_detail(),
            KeyCode::Char('?') | KeyCode::Char('h') | KeyCode::F(1) => self.mode = Mode::Help,
            _ => {}
        }
    }

    pub fn on_mouse(&mut self, m: MouseEvent) {
        if matches!(self.mode, Mode::Themes { .. }) {
            match m.kind {
                MouseEventKind::ScrollUp => self.on_key(KeyEvent::new(KeyCode::Up, KeyModifiers::NONE)),
                MouseEventKind::ScrollDown => self.on_key(KeyEvent::new(KeyCode::Down, KeyModifiers::NONE)),
                _ => {}
            }
            return;
        }
        if !matches!(self.mode, Mode::Normal) {
            return;
        }
        let a = self.list_area;
        let inside = m.column >= a.x && m.column < a.x + a.width && m.row >= a.y.saturating_sub(1) && m.row < a.y + a.height;
        match m.kind {
            MouseEventKind::ScrollUp if inside => self.move_sel(-3),
            MouseEventKind::ScrollDown if inside => self.move_sel(3),
            MouseEventKind::Down(MouseButton::Left) if inside => {
                if m.row + 1 == a.y {
                    let hit = self.header_cols.iter().find(|(x0, x1, _)| m.column >= *x0 && m.column < *x1).map(|c| c.2);
                    if let Some(k) = hit {
                        self.set_sort(k);
                    }
                } else if m.row >= a.y {
                    let idx = self.scroll + (m.row - a.y) as usize;
                    if let Some(r) = self.rows.get(idx) {
                        self.sel = Some(r.pid);
                        self.follow = true;
                    }
                }
            }
            _ => {}
        }
    }
}

/// The settings that decide which processes are listed, and in what order.
struct View<'a> {
    procs: &'a ProcStat,
    sort: SortKey,
    desc: bool,
    hide_kthreads: bool,
    folded: &'a FastSet<(u32, u64)>,
}

impl<'a> View<'a> {
    fn order(&self, a: &Proc, b: &Proc) -> Ordering {
        let users = &self.procs.users;
        let rates = |p: &Proc| p.io.and_then(|io| io.rates);
        let o = match self.sort {
            SortKey::Pid => a.pid.cmp(&b.pid),
            SortKey::User => users.get(&a.uid).cmp(&users.get(&b.uid)),
            SortKey::Pri => a.pri.cmp(&b.pri),
            SortKey::Nice => a.nice.cmp(&b.nice),
            SortKey::Threads => a.threads.cmp(&b.threads),
            SortKey::Virt => a.virt.cmp(&b.virt),
            SortKey::Res => a.rss.cmp(&b.rss),
            SortKey::Cpu => a.cpu.total_cmp(&b.cpu),
            SortKey::Mem => a.mem.total_cmp(&b.mem),
            SortKey::Time => a.ticks.cmp(&b.ticks),
            // unknown counts as less than zero
            SortKey::Read => rates(a).map_or(-1.0, |r| r.0).total_cmp(&rates(b).map_or(-1.0, |r| r.0)),
            SortKey::Write => rates(a).map_or(-1.0, |r| r.1).total_cmp(&rates(b).map_or(-1.0, |r| r.1)),
            SortKey::Name => a.name.to_ascii_lowercase().cmp(&b.name.to_ascii_lowercase()),
        };
        let o = if self.desc { o.reverse() } else { o };
        o.then(a.pid.cmp(&b.pid))
    }

    fn listed(&self) -> impl Iterator<Item = &'a Proc> {
        let hide = self.hide_kthreads;
        self.procs.map.values().filter(move |p| !(hide && is_kthread(p)))
    }

    /// Every process whose name, command, user or PID matches the lower-case `query`.
    fn flat_rows(&self, query: &str, out: &mut Vec<Row>) {
        let matches = |p: &&Proc| {
            query.is_empty()
                || contains_ci(&p.name, query)
                || contains_ci(&p.cmd, query)
                || self.procs.users.get(&p.uid).is_some_and(|u| contains_ci(u, query))
                || p.pid.to_string() == query
        };
        let mut v: Vec<&Proc> = self.listed().filter(matches).collect();
        v.sort_unstable_by(|a, b| self.order(a, b));
        out.extend(v.iter().map(|p| Row { pid: p.pid, depth: 0, mask: 0, last: false, kids: false, hidden: 0 }));
    }

    /// Children below their parent, sorted within each level.
    fn tree_rows(&self, out: &mut Vec<Row>) {
        let mut kids: FastMap<u32, Vec<&Proc>> = FastMap::default();
        let mut roots: Vec<&Proc> = Vec::new();
        for p in self.listed() {
            if p.ppid != 0 && p.ppid != p.pid && self.procs.map.contains_key(&p.ppid) {
                kids.entry(p.ppid).or_default().push(p);
            } else {
                roots.push(p);
            }
        }
        for v in kids.values_mut() {
            v.sort_unstable_by(|a, b| self.order(a, b));
        }
        roots.sort_unstable_by(|a, b| self.order(a, b));
        let n = roots.len();
        for (i, r) in roots.iter().enumerate() {
            self.push_subtree(r, 0, 0, i + 1 == n, &kids, out);
        }
    }

    fn push_subtree(&self, p: &Proc, depth: u8, mask: u64, last: bool, kids: &FastMap<u32, Vec<&Proc>>, out: &mut Vec<Row>) {
        let ch = kids.get(&p.pid).filter(|_| depth < 60);
        let folded = ch.is_some() && self.folded.contains(&(p.pid, p.start));
        let hidden = if folded { descendants(p.pid, kids, depth) } else { 0 };
        out.push(Row { pid: p.pid, depth, mask, last, kids: ch.is_some(), hidden });
        let Some(ch) = ch.filter(|_| !folded) else { return };
        let child_mask = if depth >= 1 && last { mask | (1u64 << (depth - 1)) } else { mask };
        for (i, c) in ch.iter().enumerate() {
            self.push_subtree(c, depth + 1, child_mask, i + 1 == ch.len(), kids, out);
        }
    }
}

/// How many processes are below `pid`, down to the depth the tree shows.
fn descendants(pid: u32, kids: &FastMap<u32, Vec<&Proc>>, depth: u8) -> u32 {
    match kids.get(&pid) {
        Some(ch) if depth < 60 => ch.iter().map(|c| 1 + descendants(c.pid, kids, depth + 1)).sum(),
        _ => 0,
    }
}

fn is_kthread(p: &Proc) -> bool {
    crate::collect::is_kthread(p.pid, p.ppid)
}

fn contains_ci(hay: &str, needle_lc: &str) -> bool {
    let (h, n) = (hay.as_bytes(), needle_lc.as_bytes());
    if n.is_empty() {
        return true;
    }
    if n.len() > h.len() {
        return false;
    }
    h.windows(n.len()).any(|w| w.eq_ignore_ascii_case(n))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn press(a: &mut App, code: KeyCode) {
        a.on_key(KeyEvent::new(code, KeyModifiers::NONE));
    }

    /// An app showing only the given processes. `rebuild` is used, never `refresh`, so /proc is not read again.
    fn with_procs(procs: Vec<Proc>) -> App {
        let mut a = App::new(Duration::from_secs(1), 0, false);
        a.sys.procs.map = procs.into_iter().map(|p| (p.pid, p)).collect();
        a.sel = None;
        a.rebuild();
        a
    }

    fn pids(a: &App) -> Vec<u32> {
        a.rows.iter().map(|r| r.pid).collect()
    }

    #[test]
    fn sorts_reverses_and_filters() {
        let mut a = with_procs(vec![
            Proc::fake(1, 0, "init", 0.5),
            Proc::fake(10, 1, "Bash", 30.0),
            Proc::fake(20, 1, "cargo", 90.0),
            Proc::fake(30, 2, "kworker", 99.0),
        ]);
        assert_eq!(pids(&a), [20, 10, 1], "busiest first, kernel threads hidden");
        press(&mut a, KeyCode::Char('n'));
        assert_eq!(pids(&a), [10, 20, 1], "names compare without case");
        press(&mut a, KeyCode::Char('r'));
        assert_eq!(pids(&a), [1, 20, 10]);
        press(&mut a, KeyCode::Char('K'));
        assert_eq!(pids(&a).len(), 4);

        press(&mut a, KeyCode::Char('/'));
        for c in "CAR".chars() {
            press(&mut a, KeyCode::Char(c));
        }
        assert_eq!(pids(&a), [20]);
        assert_eq!(a.sel, Some(20), "selection follows the filter");
        press(&mut a, KeyCode::Esc);
        assert!(a.filter.is_empty() && pids(&a).len() == 4);
    }

    #[test]
    fn sorts_by_disk_io_and_falls_back_when_hidden() {
        // pids above the kernel's limit, so sampling /proc finds nothing for them
        const P: u32 = 1 << 30;
        let mut a = with_procs((1..=3).map(|i| Proc::fake(P + i, 0, "x", i as f32)).collect());
        press(&mut a, KeyCode::Char('W'));
        assert!(a.sys.procs.io_on(), "sorting by writes shows the columns");
        for (i, rates) in [(1, (5.0, 0.0)), (2, (0.0, 9.0))] {
            let io = crate::collect::ProcIo { read: 0, written: 0, rates: Some(rates) };
            a.sys.procs.map.get_mut(&(P + i)).unwrap().io = Some(io);
        }
        a.rebuild();
        assert_eq!(pids(&a), [P + 2, P + 1, P + 3], "a process we cannot read comes last");
        press(&mut a, KeyCode::Char('R'));
        assert_eq!(pids(&a), [P + 1, P + 2, P + 3]);
        press(&mut a, KeyCode::Char('i'));
        assert!(!a.sys.procs.io_on() && a.sort == SortKey::Cpu);
        assert_eq!(pids(&a), [P + 3, P + 2, P + 1]);
    }

    #[test]
    fn tree_nests_children_under_parents() {
        let mut a = with_procs(vec![
            Proc::fake(1, 0, "init", 0.0),
            Proc::fake(5, 1, "sshd", 1.0),
            Proc::fake(6, 5, "zsh", 2.0),
            Proc::fake(7, 1, "cron", 5.0),
            Proc::fake(8, 99, "orphan", 0.0),
        ]);
        press(&mut a, KeyCode::Char('t'));
        let rows: Vec<(u32, u8, bool)> = a.rows.iter().map(|r| (r.pid, r.depth, r.last)).collect();
        assert_eq!(rows, [(1, 0, false), (7, 1, false), (5, 1, true), (6, 2, true), (8, 0, true)]);
    }

    #[test]
    fn selection_stays_on_its_process_and_clamps() {
        let mut a = with_procs((1..=5).map(|p| Proc::fake(p, 0, "x", p as f32)).collect());
        press(&mut a, KeyCode::Down);
        assert_eq!(a.sel, Some(4));
        a.sys.procs.map.get_mut(&4).unwrap().cpu = 100.0;
        a.rebuild();
        assert_eq!((a.sel, pids(&a)[0]), (Some(4), 4), "selection moved with the process");
        press(&mut a, KeyCode::End);
        press(&mut a, KeyCode::Down);
        assert_eq!(a.sel, Some(1));
        press(&mut a, KeyCode::Home);
        press(&mut a, KeyCode::Up);
        assert_eq!(a.sel, Some(4));
    }

    #[test]
    fn selection_stays_on_top_until_a_process_is_picked() {
        let mut a = with_procs((11..=13).map(|p| Proc::fake(p, 0, "x", p as f32)).collect());
        let busy = |a: &mut App, pid: u32, cpu: f32| {
            a.sys.procs.map.get_mut(&pid).unwrap().cpu = cpu;
            a.rebuild();
            a.sel
        };
        assert_eq!(busy(&mut a, 11, 50.0), Some(11), "nothing picked: the first row");
        press(&mut a, KeyCode::Enter);
        press(&mut a, KeyCode::Esc);
        assert_eq!(busy(&mut a, 12, 60.0), Some(11), "looked at details: that process");
        press(&mut a, KeyCode::Char('p'));
        press(&mut a, KeyCode::Char('c'));
        assert_eq!(a.sel, Some(12), "a new sort goes back to the top");
    }

    #[test]
    fn tree_branches_fold_and_unfold() {
        let mut a = with_procs(vec![
            Proc::fake(1, 0, "init", 0.0),
            Proc::fake(5, 1, "sshd", 3.0),
            Proc::fake(6, 5, "zsh", 2.0),
            Proc::fake(9, 6, "vim", 1.0),
            Proc::fake(7, 1, "cron", 1.0),
        ]);
        press(&mut a, KeyCode::Char('t'));
        let shown = |a: &App| a.rows.iter().map(|r| (r.pid, r.hidden)).collect::<Vec<_>>();
        a.sel = Some(5);
        press(&mut a, KeyCode::Left);
        assert_eq!(shown(&a), [(1, 0), (5, 2), (7, 0)], "sshd hides zsh and vim");
        press(&mut a, KeyCode::Left);
        assert_eq!(a.sel, Some(1), "Left on a folded branch goes to the parent");
        a.sys.procs.map.get_mut(&9).unwrap().cpu = 99.0;
        a.rebuild();
        assert_eq!(shown(&a)[1], (5, 2), "stays folded across refreshes");
        a.sel = Some(5);
        press(&mut a, KeyCode::Right);
        assert_eq!(shown(&a).len(), 5);

        press(&mut a, KeyCode::Left);
        a.sys.procs.map.get_mut(&5).unwrap().start = 1234; // sshd exited, its pid was reused
        a.rebuild();
        assert_eq!(shown(&a).len(), 5, "a new process with the same pid is not folded");
        press(&mut a, KeyCode::Char('/'));
        press(&mut a, KeyCode::Left);
        assert_eq!(a.filter, "", "arrows do nothing outside the tree");
    }

    fn sleeper() -> std::process::Child {
        std::process::Command::new("sleep").arg("30").spawn().expect("spawn sleep")
    }

    fn signalled(c: &mut std::process::Child) -> Option<i32> {
        use std::os::unix::process::ExitStatusExt;
        std::thread::sleep(Duration::from_millis(100));
        c.try_wait().unwrap().and_then(|s| s.signal())
    }

    #[test]
    fn signal_menu_targets_the_process_it_was_opened_on() {
        let (mut target, mut decoy) = (sleeper(), sleeper());
        let mut a = App::new(Duration::from_secs(1), 0, false);
        a.sel = Some(target.id());
        press(&mut a, KeyCode::Char('k'));
        a.sel = Some(decoy.id()); // a refresh moved the selection while the menu was open
        press(&mut a, KeyCode::Enter);
        assert_eq!(signalled(&mut target), Some(libc::SIGTERM));
        assert_eq!(signalled(&mut decoy), None);

        // the target exits while the menu is open: nothing is sent at all
        let mut gone = sleeper();
        a.sys.refresh();
        a.rebuild();
        a.sel = Some(gone.id());
        press(&mut a, KeyCode::Char('k'));
        gone.kill().unwrap();
        gone.wait().unwrap();
        a.sys.refresh();
        a.rebuild();
        a.sel = Some(decoy.id());
        press(&mut a, KeyCode::Enter);
        assert!(a.msg.as_ref().unwrap().0.contains("has exited"));
        assert_eq!(signalled(&mut decoy), None);
        decoy.kill().unwrap();
        decoy.wait().unwrap();
    }

    #[test]
    fn theme_picker_previews_restores_and_keeps() {
        let mut a = App::new(Duration::from_secs(1), 0, false);
        press(&mut a, KeyCode::Char('T'));
        press(&mut a, KeyCode::Up);
        assert_eq!(a.theme_idx, 0);
        press(&mut a, KeyCode::Down);
        assert_eq!(a.theme_idx, 1);
        press(&mut a, KeyCode::Esc);
        assert_eq!(a.theme_idx, 0);

        press(&mut a, KeyCode::Char('T'));
        for c in "solarized zzz".chars() {
            press(&mut a, KeyCode::Char(c));
        }
        press(&mut a, KeyCode::Down); // no matches: must not panic or change the theme
        for _ in 0..4 {
            press(&mut a, KeyCode::Backspace);
        }
        press(&mut a, KeyCode::End);
        press(&mut a, KeyCode::Enter);
        assert!(matches!(a.mode, Mode::Normal));
        assert!(a.theme().name.contains("solarized"));
    }
}
