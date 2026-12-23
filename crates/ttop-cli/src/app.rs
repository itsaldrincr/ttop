//! What the screen shows and how keys change it. No terminal or transport here:
//! keys become `Command`s that `main` carries out against the fleet.

use std::collections::VecDeque;
use std::time::{Duration, Instant};

use ttop_core::model::{CpuTemp, Proc, Snapshot};
use ttop_core::protocol::{Hello, ProbeMsg, Sig, SignalDone};
use ttop_core::view::{self, SortKey, ViewQuery};
use ttop_transport::fleet::LinkState;
use ttop_transport::seed::SeedHost;

use crate::busiest::Busiest;

/// Samples kept per series: 12.5 minutes at the summary tier, 5 at the full tier.
pub const HISTORY: usize = 300;

/// The newest `HISTORY` values of one series.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Ring(VecDeque<f32>);

impl Ring {
    pub fn push(&mut self, v: f32) {
        if self.0.len() == HISTORY {
            self.0.pop_front();
        }
        self.0.push_back(v);
    }

    /// The newest `n` values, oldest first.
    pub fn last(&self, n: usize) -> Vec<f32> {
        let skip = self.0.len().saturating_sub(n);
        self.0.iter().skip(skip).copied().collect()
    }
}

/// What the graphs draw: one ring per series, rates in bytes per second.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct History {
    pub cpu: Ring,
    pub mem: Ring,
    pub net_rx: Ring,
    pub net_tx: Ring,
    pub disk_read: Ring,
    pub disk_write: Ring,
    /// Busy percent per GPU, in snapshot order; an asleep GPU reads 0.
    pub gpus: Vec<Ring>,
}

impl History {
    fn record(&mut self, s: &Snapshot) {
        self.cpu.push(s.cpu.usage_pct);
        self.mem.push(s.mem.used_pct());
        self.net_rx.push(s.net.read_bps as f32);
        self.net_tx.push(s.net.write_bps as f32);
        self.disk_read.push(s.disk_io.read_bps as f32);
        self.disk_write.push(s.disk_io.write_bps as f32);
        self.gpus.resize_with(s.gpus.len(), Ring::default);
        for (ring, g) in self.gpus.iter_mut().zip(&s.gpus) {
            ring.push(g.busy_pct.unwrap_or(0.0));
        }
    }
}

pub struct HostView {
    pub seed: SeedHost,
    pub state: LinkState,
    pub hello: Option<Hello>,
    pub snap: Option<Snapshot>,
    pub history: History,
    pub last_seen: Option<Instant>,
}

impl HostView {
    pub fn new(seed: SeedHost, state: LinkState) -> Self {
        HostView {
            seed,
            state,
            hello: None,
            snap: None,
            history: History::default(),
            last_seen: None,
        }
    }

    fn record(&mut self, snap: Snapshot) {
        self.history.record(&snap);
        self.snap = Some(snap);
        self.last_seen = Some(Instant::now());
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Screen {
    Overview,
    Detail(usize),
}

/// A signal waiting for the user's yes.
#[derive(Clone, Debug, PartialEq)]
pub struct PendingSignal {
    pub host: usize,
    pub pid: u32,
    pub start: u64,
    pub user: String,
    pub name: String,
    pub command: String,
    pub signal: Sig,
}

/// What `main` must do after a key.
#[derive(Debug, PartialEq)]
pub enum Command {
    Focus(Option<usize>),
    Reconnect(usize),
    Signal(PendingSignal),
    Quit,
}

/// Where the process cursor is: the process it is on, and the row it was last
/// seen at, for when that process exits.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct ProcCursor {
    pub pid: u32,
    pub start: u64,
    pub row: usize,
}

/// The first row each list shows, as last drawn.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Scroll {
    pub hosts: usize,
    pub procs: usize,
}

/// What a mouse click landed on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Target {
    /// A machine's row in `overview`.
    Host(usize),
    /// A row of the process table, counted from the top of the table.
    Proc(usize),
    /// A machine's cell in the fleet strip.
    Strip(usize),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Pointer {
    /// Wheel steps, down positive.
    Wheel(isize),
    Click(Target),
}

pub struct App {
    pub hosts: Vec<HostView>,
    pub screen: Screen,
    pub selected: usize,
    /// The process the cursor is on, followed by PID and start time as the table re-sorts.
    pub cursor: ProcCursor,
    pub query: ViewQuery,
    pub editing_filter: bool,
    pub confirm: Option<PendingSignal>,
    pub notice: Option<(String, Instant)>,
    pub help: bool,
    pub scroll: Scroll,
    /// The fleet-wide busiest processes, re-ranked on a fixed tick.
    pub busiest: Busiest,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Key {
    Up,
    Down,
    PageUp,
    PageDown,
    Left,
    Right,
    Enter,
    Esc,
    Tab,
    BackTab,
    Backspace,
    F1,
    Char(char),
}

impl App {
    pub fn new(hosts: Vec<HostView>) -> Self {
        App {
            hosts,
            screen: Screen::Overview,
            selected: 0,
            cursor: ProcCursor::default(),
            query: ViewQuery::default(),
            editing_filter: false,
            confirm: None,
            notice: None,
            help: false,
            scroll: Scroll::default(),
            busiest: Busiest::default(),
        }
    }

    pub fn on_message(&mut self, host: usize, msg: ProbeMsg) {
        let Some(h) = self.hosts.get_mut(host) else {
            return;
        };
        match msg {
            ProbeMsg::Hello(hello) => h.hello = Some(hello),
            ProbeMsg::Snapshot(snap) => {
                self.busiest.observe(host, &snap.procs);
                h.record(*snap)
            }
            ProbeMsg::SignalDone(done) => {
                self.notice = Some((signal_notice(&h.seed.name, &done), Instant::now()))
            }
        }
    }

    /// A machine's CPU temperature; a virtual machine shows its host's.
    pub fn cpu_temp(&self, host: usize) -> CpuTemp {
        let live = |h: &HostView| {
            let snap = h.snap.as_ref().filter(|_| h.state == LinkState::Live);
            snap.map(|s| s.cpu.temp.clone()).unwrap_or_default()
        };
        let Some(h) = self.hosts.get(host) else {
            return CpuTemp::default();
        };
        let runs_on = h.seed.guest_of.as_ref();
        let physical = runs_on.and_then(|n| self.hosts.iter().find(|p| p.seed.name == *n));
        match physical {
            Some(p) => live(h).or_hosts((&p.seed.name, &live(p))),
            None => live(h),
        }
    }

    /// Re-ranks the busiest processes when their period is due; true when the order changed.
    pub fn tick(&mut self, now: Instant) -> bool {
        let live: Vec<bool> = self
            .hosts
            .iter()
            .map(|h| h.state == LinkState::Live)
            .collect();
        self.busiest.tick(now, &live)
    }

    pub fn notice_text(&self) -> Option<&str> {
        self.notice
            .as_ref()
            .filter(|(_, at)| at.elapsed() < Duration::from_secs(8))
            .map(|(t, _)| t.as_str())
    }

    /// The focused machine's processes, filtered and sorted for display.
    pub fn visible_procs(&self, host: usize) -> Vec<&Proc> {
        self.hosts
            .get(host)
            .and_then(|h| h.snap.as_ref())
            .map_or_else(Vec::new, |s| view::arrange(&s.procs, &self.query))
    }

    pub fn on_key(&mut self, key: Key) -> Option<Command> {
        if self.confirm.is_some() {
            return self.on_confirm_key(key);
        }
        if self.editing_filter {
            self.on_filter_key(key);
            return None;
        }
        if self.help || matches!(key, Key::F1 | Key::Char('?')) {
            return self.on_help_key(key);
        }
        match self.screen {
            Screen::Overview => self.on_overview_key(key),
            Screen::Detail(host) => self.on_detail_key(host, key),
        }
    }

    fn on_confirm_key(&mut self, key: Key) -> Option<Command> {
        let pending = self.confirm.take()?;
        match key {
            Key::Char('y') | Key::Char('Y') => Some(Command::Signal(pending)),
            _ => {
                self.notice = Some(("cancelled: nothing sent".into(), Instant::now()));
                None
            }
        }
    }

    fn on_help_key(&mut self, key: Key) -> Option<Command> {
        match key {
            Key::F1 | Key::Char('?') => self.help = !self.help,
            Key::Esc => self.help = false,
            Key::Char('q') => return Some(Command::Quit),
            _ => {}
        }
        None
    }

    /// A mouse action. Signals stay keyboard-only.
    pub fn on_pointer(&mut self, p: Pointer) -> Option<Command> {
        if self.confirm.is_some() || self.help || self.editing_filter {
            return None;
        }
        match (p, self.screen) {
            (Pointer::Wheel(by), Screen::Overview) => self.select_by(by),
            (Pointer::Wheel(by), Screen::Detail(h)) => self.move_cursor(h, by * 3),
            (Pointer::Click(Target::Host(i)), Screen::Overview) => return self.click_host(i),
            (Pointer::Click(Target::Proc(row)), Screen::Detail(h)) => self.place_cursor(h, row),
            (Pointer::Click(Target::Strip(i)), Screen::Detail(_)) => {
                return Some(self.open_detail(i))
            }
            _ => {}
        }
        None
    }

    fn select_by(&mut self, by: isize) {
        let last = self.hosts.len().saturating_sub(1);
        self.selected = self.selected.saturating_add_signed(by).min(last);
    }

    /// The first click selects a machine; a click on the selected one opens it.
    fn click_host(&mut self, i: usize) -> Option<Command> {
        if i >= self.hosts.len() {
            return None;
        }
        if self.selected == i {
            return Some(self.open_detail(i));
        }
        self.selected = i;
        None
    }

    fn on_filter_key(&mut self, key: Key) {
        match key {
            Key::Enter | Key::Esc => self.editing_filter = false,
            Key::Backspace => {
                self.query.filter.pop();
            }
            Key::Char(c) => self.query.filter.push(c),
            _ => {}
        }
        self.cursor = ProcCursor::default();
    }

    fn on_overview_key(&mut self, key: Key) -> Option<Command> {
        let n = self.hosts.len().max(1);
        match key {
            Key::Up | Key::Char('k') => self.selected = (self.selected + n - 1) % n,
            Key::Down | Key::Char('j') => self.selected = (self.selected + 1) % n,
            Key::Enter | Key::Right | Key::Char('l') => {
                return Some(self.open_detail(self.selected))
            }
            Key::Char('r') => return Some(Command::Reconnect(self.selected)),
            Key::Char('q') | Key::Esc => return Some(Command::Quit),
            _ => {}
        }
        None
    }

    fn on_detail_key(&mut self, host: usize, key: Key) -> Option<Command> {
        let n = self.hosts.len().max(1);
        match key {
            Key::Esc | Key::Left | Key::Char('h') => {
                self.screen = Screen::Overview;
                self.selected = host;
                return Some(Command::Focus(None));
            }
            Key::Tab => return Some(self.open_detail((host + 1) % n)),
            Key::BackTab => return Some(self.open_detail((host + n - 1) % n)),
            Key::Up | Key::Char('k') => self.move_cursor(host, -1),
            Key::Down | Key::Char('j') => self.move_cursor(host, 1),
            Key::PageUp => self.move_cursor(host, -20),
            Key::PageDown => self.move_cursor(host, 20),
            Key::Char('/') => self.editing_filter = true,
            Key::Char('t') => self.ask_signal(host, Sig::Term),
            Key::Char('K') => self.ask_signal(host, Sig::Kill),
            Key::Char('r') => return Some(Command::Reconnect(host)),
            Key::Char('q') => return Some(Command::Quit),
            Key::Char(c) => self.sort_by_key(c),
            _ => {}
        }
        None
    }

    fn sort_by_key(&mut self, c: char) {
        let key = match c {
            'c' => SortKey::Cpu,
            'm' => SortKey::Memory,
            'i' => SortKey::Io,
            'g' => SortKey::Gpu,
            'p' => SortKey::Pid,
            'n' => SortKey::Name,
            _ => return,
        };
        self.query.key = key;
        self.cursor = ProcCursor::default();
    }

    fn open_detail(&mut self, host: usize) -> Command {
        self.screen = Screen::Detail(host);
        self.selected = host;
        self.cursor = ProcCursor::default();
        Command::Focus(Some(host))
    }

    /// The row the cursor's process is on now, or its last row if it exited.
    pub fn cursor_row(&self, host: usize) -> usize {
        let procs = self.visible_procs(host);
        let c = self.cursor;
        procs
            .iter()
            .position(|p| p.pid == c.pid && p.start == c.start)
            .unwrap_or_else(|| c.row.min(procs.len().saturating_sub(1)))
    }

    pub fn move_cursor(&mut self, host: usize, by: isize) {
        let row = self.cursor_row(host).saturating_add_signed(by);
        self.place_cursor(host, row);
    }

    /// Puts the cursor on the process at `row`, clamped to the table.
    pub fn place_cursor(&mut self, host: usize, row: usize) {
        let procs = self.visible_procs(host);
        let row = row.min(procs.len().saturating_sub(1));
        self.cursor = match procs.get(row) {
            Some(p) => ProcCursor {
                pid: p.pid,
                start: p.start,
                row,
            },
            None => ProcCursor::default(),
        };
    }

    fn ask_signal(&mut self, host: usize, signal: Sig) {
        let row = self.cursor_row(host);
        let Some(p) = self.visible_procs(host).get(row).copied() else {
            return;
        };
        self.confirm = Some(PendingSignal {
            host,
            pid: p.pid,
            start: p.start,
            user: p.user.clone(),
            name: p.name.clone(),
            command: p.command.clone(),
            signal,
        });
    }
}

fn signal_notice(host: &str, done: &SignalDone) -> String {
    format!(
        "{} to PID {} on {host}: {}",
        done.signal.name(),
        done.pid,
        done.outcome.describe()
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn app_with_procs() -> App {
        let mut h = HostView::new(
            SeedHost {
                name: "host-a".into(),
                ..SeedHost::default()
            },
            LinkState::Live,
        );
        let procs = vec![
            Proc {
                pid: 10,
                start: 5,
                name: "a".into(),
                command: "a".into(),
                cpu_pct: 1.0,
                ..Proc::default()
            },
            Proc {
                pid: 20,
                start: 6,
                name: "b".into(),
                command: "b --x".into(),
                cpu_pct: 50.0,
                ..Proc::default()
            },
        ];
        h.record(Snapshot {
            procs,
            ..Snapshot::default()
        });
        App::new(vec![h])
    }

    #[test]
    fn kill_needs_an_explicit_yes() {
        let mut app = app_with_procs();
        assert_eq!(app.on_key(Key::Enter), Some(Command::Focus(Some(0))));
        app.on_key(Key::Char('K'));
        let pending = app.confirm.clone().expect("a prompt opens");
        assert_eq!(
            (pending.pid, pending.start, pending.signal),
            (20, 6, Sig::Kill)
        );
        assert_eq!(app.on_key(Key::Char('n')), None);
        assert!(app.confirm.is_none());
        app.on_key(Key::Char('t'));
        assert_eq!(
            app.on_key(Key::Char('y')),
            Some(Command::Signal(PendingSignal {
                signal: Sig::Term,
                ..pending
            }))
        );
    }

    #[test]
    fn filter_typing_does_not_trigger_keys() {
        let mut app = app_with_procs();
        app.on_key(Key::Enter);
        app.on_key(Key::Char('/'));
        for c in "Kq".chars() {
            assert_eq!(app.on_key(Key::Char(c)), None);
        }
        assert!(app.confirm.is_none());
        assert_eq!(app.query.filter, "Kq");
        app.on_key(Key::Enter);
        assert_eq!(app.on_key(Key::Esc), Some(Command::Focus(None)));
        assert_eq!(app.screen, Screen::Overview);
    }

    #[test]
    fn the_cursor_stays_on_its_process_when_the_table_re_sorts() {
        let mut app = app_with_procs();
        app.on_key(Key::Enter);
        app.on_key(Key::Down);
        assert_eq!(
            app.cursor.pid, 10,
            "row 1 is pid 10 (1% cpu) under the 50% one"
        );
        let mut snap = app.hosts[0].snap.clone().expect("a snapshot");
        snap.procs[0].cpu_pct = 90.0;
        app.hosts[0].record(snap);
        assert_eq!(app.cursor_row(0), 0, "pid 10 now sorts first");
        app.on_key(Key::Char('t'));
        assert_eq!(app.confirm.map(|p| p.pid), Some(10));
    }

    #[test]
    fn the_history_ring_keeps_the_newest_samples() {
        let mut ring = Ring::default();
        for v in 0..HISTORY + 5 {
            ring.push(v as f32);
        }
        assert_eq!(ring.last(2), vec![303.0, 304.0]);
        assert_eq!(ring.last(1000).len(), HISTORY);
        assert_eq!(ring.last(1000)[0], 5.0);
        let mut app = app_with_procs();
        let snap = app.hosts[0].snap.clone().expect("a snapshot");
        app.hosts[0].record(snap);
        assert_eq!(app.hosts[0].history.cpu.last(10).len(), 2);
    }

    #[test]
    fn help_toggles_with_question_mark_and_f1_and_closes_with_esc() {
        let mut app = app_with_procs();
        app.on_key(Key::Char('?'));
        assert!(app.help);
        assert_eq!(app.on_key(Key::Enter), None, "keys under help do nothing");
        assert_eq!(app.screen, Screen::Overview);
        app.on_key(Key::F1);
        assert!(!app.help);
        app.on_key(Key::F1);
        app.on_key(Key::Esc);
        assert!(!app.help);
    }

    #[test]
    fn a_click_selects_and_a_second_click_opens() {
        let mut app = app_with_procs();
        app.hosts
            .push(HostView::new(SeedHost::default(), LinkState::Asleep));
        assert_eq!(app.on_pointer(Pointer::Click(Target::Host(1))), None);
        assert_eq!(app.selected, 1);
        assert_eq!(
            app.on_pointer(Pointer::Click(Target::Host(1))),
            Some(Command::Focus(Some(1)))
        );
        assert_eq!(
            app.on_pointer(Pointer::Click(Target::Strip(0))),
            Some(Command::Focus(Some(0)))
        );
        app.on_pointer(Pointer::Click(Target::Proc(1)));
        assert_eq!(app.cursor.pid, 10);
        app.on_pointer(Pointer::Wheel(-1));
        assert_eq!(app.cursor.pid, 20);
    }

    #[test]
    fn the_mouse_never_answers_a_signal_prompt() {
        let mut app = app_with_procs();
        app.on_key(Key::Enter);
        app.on_key(Key::Char('K'));
        assert_eq!(app.on_pointer(Pointer::Click(Target::Proc(0))), None);
        assert_eq!(app.on_pointer(Pointer::Click(Target::Strip(0))), None);
        assert!(app.confirm.is_some(), "only y answers");
    }

    #[test]
    fn the_wheel_moves_the_overview_selection_without_wrapping() {
        let mut app = app_with_procs();
        app.on_pointer(Pointer::Wheel(-1));
        assert_eq!(app.selected, 0);
        app.on_pointer(Pointer::Wheel(5));
        assert_eq!(app.selected, 0, "one machine");
    }
}
