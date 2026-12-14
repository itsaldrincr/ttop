//! The footer: key hints (key in the accent, label dim), a notice, or the filter being typed.

use ratatui::layout::Rect;
use ratatui::style::Modifier;
use ratatui::text::{Line, Span};
use ratatui::Frame;

use super::theme::Role;
use super::View;
use crate::app::Screen;

type Hint = (&'static str, &'static str);

const OVERVIEW: [Hint; 5] = [
    ("?", "help"),
    ("↑↓", "select"),
    ("↵", "open"),
    ("r", "retry"),
    ("q", "quit"),
];

const DETAIL: [Hint; 10] = [
    ("?", "help"),
    ("esc", "back"),
    ("tab", "next machine"),
    ("↑↓", "move"),
    ("/", "filter"),
    ("c m i g p n", "sort"),
    ("t", "term"),
    ("K", "kill"),
    ("r", "retry"),
    ("q", "quit"),
];

const FILTER: [Hint; 2] = [("↵", "done"), ("⌫", "erase")];

fn hint_width((key, label): Hint) -> usize {
    key.chars().count() + 1 + label.chars().count() + 2
}

/// How many hints fit in `width`, dropping from the right.
fn hints_that_fit(hints: &[Hint], width: usize) -> usize {
    let mut used = 1;
    hints
        .iter()
        .take_while(|h| {
            used += hint_width(**h);
            used - 2 <= width
        })
        .count()
}

impl View<'_> {
    pub(super) fn footer(&self, frame: &mut Frame, area: Rect) {
        let app = self.app;
        let line = if let Some(n) = app.notice_text() {
            Line::from(self.span(format!(" {n}"), Role::Accent))
        } else if app.editing_filter {
            let mut spans = vec![
                self.span(" filter ", Role::Label),
                self.span(app.query.filter.clone(), Role::Text),
                self.span("▏  ", Role::Accent),
            ];
            spans.extend(self.hints(&FILTER, area.width as usize));
            Line::from(spans)
        } else {
            let hints: &[Hint] = match app.screen {
                Screen::Overview => &OVERVIEW,
                Screen::Detail(_) => &DETAIL,
            };
            let mut spans = vec![Span::raw(" ")];
            spans.extend(self.hints(hints, area.width as usize));
            Line::from(spans)
        };
        frame.render_widget(line, area);
    }

    fn hints(&self, hints: &[Hint], width: usize) -> Vec<Span<'static>> {
        let key = self.theme.fg(Role::Accent).add_modifier(Modifier::BOLD);
        hints
            .iter()
            .take(hints_that_fit(hints, width))
            .flat_map(|(k, label)| {
                [
                    Span::styled(*k, key),
                    self.span(format!(" {label}  "), Role::Label),
                ]
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hints_drop_from_the_right_and_never_wrap() {
        assert_eq!(hints_that_fit(&DETAIL, 200), DETAIL.len());
        assert_eq!(hints_that_fit(&OVERVIEW, 7), 1, "` ? help` is 7 wide");
        assert_eq!(hints_that_fit(&OVERVIEW, 6), 0);
        let at_80 = hints_that_fit(&DETAIL, 80);
        let used: usize = DETAIL[..at_80].iter().map(|h| hint_width(*h)).sum();
        assert!(
            used - 1 <= 80 && at_80 < DETAIL.len(),
            "{at_80} hints use {used}"
        );
    }
}
