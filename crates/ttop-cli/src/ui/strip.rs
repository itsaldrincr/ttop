//! The persistent `fleet strip`: every machine as one cell, never split across lines.
//! Meter cells when they all fit; otherwise compact names coloured by CPU.

use ratatui::layout::Rect;
use ratatui::style::Modifier;
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, BorderType, Borders};
use ratatui::Frame;

use super::theme::Role;
use super::{name_width, status_word, Summary, View};
use crate::fmt;

const METER: usize = 4;
/// Two meters and the gap between them, or a status word, and the space before the next cell.
const BODY_W: usize = 11;
/// Spaces between compact names.
const GAP: usize = 2;
/// Compact names wrap onto at least this many rows before counting the rest as `+N`.
const COMPACT_ROWS: usize = 2;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Room {
    pub cell: usize,
    pub width: usize,
    pub rows: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Packing {
    pub per_row: usize,
    pub rows: usize,
    pub shown: usize,
}

/// As many whole cells as fit in `room`, leaving space for `+N` when some do not.
pub(super) fn pack(n: usize, room: Room) -> Packing {
    let per_row = (room.width / room.cell).max(1);
    let rows = n.div_ceil(per_row).clamp(1, room.rows.max(1));
    let fit = per_row * rows;
    if n <= fit {
        return Packing {
            per_row,
            rows,
            shown: n,
        };
    }
    let spare = room.width.saturating_sub(per_row * room.cell);
    let shown = if spare >= 4 { fit } else { fit - 1 };
    Packing {
        per_row,
        rows,
        shown,
    }
}

impl Packing {
    /// Each shown machine's cell in `inner`.
    fn cells(self, room: Room, inner: Rect) -> Vec<(Rect, usize)> {
        (0..self.shown)
            .map(|i| {
                let x = inner.x + ((i % self.per_row) * room.cell) as u16;
                let y = inner.y + (i / self.per_row) as u16;
                let rect = Rect::new(x, y, (room.cell - 1) as u16, 1).intersection(inner);
                (rect, i)
            })
            .collect()
    }
}

/// Where each name goes, as (x, row): in order, `GAP` apart, wrapping whole names,
/// and leaving room after the last for `+N` when some do not fit.
pub(super) fn flow(widths: &[usize], room: Room) -> Vec<(usize, usize)> {
    let mut placed = Vec::new();
    let (mut x, mut row) = (0, 0);
    for &w in widths {
        if x > 0 && x + w > room.width {
            (x, row) = (0, row + 1);
        }
        if row >= room.rows {
            break;
        }
        placed.push((x, row));
        x += w + GAP;
    }
    while let Some(&(x, _)) = placed.last().filter(|_| placed.len() < widths.len()) {
        let more = format!("+{}", widths.len() - placed.len()).len();
        if x + widths[placed.len() - 1] + GAP + more <= room.width {
            break;
        }
        placed.pop();
    }
    placed
}

/// Strip rows for a screen this tall: more machines show when there is room.
fn max_rows(height: u16) -> usize {
    match height {
        h if h >= 39 => 3,
        h if h >= 29 => 2,
        _ => 1,
    }
}

/// How the strip lays out its machines.
enum Plan {
    Meters { packing: Packing, room: Room },
    Names(Vec<(usize, usize)>),
}

impl Plan {
    fn rows(&self) -> usize {
        match self {
            Plan::Meters { packing, .. } => packing.rows,
            Plan::Names(placed) => placed.last().map_or(1, |(_, row)| row + 1),
        }
    }
}

impl View<'_> {
    /// Meter cells when every machine fits in `rows`, else compact names.
    fn strip_plan(&self, width: u16, rows: usize) -> Plan {
        let room = Room {
            cell: name_width(self.app, (4, 14)) + 1 + BODY_W + 1,
            width: width as usize,
            rows,
        };
        let n = self.app.hosts.len();
        let packing = pack(n, room);
        if packing.shown == n {
            return Plan::Meters { packing, room };
        }
        let widths: Vec<usize> = self
            .app
            .hosts
            .iter()
            .map(|h| h.seed.name.chars().count())
            .collect();
        let rows = rows.max(COMPACT_ROWS);
        Plan::Names(flow(&widths, Room { rows, ..room }))
    }

    /// The strip's height in `area` (the whole `detail` screen): a rule and its rows.
    pub(super) fn strip_height(&self, area: Rect) -> u16 {
        1 + self.strip_plan(area.width, max_rows(area.height)).rows() as u16
    }

    /// Draws the strip and returns each machine's cell, for clicks.
    pub(super) fn fleet_strip(&self, frame: &mut Frame, area: Rect) -> Vec<(Rect, usize)> {
        let inner = Block::new().borders(Borders::TOP).inner(area);
        let plan = self.strip_plan(inner.width, inner.height as usize);
        let legend = match plan {
            Plan::Meters { .. } => "cpu · mem ",
            Plan::Names(_) => "coloured by cpu ",
        };
        let block = Block::new()
            .borders(Borders::TOP)
            .border_type(BorderType::Rounded)
            .border_style(self.theme.fg(Role::Border))
            .title(Line::from(vec![
                self.title("fleet"),
                self.span(legend, Role::Label),
            ]));
        frame.render_widget(block, area);
        let cells: Vec<(Rect, usize)> = match &plan {
            Plan::Meters { packing, room } => packing.cells(*room, inner),
            Plan::Names(placed) => self.name_cells(placed, inner),
        };
        for (rect, i) in &cells {
            if *i == self.focus {
                frame
                    .buffer_mut()
                    .set_style(*rect, self.theme.bg(Role::Select));
            }
            let line = match plan {
                Plan::Meters { room, .. } => self.strip_cell(*i, room.cell - BODY_W - 2),
                Plan::Names(_) => Line::from(self.compact_name(*i)),
            };
            frame.render_widget(line, *rect);
        }
        self.more_mark(frame, &cells);
        cells
    }

    /// `+N` after the last cell, when some machines did not fit.
    fn more_mark(&self, frame: &mut Frame, cells: &[(Rect, usize)]) {
        let hidden = self.app.hosts.len().saturating_sub(cells.len());
        let Some((last, _)) = cells.last().filter(|_| hidden > 0) else {
            return;
        };
        let at = Rect::new(last.right() + GAP as u16, last.y, 5, 1).intersection(frame.area());
        frame.render_widget(self.span(format!("+{hidden}"), Role::Label), at);
    }

    fn name_cells(&self, placed: &[(usize, usize)], inner: Rect) -> Vec<(Rect, usize)> {
        let names = self.app.hosts.iter().map(|h| h.seed.name.chars().count());
        placed
            .iter()
            .zip(names)
            .enumerate()
            .map(|(i, (&(x, row), w))| {
                let rect = Rect::new(inner.x + x as u16, inner.y + row as u16, w as u16, 1);
                (rect.intersection(inner), i)
            })
            .collect()
    }

    /// A machine's name coloured by its CPU use, or by its status when not live.
    fn compact_name(&self, i: usize) -> Span<'static> {
        let Some(h) = self.app.hosts.get(i) else {
            return Span::raw("");
        };
        let style = match (status_word(&h.state), Summary::of(h).cpu) {
            (Some((_, role)), _) => self.theme.fg(role),
            (None, Some(cpu)) => self.theme.gradient(cpu),
            (None, None) => self.theme.fg(Role::Text),
        };
        if i == self.focus {
            let open = style.add_modifier(Modifier::BOLD | Modifier::UNDERLINED);
            return Span::styled(h.seed.name.clone(), open);
        }
        Span::styled(h.seed.name.clone(), style)
    }

    fn strip_cell(&self, i: usize, name_w: usize) -> Line<'static> {
        let Some(h) = self.app.hosts.get(i) else {
            return Line::default();
        };
        let name_style = if i == self.focus {
            self.theme.fg(Role::Accent).add_modifier(Modifier::BOLD)
        } else {
            self.theme.fg(Role::Text)
        };
        let mut spans = vec![Span::styled(
            fmt::left(&h.seed.name, name_w) + " ",
            name_style,
        )];
        if let Some((word, role)) = status_word(&h.state) {
            spans.push(self.span(fmt::left(&word, BODY_W), role));
            return Line::from(spans);
        }
        let s = Summary::of(h);
        for (k, v) in [s.cpu, s.mem].into_iter().enumerate() {
            if k > 0 {
                spans.push(Span::raw(" "));
            }
            spans.extend(v.map_or_else(
                || self.theme.empty_meter(METER),
                |p| self.theme.meter(p, METER),
            ));
        }
        Line::from(spans)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_strip_packs_whole_cells_and_counts_the_rest() {
        let room = |width, rows| Room {
            cell: 26,
            width,
            rows,
        };
        let all = pack(13, room(158, 3));
        assert_eq!((all.per_row, all.rows, all.shown), (6, 3, 13));
        let narrow = pack(13, room(78, 1));
        assert_eq!(
            (narrow.per_row, narrow.rows, narrow.shown),
            (3, 1, 2),
            "no room for +N"
        );
        let some = pack(13, room(82, 1));
        assert_eq!(some.shown, 3, "+N fits after three cells");
        assert_eq!(pack(0, room(78, 2)).rows, 1);
    }

    #[test]
    fn compact_names_wrap_whole_and_leave_room_for_the_count() {
        let room = |width, rows| Room {
            cell: 0,
            width,
            rows,
        };
        let fleet = [7, 8, 12, 12, 13, 5, 8, 4, 8, 3, 9, 6, 3];
        let placed = flow(&fleet, room(80, 2));
        assert_eq!(placed.len(), 13, "the whole fleet fits two lines at 80");
        assert_eq!((placed[6], placed[7]), ((69, 0), (0, 1)));
        assert_eq!(flow(&[5, 5, 5], room(12, 1)), vec![(0, 0)], "then +2");
        assert_eq!(flow(&[5, 5], room(12, 1)), vec![(0, 0), (7, 0)]);
    }
}
