//! Rendering entry: `draw`, the shared `Summary` and `View`, and the regions a mouse can hit.

mod confirm;
mod cpu;
mod detail;
mod devices;
mod footer;
mod graph;
mod help;
mod meter;
mod overview;
mod procs;
mod strip;
mod temp;
#[cfg(test)]
mod tests;
mod theme;

use std::time::Instant;

use ratatui::layout::{Constraint, Layout, Position, Rect};
use ratatui::style::Modifier;
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, BorderType, Paragraph};
use ratatui::Frame;

use ttop_core::model::{Gpu, GpuPower, Rate, Snapshot};
use ttop_transport::fleet::LinkState;

use crate::app::{App, HostView, Screen, Scroll, Target};

use theme::Role;
pub use theme::Theme;

/// The smallest terminal every screen is laid out for.
const MIN_WIDTH: u16 = 80;
const MIN_HEIGHT: u16 = 24;

/// A machine's GPUs boiled down to one cell: the busiest, or why there is no number.
#[derive(Clone, Copy, Debug, PartialEq)]
enum GpuSummary {
    Busy(f32),
    Asleep,
    Unknown,
}

fn gpu_summary(gpus: &[Gpu]) -> GpuSummary {
    let busiest = gpus
        .iter()
        .filter(|g| g.power_state == GpuPower::Active)
        .filter_map(|g| g.busy_pct)
        .reduce(f32::max);
    match busiest {
        Some(b) => GpuSummary::Busy(b),
        None if gpus.iter().any(|g| g.power_state == GpuPower::Suspended) => GpuSummary::Asleep,
        None => GpuSummary::Unknown,
    }
}

/// One machine boiled down to what `overview` and the strip show.
struct Summary {
    cpu: Option<f32>,
    mem: Option<f32>,
    gpu: GpuSummary,
    disk: Option<f32>,
    net: Option<Rate>,
    top: Option<(String, f32)>,
    /// From a reading taken before ttop started, not a live probe.
    seeded: bool,
}

impl Summary {
    fn of(h: &HostView) -> Self {
        if let (Some(s), LinkState::Live) = (&h.snap, &h.state) {
            return Self::live(s);
        }
        let r = h.seed.reading.as_ref();
        Summary {
            cpu: r.map(|r| r.cpu_pct),
            mem: r.map(|r| r.mem_pct),
            gpu: GpuSummary::Unknown,
            disk: r.map(|r| r.disk_pct),
            net: None,
            top: None,
            seeded: r.is_some(),
        }
    }

    fn live(s: &Snapshot) -> Self {
        Summary {
            cpu: Some(s.cpu.usage_pct),
            mem: Some(s.mem.used_pct()),
            gpu: gpu_summary(&s.gpus),
            disk: s.mounts.iter().map(|m| m.used_pct()).reduce(f32::max),
            net: Some(s.net),
            top: s.procs.first().map(|p| (p.name.clone(), p.cpu_pct)),
            seeded: false,
        }
    }
}

/// What a machine's link shows instead of numbers; None while it is live.
fn status_word(state: &LinkState) -> Option<(String, Role)> {
    Some(match state {
        LinkState::Live => return None,
        LinkState::Connecting => ("connecting…".into(), Role::Warn),
        LinkState::Retrying { at, .. } => {
            let secs = at.saturating_duration_since(Instant::now()).as_secs();
            (format!("retry {secs}s"), Role::Warn)
        }
        LinkState::Asleep => ("asleep".into(), Role::Sleep),
        LinkState::Maintenance => ("maintenance".into(), Role::Sleep),
        LinkState::NotInstalled => ("no ttop".into(), Role::Bad),
        LinkState::Incompatible { probe } => (format!("probe v{probe}"), Role::Bad),
        LinkState::Unreachable => ("no ssh".into(), Role::Label),
    })
}

/// The longest machine name, within `min..=max`.
fn name_width(app: &App, (min, max): (usize, usize)) -> usize {
    app.hosts
        .iter()
        .map(|h| h.seed.name.chars().count())
        .max()
        .unwrap_or(min)
        .clamp(min, max)
}

/// Drops the highest-numbered segments until the rest fit `width`; 0 always stays.
fn fit_segments(mut segs: Vec<(u8, Span<'static>)>, width: usize) -> Vec<Span<'static>> {
    let total = |segs: &[(u8, Span)]| segs.iter().map(|(_, s)| s.width()).sum::<usize>();
    while total(&segs) > width {
        let lowest = segs
            .iter()
            .enumerate()
            .filter(|(_, (p, _))| *p > 0)
            .max_by_key(|(_, (p, _))| *p);
        let Some((i, _)) = lowest else { break };
        segs.remove(i);
    }
    segs.into_iter().map(|(_, s)| s).collect()
}

/// The app being drawn, its colours, and the machine in `detail` (`usize::MAX` in `overview`).
pub struct View<'a> {
    app: &'a App,
    theme: Theme,
    focus: usize,
}

impl<'a> View<'a> {
    pub fn new(app: &'a App, theme: Theme) -> Self {
        let focus = match app.screen {
            Screen::Overview => usize::MAX,
            Screen::Detail(h) => h,
        };
        View { app, theme, focus }
    }

    fn span(&self, text: impl Into<String>, role: Role) -> Span<'static> {
        Span::styled(text.into(), self.theme.fg(role))
    }

    fn panel(&self, title: Vec<Span<'static>>) -> Block<'static> {
        Block::bordered()
            .border_type(BorderType::Rounded)
            .border_style(self.theme.fg(Role::Border))
            .title(Line::from(title))
    }

    /// `text` as a panel title: bright and bold.
    fn title(&self, text: &str) -> Span<'static> {
        Span::styled(
            format!(" {text} "),
            self.theme.fg(Role::Text).add_modifier(Modifier::BOLD),
        )
    }

    /// A selected row: a subtle background and the accent `▌` marker; cell colours stay.
    fn marker(&self, frame: &mut Frame, row: Rect) {
        frame
            .buffer_mut()
            .set_style(row, self.theme.bg(Role::Select));
        let marker = Span::styled("▌", self.theme.fg(Role::Accent));
        frame.render_widget(marker, Rect { width: 1, ..row });
    }
}

/// The visible lines of a selectable list, and where they go.
struct Listing {
    rows: Rect,
    offset: usize,
    selected: usize,
    lines: Vec<Line<'static>>,
}

/// A panel's inside as its header row and the list rows under it.
fn header_and_rows(inner: Rect) -> [Rect; 2] {
    Layout::vertical([Constraint::Length(1), Constraint::Min(0)]).areas(inner)
}

impl View<'_> {
    /// Draws a list's visible lines after the marker column, marking the selected one.
    fn list(&self, frame: &mut Frame, listing: Listing) {
        let lines = listing.lines.into_iter().enumerate();
        for (y, (i, line)) in (listing.rows.y..).zip(lines) {
            let row = Rect {
                y,
                height: 1,
                ..listing.rows
            };
            if listing.offset + i == listing.selected {
                self.marker(frame, row);
            }
            let text = Rect {
                x: row.x + 1,
                width: row.width.saturating_sub(1),
                ..row
            };
            frame.render_widget(line, text);
        }
    }
}

/// A list on screen: where its rows are, and which item the top row shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ListArea {
    pub rows: Rect,
    pub offset: usize,
    pub count: usize,
}

impl ListArea {
    fn item_at(self, pos: Position) -> Option<usize> {
        let item = self.offset + pos.y.saturating_sub(self.rows.y) as usize;
        (self.rows.contains(pos) && item < self.count).then_some(item)
    }
}

/// What the last frame drew where, for mouse clicks and the next frame's scrolling.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Regions {
    pub hosts: Option<ListArea>,
    pub procs: Option<ListArea>,
    pub strip: Vec<(Rect, usize)>,
}

impl Regions {
    pub fn target_at(&self, pos: Position) -> Option<Target> {
        let host = self.hosts.and_then(|l| l.item_at(pos)).map(Target::Host);
        let proc = self.procs.and_then(|l| l.item_at(pos)).map(Target::Proc);
        let strip = self.strip.iter().find(|(r, _)| r.contains(pos));
        host.or(proc).or(strip.map(|(_, i)| Target::Strip(*i)))
    }

    /// The scroll offsets this frame used, keeping `prev` for lists not on screen.
    pub fn scroll(&self, prev: Scroll) -> Scroll {
        Scroll {
            hosts: self.hosts.map_or(prev.hosts, |l| l.offset),
            procs: self.procs.map_or(prev.procs, |l| l.offset),
        }
    }
}

/// A list's selection and size, to scroll it as little as keeps the selection on screen.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Window {
    selected: usize,
    rows: usize,
    total: usize,
}

impl Window {
    fn offset_from(self, prev: usize) -> usize {
        let last_start = self.total.saturating_sub(self.rows);
        let lowest = (self.selected + 1).saturating_sub(self.rows);
        prev.min(self.selected).min(last_start).max(lowest)
    }
}

pub fn draw(frame: &mut Frame, view: &View) -> Regions {
    let area = frame.area();
    if area.width < MIN_WIDTH || area.height < MIN_HEIGHT {
        too_small(frame, area);
        return Regions::default();
    }
    let [body, footer] = Layout::vertical([Constraint::Min(3), Constraint::Length(1)]).areas(area);
    let regions = match view.app.screen {
        Screen::Overview => view.overview(frame, body),
        Screen::Detail(_) => view.detail(frame, body),
    };
    view.footer(frame, footer);
    if view.app.help {
        view.help(frame);
    }
    if let Some(p) = &view.app.confirm {
        view.confirm(frame, p);
    }
    regions
}

fn too_small(frame: &mut Frame, area: Rect) {
    let text = format!(
        "ttop needs at least {MIN_WIDTH}×{MIN_HEIGHT} (now {}×{})",
        area.width, area.height
    );
    let row = Rect {
        y: area.y + area.height / 2,
        height: 1.min(area.height),
        ..area
    };
    frame.render_widget(Paragraph::new(text).centered(), row);
}
