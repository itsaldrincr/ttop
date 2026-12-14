//! The `detail` screen: header, CPU and devices panels, the process table, and the fleet strip.

use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::Modifier;
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;
use ratatui::Frame;

use ttop_transport::fleet::LinkState;

use super::cpu::cpu_rows_wanted;
use super::devices::device_rows_wanted;
use super::theme::Role;
use super::{fit_segments, status_word, Regions, View};
use crate::app::HostView;
use crate::fmt;

/// The process table keeps at least its header and five rows.
const PROC_MIN: u16 = 8;

fn wait_text(h: &HostView) -> String {
    match status_word(&h.state) {
        Some((word, _)) if h.state != LinkState::Connecting => format!("no live data: {word}"),
        _ => "waiting for the first reading…".into(),
    }
}

impl View<'_> {
    pub(super) fn detail(&self, frame: &mut Frame, area: Rect) -> Regions {
        let Some(h) = self.app.hosts.get(self.focus) else {
            return Regions::default();
        };
        let [head, body, strip] = Layout::vertical([
            Constraint::Length(1),
            Constraint::Min(0),
            Constraint::Length(self.strip_height(area)),
        ])
        .areas(area);
        frame.render_widget(self.detail_header(h, head.width as usize), head);
        let strip = self.fleet_strip(frame, strip);
        if h.snap.is_none() {
            let wait = Paragraph::new(self.span(wait_text(h), Role::Label));
            frame.render_widget(wait.block(self.panel(vec![self.title("cpu")])), body);
            return Regions {
                strip,
                ..Regions::default()
            };
        }
        let [top, procs] = Layout::vertical([
            Constraint::Length(self.top_height(body)),
            Constraint::Min(0),
        ])
        .areas(body);
        let [left, right] =
            Layout::horizontal([Constraint::Percentage(50), Constraint::Percentage(50)]).areas(top);
        self.cpu_panel(frame, left);
        self.devices_panel(frame, right);
        Regions {
            procs: Some(self.process_table(frame, procs)),
            strip,
            hosts: None,
        }
    }

    /// As tall as the fuller panel wants, leaving the process table its minimum.
    fn top_height(&self, body: Rect) -> u16 {
        let Some(s) = self.app.hosts.get(self.focus).and_then(|h| h.snap.as_ref()) else {
            return 3;
        };
        let half = (body.width / 2).saturating_sub(2) as usize;
        let want = cpu_rows_wanted(s, half).max(device_rows_wanted(s)) as u16 + 2;
        let most = body.height.saturating_sub(PROC_MIN);
        want.min(most).max(5.min(most))
    }

    /// Name, status, OS, uptime and process count; narrow screens lose the least useful first.
    fn detail_header(&self, h: &HostView, width: usize) -> Line<'static> {
        let name = Span::styled(
            format!(" {} ", h.seed.name),
            self.theme.fg(Role::Accent).add_modifier(Modifier::BOLD),
        );
        let (word, role) = status_word(&h.state).unwrap_or_else(|| ("● live".into(), Role::Good));
        let mut segs = vec![(0, name), (0, self.span(word, role))];
        if let Some(hello) = &h.hello {
            segs.push((
                2,
                self.span(format!("  {} {}", hello.os, hello.arch), Role::Text),
            ));
        }
        if let Some(s) = &h.snap {
            let facts = format!(
                " · up {} · {} processes",
                fmt::age(s.uptime_s),
                s.proc_count
            );
            segs.push((0, self.span(facts, Role::Text)));
            if s.unreadable > 0 {
                let note = format!(" · {} others' disk/GPU hidden", s.unreadable);
                segs.push((1, self.span(note, Role::Label)));
                segs.push((3, self.span(" (ttop doctor)", Role::Label)));
            }
        }
        if let Some(m) = &h.seed.maint {
            segs.push((1, self.span(format!(" · maintenance: {m}"), Role::Sleep)));
        }
        Line::from(fit_segments(segs, width))
    }
}
