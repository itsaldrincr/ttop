//! The help overlay: keys by screen, what colours and states mean, and the probe's own cost.

use ratatui::layout::Rect;
use ratatui::style::Modifier;
use ratatui::text::{Line, Span};
use ratatui::widgets::{Clear, Paragraph};
use ratatui::Frame;

use super::theme::Role;
use super::View;
use crate::app::Screen;
use crate::fmt;

type Entry = (&'static str, &'static str);

const OVERVIEW_KEYS: [Entry; 6] = [
    ("↑↓ j k", "select a machine"),
    ("↵ → l", "open it"),
    ("r", "retry its link now"),
    ("q esc", "quit"),
    ("click", "select; again opens"),
    ("wheel", "move the selection"),
];

const DETAIL_KEYS: [Entry; 8] = [
    ("↑↓ PgUp PgDn", "move in the table"),
    ("tab ⇧tab", "next / prev machine"),
    ("/", "filter processes"),
    ("c m i g p n", "sort by header letter"),
    ("t  K", "SIGTERM / SIGKILL"),
    ("y", "send it; else cancel"),
    ("esc ← h", "back to the overview"),
    ("click", "a row, or a machine"),
];

const STATES: [(&str, Role, &str); 5] = [
    ("●", Role::Good, "live: connected, numbers are current"),
    (
        "asleep",
        Role::Sleep,
        "sleeps until woken; ttop never wakes it or retries",
    ),
    (
        "maintenance",
        Role::Sleep,
        "marked in maintenance; ttop leaves it alone",
    ),
    (
        "no ttop",
        Role::Bad,
        "answers ssh, but ttop is not installed there",
    ),
    (
        "retry 8s",
        Role::Warn,
        "link lost; reconnects in 8 s, r retries now",
    ),
];

const KEY_W: usize = 13;
const COL_W: usize = 38;
const BOX_W: u16 = 80;
const BOX_H: u16 = 22;

impl View<'_> {
    pub(super) fn help(&self, frame: &mut Frame) {
        let area = frame.area();
        let width = BOX_W.min(area.width);
        let height = BOX_H.min(area.height);
        let rect = Rect::new(
            area.x + (area.width - width) / 2,
            area.y + (area.height - height) / 2,
            width,
            height,
        );
        let block = self.panel(vec![
            self.title("help"),
            self.span("? F1 esc close ", Role::Label),
        ]);
        let mut lines = self.key_lines();
        lines.push(Line::default());
        lines.extend(self.colour_lines());
        lines.push(Line::default());
        lines.push(self.cost_line());
        frame.render_widget(Clear, rect);
        frame.render_widget(Paragraph::new(lines).block(block), rect);
    }

    /// Overview keys on the left, detail keys on the right.
    fn key_lines(&self) -> Vec<Line<'static>> {
        let bold = self.theme.fg(Role::Text).add_modifier(Modifier::BOLD);
        let mut lines = vec![Line::from(vec![
            Span::styled(fmt::left(" overview", COL_W), bold),
            Span::styled("detail", bold),
        ])];
        for i in 0..OVERVIEW_KEYS.len().max(DETAIL_KEYS.len()) {
            let mut spans = vec![Span::raw(" ")];
            spans.extend(self.entry(OVERVIEW_KEYS.get(i), COL_W - 1));
            spans.extend(self.entry(DETAIL_KEYS.get(i), COL_W));
            lines.push(Line::from(spans));
        }
        lines
    }

    fn entry(&self, entry: Option<&Entry>, width: usize) -> Vec<Span<'static>> {
        let Some((key, what)) = entry else {
            return vec![Span::raw(" ".repeat(width))];
        };
        let key_style = self.theme.fg(Role::Accent).add_modifier(Modifier::BOLD);
        vec![
            Span::styled(fmt::left(key, KEY_W), key_style),
            self.span(fmt::left(what, width - KEY_W), Role::Text),
        ]
    }

    fn colour_lines(&self) -> Vec<Line<'static>> {
        let mut meters = vec![Span::raw(" ")];
        for pct in [20.0, 55.0, 95.0] {
            meters.extend(self.theme.meter(pct, 6));
            meters.push(Span::raw(" "));
        }
        meters.push(self.span(" meters and graphs: use, low to high", Role::Text));
        let numbers = Line::from(vec![
            self.span(format!(" {}", fmt::left("45%", KEY_W - 1)), Role::Text),
            self.span("numbers turn ", Role::Text),
            self.span("yellow at 80%", Role::Warn),
            self.span(" and ", Role::Text),
            self.span("red at 90%", Role::Bad),
        ]);
        let mut lines = vec![Line::from(meters), numbers];
        for (word, role, what) in STATES {
            lines.push(Line::from(vec![
                self.span(format!(" {}", fmt::left(word, KEY_W - 1)), role),
                self.span(what, Role::Text),
            ]));
        }
        lines.push(Line::from(self.span(
            " a dim row is a reading from before ttop started",
            Role::Label,
        )));
        lines
    }

    /// What the probe costs on the open (or selected) machine.
    fn cost_line(&self) -> Line<'static> {
        let host = match self.app.screen {
            Screen::Detail(h) => h,
            Screen::Overview => self.app.selected,
        };
        let Some(h) = self.app.hosts.get(host) else {
            return Line::default();
        };
        let text = match &h.snap {
            Some(s) => format!(
                " probe on {}: {:.1}% of a core, {:.1} ms CPU per reading, {} memory",
                h.seed.name,
                s.cost.cpu_pct,
                s.cost.sample_cpu_us as f64 / 1000.0,
                fmt::bytes(s.cost.rss)
            ),
            None => format!(" probe on {}: no reading yet", h.seed.name),
        };
        Line::from(self.span(text, Role::Label))
    }
}
