//! The `overview` screen: one row per machine, then the busiest processes on every machine.

use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;
use ratatui::Frame;

use ttop_core::model::{CpuTemp, Proc};
use ttop_transport::fleet::LinkState;

use super::graph::Size;
use super::procs::NameRoom;
use super::temp::{heat_header, temp_header, HEAT_W, TEMP_W};
use super::theme::Role;
use super::{
    header_and_rows, name_width, status_word, GpuSummary, ListArea, Listing, Regions, Summary,
    View, Window,
};
use crate::app::{App, HostView};
use crate::fmt;

const NET_W: usize = 13;
const TOP_MIN: usize = 12;
const TOP_MAX: usize = 24;
/// On a crowded narrow screen the temperature may cut the top process down to this.
const TOP_CUT: usize = 5;
const GRAPH_MIN: usize = 8;
/// The busiest-processes panel shows only when this many rows fit.
const BUSY_MIN_ROWS: usize = 3;

/// Column widths of the machine table; `graph` 0 hides the CPU history.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Cols {
    name: usize,
    status: usize,
    meter: usize,
    graph: usize,
    temp: bool,
    /// The peak, the limit and the slowed share beside the temperature.
    heat: bool,
    net: bool,
    top: usize,
}

impl Cols {
    /// Meters shrink first, then the peak and limit go, the net column, and the temperature;
    /// the graph takes what is left.
    fn fit(inner: usize, app: &App) -> Cols {
        let name = name_width(app, (6, 16));
        let status = app
            .hosts
            .iter()
            .filter_map(|h| status_word(&h.state))
            .map(|(w, _)| w.chars().count())
            .max()
            .unwrap_or(1);
        let meter = match inner {
            w if w >= 140 => 10,
            w if w >= 110 => 6,
            _ => 4,
        };
        let mut rem = inner.saturating_sub(name + status + 2 * meter + 28);
        let temp = rem >= 1 + TEMP_W + 2 + TOP_CUT;
        if temp {
            rem -= 1 + TEMP_W;
        }
        let net = rem >= 2 + NET_W + 2 + TOP_MIN;
        if net {
            rem -= 2 + NET_W;
        }
        let heat = temp && rem >= HEAT_W + 2 + TOP_MIN;
        if heat {
            rem -= HEAT_W;
        }
        let top = rem.saturating_sub(2).min(TOP_MAX);
        let spare = rem.saturating_sub(top + 4);
        let graph = if spare >= GRAPH_MIN { spare } else { 0 };
        Cols {
            name,
            status,
            meter,
            graph,
            temp,
            heat,
            net,
            top,
        }
    }
}

struct HostRow<'h> {
    host: &'h HostView,
    sum: Summary,
    temp: CpuTemp,
    cols: Cols,
}

/// One process in the fleet-wide list.
struct Busy<'a> {
    host: &'a str,
    proc: &'a Proc,
}

/// Every live machine's top processes, in the order the last tick ranked them.
fn busiest(app: &App) -> Vec<Busy<'_>> {
    app.busiest
        .rows()
        .iter()
        .filter_map(|r| {
            let h = app.hosts.get(r.host)?;
            Some(Busy {
                host: &h.seed.name,
                proc: &r.proc,
            })
        })
        .collect()
}

impl View<'_> {
    pub(super) fn overview(&self, frame: &mut Frame, area: Rect) -> Regions {
        let machines = self.app.hosts.len() as u16 + 3;
        let rest = area.height.saturating_sub(machines) as usize;
        if rest < BUSY_MIN_ROWS + 3 {
            return Regions {
                hosts: Some(self.machines(frame, area)),
                ..Regions::default()
            };
        }
        let [top, bottom] =
            Layout::vertical([Constraint::Length(machines), Constraint::Min(0)]).areas(area);
        let hosts = self.machines(frame, top);
        self.busiest_panel(frame, bottom);
        Regions {
            hosts: Some(hosts),
            ..Regions::default()
        }
    }

    fn machines_title(&self) -> Vec<Span<'static>> {
        let hosts = &self.app.hosts;
        let live = hosts.iter().filter(|h| h.state == LinkState::Live).count();
        vec![
            Span::styled(
                " ttop ",
                self.theme.fg(Role::Accent).add_modifier(Modifier::BOLD),
            ),
            self.span(format!("{live} of {} live ", hosts.len()), Role::Label),
        ]
    }

    fn machines(&self, frame: &mut Frame, area: Rect) -> ListArea {
        let block = self.panel(self.machines_title());
        let inner = block.inner(area);
        frame.render_widget(block, area);
        let cols = Cols::fit(inner.width as usize, self.app);
        let [head, rows] = header_and_rows(inner);
        frame.render_widget(self.machines_header(cols), head);
        let count = self.app.hosts.len();
        let window = Window {
            selected: self.app.selected,
            rows: rows.height as usize,
            total: count,
        };
        let offset = window.offset_from(self.app.scroll.hosts);
        let visible = self.app.hosts.iter().enumerate().skip(offset);
        let lines = visible
            .take(window.rows)
            .map(|(i, host)| {
                self.host_line(&HostRow {
                    host,
                    sum: Summary::of(host),
                    temp: self.app.cpu_temp(i),
                    cols,
                })
            })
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
            count,
        }
    }

    fn machines_header(&self, c: Cols) -> Line<'static> {
        let mut text = format!(
            " {} {} {}",
            fmt::left("machine", c.name),
            " ".repeat(c.status),
            fmt::left("cpu", c.meter + 5)
        );
        if c.graph > 0 {
            text += &format!(" {} ", fmt::left("cpu history", c.graph));
        }
        if c.temp {
            text += &format!(" {}", temp_header());
        }
        if c.heat {
            text += &heat_header();
        }
        text += &format!(
            " {}  {}  {}",
            fmt::left("mem", c.meter + 5),
            fmt::right("gpu", 6),
            fmt::right("disk", 4)
        );
        if c.net {
            text += &format!("  {}", fmt::left("net in/out", NET_W));
        }
        text += "  top process";
        Line::styled(text, self.theme.fg(Role::Label))
    }

    fn host_line(&self, row: &HostRow) -> Line<'static> {
        let c = row.cols;
        let mut spans = self.host_name(row);
        spans.extend(self.pct_meter(row.sum.cpu, c.meter));
        if c.graph > 0 {
            spans.push(Span::raw(" "));
            let values = row.host.history.cpu.last(c.graph * 2);
            let size = Size {
                width: c.graph,
                height: 1,
            };
            spans.extend(
                self.theme
                    .graph(&values, size)
                    .into_iter()
                    .flat_map(|l| l.spans),
            );
            spans.push(Span::raw(" "));
        }
        spans.extend(self.temp_spans(row));
        spans.push(Span::raw(" "));
        spans.extend(self.pct_meter(row.sum.mem, c.meter));
        spans.extend(self.host_tail(row));
        let line = Line::from(spans);
        if row.sum.seeded {
            return line.patch_style(Style::new().add_modifier(Modifier::DIM));
        }
        line
    }

    /// The temperature columns; empty for a machine that is not live.
    fn temp_spans(&self, row: &HostRow) -> Vec<Span<'static>> {
        let c = row.cols;
        let width = usize::from(c.temp) * (1 + TEMP_W) + usize::from(c.heat) * HEAT_W;
        if row.host.state != LinkState::Live || row.host.snap.is_none() {
            return vec![self.span(fmt::left(" —", width), Role::Label)];
        }
        let mut spans = Vec::new();
        if c.temp {
            spans.push(Span::raw(" "));
            spans.extend(self.temp_cell(&row.temp));
        }
        if c.heat {
            spans.extend(self.heat_cells(&row.temp));
        }
        spans
    }

    fn host_name(&self, row: &HostRow) -> Vec<Span<'static>> {
        let c = row.cols;
        let bold = self.theme.fg(Role::Text).add_modifier(Modifier::BOLD);
        let (word, role) = status_word(&row.host.state).unwrap_or_else(|| ("●".into(), Role::Good));
        vec![
            Span::styled(fmt::left(&row.host.seed.name, c.name), bold),
            Span::raw(" "),
            self.span(fmt::left(&word, c.status), role),
            Span::raw(" "),
        ]
    }

    /// A meter and its percentage, or an empty meter and a dash.
    fn pct_meter(&self, pct: Option<f32>, width: usize) -> Vec<Span<'static>> {
        let Some(p) = pct else {
            let mut spans = self.theme.empty_meter(width);
            spans.push(self.span(fmt::right("—", 5), Role::Label));
            return spans;
        };
        let mut spans = self.theme.meter(p, width);
        spans.push(Span::styled(
            fmt::right(&format!("{p:.0}%"), 5),
            self.theme.alarm(p),
        ));
        spans
    }

    fn host_tail(&self, row: &HostRow) -> Vec<Span<'static>> {
        let s = &row.sum;
        let gpu = match s.gpu {
            GpuSummary::Busy(b) => {
                Span::styled(fmt::right(&format!("{b:.0}%"), 6), self.theme.alarm(b))
            }
            GpuSummary::Asleep => self.span(fmt::right("asleep", 6), Role::Sleep),
            GpuSummary::Unknown => self.span(fmt::right("—", 6), Role::Label),
        };
        let disk = match s.disk {
            Some(d) => Span::styled(fmt::right(&format!("{d:.0}%"), 4), self.theme.alarm(d)),
            None => self.span(fmt::right("—", 4), Role::Label),
        };
        let mut spans = vec![Span::raw("  "), gpu, Span::raw("  "), disk];
        if row.cols.net {
            spans.push(Span::raw("  "));
            spans.extend(self.net_cell(s));
        }
        spans.push(Span::raw("  "));
        spans.extend(self.top_cell(row));
        spans
    }

    fn net_cell(&self, s: &Summary) -> Vec<Span<'static>> {
        let Some(n) = s.net else {
            return vec![self.span(fmt::left("—", NET_W), Role::Label)];
        };
        vec![
            self.span("↓", Role::Label),
            self.span(fmt::right(&fmt::bytes(n.read_bps), 5), Role::Text),
            self.span(" ↑", Role::Label),
            self.span(fmt::right(&fmt::bytes(n.write_bps), 5), Role::Text),
        ]
    }

    fn top_cell(&self, row: &HostRow) -> Vec<Span<'static>> {
        let Some((name, pct)) = &row.sum.top else {
            let why = if row.sum.seeded { "last reading" } else { "" };
            return vec![self.span(why, Role::Label)];
        };
        let pct_text = format!(" {pct:.0}%");
        let room = row.cols.top.saturating_sub(pct_text.len());
        vec![
            self.span(fmt::clip(name, room), Role::Text),
            Span::styled(pct_text, self.theme.alarm(*pct)),
        ]
    }

    fn busiest_panel(&self, frame: &mut Frame, area: Rect) {
        let block = self.panel(vec![
            self.title("busiest processes"),
            self.span("on every machine ", Role::Label),
        ]);
        let inner = block.inner(area);
        frame.render_widget(block, area);
        let host_w = name_width(self.app, (6, 16));
        let room = NameRoom {
            name: 16,
            width: (inner.width as usize).saturating_sub(host_w + 40),
        };
        let mut lines = vec![self.busy_header(host_w)];
        for b in busiest(self.app)
            .iter()
            .take(inner.height.saturating_sub(1) as usize)
        {
            let mut spans = vec![
                self.span(format!(" {} ", fmt::left(b.host, host_w)), Role::Text),
                self.span(
                    format!("{} ", fmt::right(&b.proc.pid.to_string(), 7)),
                    Role::Label,
                ),
                self.span(format!("{} ", fmt::left(&b.proc.user, 9)), Role::Label),
            ];
            spans.extend(self.cpu_cells(b.proc.cpu_pct));
            spans.push(self.span(
                format!(" {}  ", fmt::right(&fmt::bytes(b.proc.rss), 6)),
                Role::Text,
            ));
            spans.extend(self.name_args(b.proc, room));
            lines.push(Line::from(spans));
        }
        frame.render_widget(Paragraph::new(lines), inner);
    }

    fn busy_header(&self, host_w: usize) -> Line<'static> {
        let text = format!(
            " {} {} {} {} {}  {}",
            fmt::left("machine", host_w),
            fmt::right("PID", 7),
            fmt::left("USER", 9),
            fmt::left(" CPU%", 11),
            fmt::right("MEM", 6),
            "COMMAND"
        );
        Line::styled(text, self.theme.fg(Role::Label))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ttop_transport::seed::SeedHost;

    fn app(names: &[&str]) -> App {
        let hosts = names
            .iter()
            .map(|n| {
                let seed = SeedHost {
                    name: n.to_string(),
                    ..SeedHost::default()
                };
                HostView::new(seed, LinkState::Live)
            })
            .collect();
        App::new(hosts)
    }

    #[test]
    fn the_graph_takes_the_spare_width_and_narrow_screens_drop_it() {
        let a = app(&["storage-nas03", "desk"]);
        let wide = Cols::fit(158, &a);
        assert_eq!((wide.meter, wide.net, wide.top), (10, true, TOP_MAX));
        assert!(wide.temp && wide.heat && wide.graph >= 20, "{wide:?}");
        let narrow = Cols::fit(78, &a);
        assert_eq!((narrow.graph, narrow.net, narrow.meter), (0, false, 4));
        assert!(narrow.temp && !narrow.heat, "{narrow:?}");
        assert!(narrow.top >= TOP_MIN, "{narrow:?}");
    }
}
