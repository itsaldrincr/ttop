//! The signal confirmation dialog: red for SIGKILL, yellow for SIGTERM, and only `y` sends.

use ratatui::layout::Rect;
use ratatui::style::Modifier;
use ratatui::text::{Line, Span};
use ratatui::widgets::{Clear, Padding, Paragraph};
use ratatui::Frame;

use ttop_core::protocol::Sig;

use super::theme::Role;
use super::View;
use crate::app::PendingSignal;
use crate::fmt;

impl View<'_> {
    pub(super) fn confirm(&self, frame: &mut Frame, p: &PendingSignal) {
        let area = frame.area();
        let w = area.width.clamp(30, 80);
        let rect = Rect {
            x: area.x + (area.width - w) / 2,
            y: area.y + area.height / 3,
            width: w,
            height: 8,
        };
        let role = match p.signal {
            Sig::Kill => Role::Bad,
            Sig::Term => Role::Warn,
        };
        let strong = self.theme.fg(role).add_modifier(Modifier::BOLD);
        let title = Span::styled(format!(" {} ", p.signal.name()), strong);
        let block = self
            .panel(vec![title])
            .border_style(self.theme.fg(role))
            .padding(Padding::horizontal(1));
        frame.render_widget(Clear, rect);
        let text = self.confirm_lines(p, w as usize - 4);
        frame.render_widget(Paragraph::new(text).block(block), rect);
    }

    fn confirm_lines(&self, p: &PendingSignal, width: usize) -> Vec<Line<'static>> {
        let host = self
            .app
            .hosts
            .get(p.host)
            .map_or("?", |h| h.seed.name.as_str());
        let bold = self.theme.fg(Role::Text).add_modifier(Modifier::BOLD);
        let (name, _) = fmt::command_parts(&p.name, &p.command);
        let question = format!("Send {} to PID {} on {host}?", p.signal.name(), p.pid);
        let key = match p.signal {
            Sig::Kill => self.theme.fg(Role::Bad),
            Sig::Term => self.theme.fg(Role::Warn),
        };
        vec![
            Line::styled(question, bold),
            Line::from(vec![
                Span::styled(name, bold),
                self.span(format!("  user {}", p.user), Role::Text),
            ]),
            Line::from(self.span(fmt::clip(&fmt::shorten_nix(&p.command), width), Role::Label)),
            Line::default(),
            Line::from(vec![
                Span::styled("y", key.add_modifier(Modifier::BOLD)),
                self.span(" send · any other key cancels", Role::Label),
            ]),
        ]
    }
}
