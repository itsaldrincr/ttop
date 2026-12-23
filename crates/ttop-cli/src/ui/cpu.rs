//! The `detail` CPU panel: a total-CPU graph, per-core meters, temperature, and memory and swap meters.

use ratatui::layout::Rect;
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;
use ratatui::Frame;

use ttop_core::model::{percent, Snapshot};

use super::graph::Size;
use super::theme::Role;
use super::{fit_segments, View};
use crate::app::HostView;
use crate::fmt;

/// How per-core meters are laid out.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Grid {
    pub cols: usize,
    pub rows: usize,
    pub meter: usize,
    pub index: usize,
}

const CORE_GAP: usize = 2;
const AMOUNT_W: usize = 13;

/// The widest core meters whose grid fits `room`, else the narrowest cut to its height.
pub(super) fn core_grid(cores: usize, room: Size) -> Grid {
    let index = cores.saturating_sub(1).to_string().len();
    let fit = |meter: usize| {
        let cell = index + 1 + meter + 5 + CORE_GAP;
        let cols = ((room.width + CORE_GAP) / cell).max(1);
        Grid {
            cols,
            rows: cores.div_ceil(cols),
            meter,
            index,
        }
    };
    let narrowest = fit(2);
    [10, 8, 6, 4]
        .into_iter()
        .map(fit)
        .find(|g| g.rows <= room.height)
        .unwrap_or(Grid {
            rows: narrowest.rows.min(room.height),
            ..narrowest
        })
}

/// One used-of-total line: a label, a meter, the percentage, and the amounts.
pub(super) struct Usage {
    pub label: String,
    pub label_w: usize,
    pub used: u64,
    pub total: u64,
    pub width: usize,
}

/// Rows the CPU panel would like: a graph, the core grid, temperature, memory and swap.
pub(super) fn cpu_rows_wanted(s: &Snapshot, width: usize) -> usize {
    let cores = match s.cpu.cores.len() {
        0 => 0,
        n => core_grid(n, Size { width, height: n }).rows,
    };
    4 + cores + memory_rows(s)
}

fn memory_rows(s: &Snapshot) -> usize {
    1 + usize::from(s.mem.swap_total > 0)
}

impl View<'_> {
    pub(super) fn cpu_panel(&self, frame: &mut Frame, area: Rect) {
        let Some(h) = self.app.hosts.get(self.focus) else {
            return;
        };
        let Some(s) = &h.snap else { return };
        let block = self.panel(self.cpu_title(s, area.width.saturating_sub(3) as usize));
        let inner = block.inner(area);
        frame.render_widget(block, area);
        let size = Size {
            width: inner.width as usize,
            height: inner.height as usize,
        };
        frame.render_widget(Paragraph::new(self.cpu_lines(h, size)), inner);
    }

    /// Usage, load and pressure; a narrow panel drops the core count, then load 5/15 and PSI.
    fn cpu_title(&self, s: &Snapshot, width: usize) -> Vec<Span<'static>> {
        let c = &s.cpu;
        let mut segs = vec![
            (0, self.title("cpu")),
            (
                0,
                Span::styled(
                    format!("{:.0}%", c.usage_pct),
                    self.theme.alarm(c.usage_pct),
                ),
            ),
            (3, self.span(format!(" · {} cores", c.count), Role::Label)),
            (
                1,
                self.span(format!(" · load {:.2}", c.load[0]), Role::Label),
            ),
            (
                2,
                self.span(format!(" {:.2} {:.2}", c.load[1], c.load[2]), Role::Label),
            ),
        ];
        if let Some(p) = c.pressure_pct {
            segs.push((2, self.span(format!(" · psi {p:.1}%"), Role::Label)));
        }
        segs.push((0, Span::raw(" ")));
        fit_segments(segs, width)
    }

    fn cpu_lines(&self, h: &HostView, inner: Size) -> Vec<Line<'static>> {
        let Some(s) = &h.snap else { return Vec::new() };
        let mut below = vec![self.temp_line(&self.app.cpu_temp(self.focus), inner.width)];
        below.extend(self.memory_lines(s, inner.width));
        let room = Size {
            width: inner.width,
            height: inner.height.saturating_sub(below.len() + 1),
        };
        let cores = match s.cpu.cores.len() {
            0 => Vec::new(),
            n => self.core_lines(&s.cpu.cores, core_grid(n, room)),
        };
        let graph = Size {
            width: inner.width,
            height: inner
                .height
                .saturating_sub(cores.len() + below.len())
                .max(1),
        };
        let mut lines = self
            .theme
            .graph(&h.history.cpu.last(graph.width * 2), graph);
        lines.extend(cores);
        lines.extend(below);
        lines
    }

    fn core_lines(&self, cores: &[f32], grid: Grid) -> Vec<Line<'static>> {
        let rows = cores.chunks(grid.cols).take(grid.rows).enumerate();
        rows.map(|(r, chunk)| {
            let mut spans = Vec::new();
            for (c, pct) in chunk.iter().enumerate() {
                let index = (r * grid.cols + c).to_string();
                spans.push(self.span(fmt::right(&index, grid.index) + " ", Role::Label));
                spans.extend(self.theme.meter(*pct, grid.meter));
                spans.push(Span::styled(
                    fmt::right(&format!("{pct:.0}%"), 5),
                    self.theme.alarm(*pct),
                ));
                spans.push(Span::raw(" ".repeat(CORE_GAP)));
            }
            Line::from(spans)
        })
        .collect()
    }

    fn memory_lines(&self, s: &Snapshot, width: usize) -> Vec<Line<'static>> {
        let m = &s.mem;
        let mem = Usage {
            label: "mem".into(),
            label_w: 4,
            used: m.used,
            total: m.total,
            width,
        };
        let mut lines = vec![self.usage_line(&mem)];
        if m.swap_total > 0 {
            let swap = Usage {
                label: "swp".into(),
                used: m.swap_used,
                total: m.swap_total,
                ..mem
            };
            lines.push(self.usage_line(&swap));
        }
        lines
    }

    pub(super) fn usage_line(&self, u: &Usage) -> Line<'static> {
        let pct = percent(u.used, u.total);
        let meter = u
            .width
            .saturating_sub(u.label_w + 1 + 5 + 2 + AMOUNT_W)
            .max(4);
        let amount = format!("{} / {}", fmt::bytes(u.used), fmt::bytes(u.total));
        let mut spans = vec![self.span(fmt::left(&u.label, u.label_w) + " ", Role::Label)];
        spans.extend(self.theme.meter(pct, meter));
        spans.push(Span::styled(
            fmt::right(&format!("{pct:.0}%"), 5),
            self.theme.alarm(pct),
        ));
        spans.push(self.span(format!("  {}", fmt::right(&amount, AMOUNT_W)), Role::Text));
        Line::from(spans)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_core_grid_keeps_wide_meters_while_they_fit() {
        let wide = core_grid(
            12,
            Size {
                width: 78,
                height: 6,
            },
        );
        assert_eq!(
            (wide.cols, wide.rows, wide.meter, wide.index),
            (4, 3, 10, 2)
        );
        let tight = core_grid(
            12,
            Size {
                width: 38,
                height: 4,
            },
        );
        assert_eq!((tight.cols, tight.rows, tight.meter), (3, 4, 2));
        let cut = core_grid(
            64,
            Size {
                width: 38,
                height: 3,
            },
        );
        assert_eq!((cut.rows, cut.meter), (3, 2));
    }
}
