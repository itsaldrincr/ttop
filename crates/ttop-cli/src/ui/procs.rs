//! The process table in `detail`, and process cells shared with `overview`.

use ratatui::layout::Rect;
use ratatui::style::Modifier;
use ratatui::text::{Line, Span};
use ratatui::Frame;

use ttop_core::model::Proc;
use ttop_core::view::SortKey;

use super::theme::Role;
use super::{header_and_rows, ListArea, Listing, View, Window};
use crate::fmt;

/// Room for a process's name column and, after it, its arguments.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct NameRoom {
    pub name: usize,
    pub width: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Align {
    Left,
    Right,
}

/// One header label: its width, alignment, and the sort key whose letter it starts with.
struct Head {
    label: &'static str,
    width: usize,
    align: Align,
    key: Option<SortKey>,
}

impl From<(&'static str, usize, Align, Option<SortKey>)> for Head {
    fn from((label, width, align, key): (&'static str, usize, Align, Option<SortKey>)) -> Self {
        Head {
            label,
            width,
            align,
            key,
        }
    }
}

const IO_W: usize = 11;
const GPU_W: usize = 9;
const NAME_W: usize = 16;
/// PID, user, CPU% and meter, memory, state and age, with their gaps and the marker.
const FIXED_W: usize = 1 + 7 + 1 + 9 + 1 + 11 + 1 + 6 + 1 + 1 + 1 + 6 + 1;
/// Optional columns show only while the arguments keep this much room.
const ARGS_MIN: usize = 12;

/// Which optional columns the table has room and reason to show.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct ProcCols {
    io: bool,
    gpu: bool,
    args: usize,
}

impl ProcCols {
    fn fit(width: usize, procs: &[&Proc]) -> Self {
        let has_io = procs
            .iter()
            .any(|p| p.io.is_some_and(|r| r.read_bps + r.write_bps > 0));
        let has_gpu = procs
            .iter()
            .any(|p| p.gpu_pct.is_some_and(|g| g > 0.0) || p.gpu_mem.is_some_and(|m| m > 0));
        let mut args = width.saturating_sub(FIXED_W + NAME_W + 1);
        let io = has_io && args >= IO_W + 1 + ARGS_MIN;
        if io {
            args -= IO_W + 1;
        }
        let gpu = has_gpu && args >= GPU_W + 1 + ARGS_MIN;
        if gpu {
            args -= GPU_W + 1;
        }
        ProcCols { io, gpu, args }
    }
}

fn io_text(p: &Proc) -> String {
    match p.io {
        Some(r) if r.read_bps + r.write_bps > 0 => {
            format!("{}/{}", fmt::bytes(r.read_bps), fmt::bytes(r.write_bps))
        }
        _ => String::new(),
    }
}

fn gpu_text(p: &Proc) -> String {
    match (p.gpu_pct, p.gpu_mem) {
        (Some(pct), Some(mem)) if mem > 0 => format!("{pct:.0}% {}", fmt::bytes(mem)),
        (Some(pct), _) if pct > 0.0 => format!("{pct:.0}%"),
        _ => String::new(),
    }
}

impl View<'_> {
    /// CPU% as a number and a 5-cell meter, 11 cells wide.
    pub(super) fn cpu_cells(&self, pct: f32) -> Vec<Span<'static>> {
        let mut spans = vec![
            self.span(fmt::right(&format!("{pct:.1}"), 5), Role::Text),
            Span::raw(" "),
        ];
        spans.extend(self.theme.meter(pct, 5));
        spans
    }

    /// The process's name in bold, then its arguments dim.
    pub(super) fn name_args(&self, p: &Proc, room: NameRoom) -> Vec<Span<'static>> {
        let (name, args) = fmt::command_parts(&p.name, &p.command);
        let bold = self.theme.fg(Role::Text).add_modifier(Modifier::BOLD);
        vec![
            Span::styled(fmt::left(&name, room.name), bold),
            Span::raw(" "),
            self.span(
                fmt::clip(&args, room.width.saturating_sub(room.name + 1)),
                Role::Label,
            ),
        ]
    }

    fn proc_title(&self, shown: usize) -> Vec<Span<'static>> {
        let row = if shown == 0 {
            0
        } else {
            self.app.cursor_row(self.focus) + 1
        };
        let mut title = vec![
            self.title("processes"),
            self.span(format!("{row}/{shown} "), Role::Label),
        ];
        let filter = &self.app.query.filter;
        if !filter.is_empty() || self.app.editing_filter {
            title.push(self.span("· filter ", Role::Label));
            title.push(self.span(format!("\"{filter}\" "), Role::Accent));
        }
        title
    }

    pub(super) fn process_table(&self, frame: &mut Frame, area: Rect) -> ListArea {
        let procs = self.app.visible_procs(self.focus);
        let block = self.panel(self.proc_title(procs.len()));
        let inner = block.inner(area);
        frame.render_widget(block, area);
        let cols = ProcCols::fit(inner.width as usize, &procs);
        let [head, rows] = header_and_rows(inner);
        frame.render_widget(self.proc_header(cols), head);
        let window = Window {
            selected: self.app.cursor_row(self.focus),
            rows: rows.height as usize,
            total: procs.len(),
        };
        let offset = window.offset_from(self.app.scroll.procs);
        let visible = procs.iter().skip(offset).take(window.rows);
        let lines = visible
            .map(|p| Line::from(self.proc_spans(p, cols)))
            .collect();
        let listing = Listing {
            rows,
            offset,
            selected: window.selected,
            lines,
        };
        self.list(frame, listing);
        ListArea {
            rows,
            offset,
            count: procs.len(),
        }
    }

    fn proc_spans(&self, p: &Proc, cols: ProcCols) -> Vec<Span<'static>> {
        let mut spans = vec![
            self.span(
                format!("{} ", fmt::right(&p.pid.to_string(), 7)),
                Role::Label,
            ),
            self.span(format!("{} ", fmt::left(&p.user, 9)), Role::Label),
        ];
        spans.extend(self.cpu_cells(p.cpu_pct));
        spans.push(self.span(
            format!(" {}", fmt::right(&fmt::bytes(p.rss), 6)),
            Role::Text,
        ));
        spans.push(self.span(format!(" {}", p.state), Role::Label));
        if cols.io {
            spans.push(self.span(format!(" {}", fmt::right(&io_text(p), IO_W)), Role::Text));
        }
        if cols.gpu {
            spans.push(self.span(format!(" {}", fmt::right(&gpu_text(p), GPU_W)), Role::Text));
        }
        spans.push(self.span(
            format!(" {} ", fmt::right(&fmt::age(p.age_s), 6)),
            Role::Label,
        ));
        let room = NameRoom {
            name: NAME_W,
            width: NAME_W + 1 + cols.args,
        };
        spans.extend(self.name_args(p, room));
        spans
    }

    fn proc_header(&self, cols: ProcCols) -> Line<'static> {
        let mut heads = vec![
            ("PID", 7, Align::Right, Some(SortKey::Pid)),
            ("USER", 9, Align::Left, None),
            ("CPU%", 5, Align::Right, Some(SortKey::Cpu)),
            ("", 5, Align::Left, None),
            ("MEM", 6, Align::Right, Some(SortKey::Memory)),
            ("S", 1, Align::Left, None),
        ];
        if cols.io {
            heads.push(("IO r/w", IO_W, Align::Right, Some(SortKey::Io)));
        }
        if cols.gpu {
            heads.push(("GPU", GPU_W, Align::Right, Some(SortKey::Gpu)));
        }
        heads.push(("AGE", 6, Align::Right, None));
        heads.push(("NAME", NAME_W, Align::Left, Some(SortKey::Name)));
        heads.push(("ARGS", 4, Align::Left, None));
        let mut spans = vec![Span::raw(" ")];
        for h in heads.into_iter().map(Head::from) {
            spans.extend(self.head_cell(&h));
            spans.push(Span::raw(" "));
        }
        Line::from(spans)
    }

    /// A header label: its sort-key letter underlined, and `▼`/`▲` in the accent when sorted by it.
    fn head_cell(&self, h: &Head) -> Vec<Span<'static>> {
        let label = self.theme.fg(Role::Label).add_modifier(Modifier::BOLD);
        let sorted = h.key.is_some_and(|k| k == self.app.query.key);
        let arrow = match self.app.query.key {
            _ if !sorted => "",
            SortKey::Pid | SortKey::Name => "▲",
            _ => "▼",
        };
        let pad = " ".repeat(
            h.width
                .saturating_sub(h.label.chars().count() + arrow.chars().count()),
        );
        let (first, rest) = h.label.split_at(h.label.len().min(1));
        let first_style = if h.key.is_some() {
            label.add_modifier(Modifier::UNDERLINED)
        } else {
            label
        };
        let mut spans = vec![
            Span::styled(first.to_string(), first_style),
            Span::styled(rest.to_string(), label),
            Span::styled(
                arrow,
                self.theme.fg(Role::Accent).add_modifier(Modifier::BOLD),
            ),
        ];
        match h.align {
            Align::Right => spans.insert(0, Span::raw(pad)),
            Align::Left => spans.push(Span::raw(pad)),
        }
        spans
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ttop_core::model::Rate;

    #[test]
    fn io_and_gpu_columns_show_only_when_some_row_uses_them() {
        let idle = Proc::default();
        let busy = Proc {
            io: Some(Rate {
                read_bps: 10,
                write_bps: 0,
            }),
            gpu_pct: Some(3.0),
            ..Proc::default()
        };
        let none = ProcCols::fit(158, &[&idle]);
        assert_eq!((none.io, none.gpu), (false, false));
        let both = ProcCols::fit(158, &[&idle, &busy]);
        assert_eq!((both.io, both.gpu), (true, true));
        let narrow = ProcCols::fit(78, &[&busy]);
        assert_eq!(
            (narrow.io, narrow.gpu),
            (false, false),
            "arguments keep their room"
        );
        assert_eq!(gpu_text(&busy), "3%");
        assert_eq!(io_text(&busy), "10B/0B");
    }
}
