//! Braille area graphs: two samples per cell across, four dot rows per cell down.

use ratatui::style::Style;
use ratatui::text::{Line, Span};

use super::theme::{Role, Theme};

/// Dot bits of one braille cell, bottom row first.
const LEFT: [u32; 4] = [0x40, 0x04, 0x02, 0x01];
const RIGHT: [u32; 4] = [0x80, 0x20, 0x10, 0x08];

/// One cell of a graph, and the level (percent) of its highest lit dot, for colour.
/// `waiting` cells have no sample yet and show only the dim baseline.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Dot {
    pub glyph: char,
    pub level: f32,
    pub waiting: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Size {
    pub width: usize,
    pub height: usize,
}

/// How many dots tall a sample stands: every sample, even 0 %, lights at least the bottom dot.
fn dots(v: f32, total: usize) -> usize {
    ((v.clamp(0.0, 100.0) / 100.0 * total as f32).round() as usize).max(1)
}

/// The newest `n` values, padded with gaps on the left.
fn right_aligned(values: &[f32], n: usize) -> Vec<Option<f32>> {
    let shown = &values[values.len().saturating_sub(n)..];
    let mut out = vec![None; n - shown.len()];
    out.extend(shown.iter().copied().map(Some));
    out
}

/// Dots a column lights at dot row `floor`; a column with no sample lights the baseline.
fn lit(height: Option<usize>, floor: usize) -> usize {
    match height {
        Some(d) => d.saturating_sub(floor).min(4),
        None if floor == 0 => 1,
        None => 0,
    }
}

/// The cell at dot row `floor` (counted from the bottom) for a pair of column heights.
fn cell(pair: (Option<usize>, Option<usize>), floor: usize) -> (u32, usize) {
    let (l, r) = (lit(pair.0, floor), lit(pair.1, floor));
    let bits = LEFT[..l].iter().chain(&RIGHT[..r]).fold(0, |a, b| a | b);
    let top = pair.0.max(pair.1).unwrap_or(0).min(floor + 4);
    (bits, top)
}

/// Rows top to bottom of an area graph of percentages, newest sample at the right.
pub fn braille(values: &[f32], size: Size) -> Vec<Vec<Dot>> {
    let total = size.height * 4;
    let heights: Vec<Option<usize>> = right_aligned(values, size.width * 2)
        .into_iter()
        .map(|v| v.map(|v| dots(v, total)))
        .collect();
    (0..size.height)
        .map(|row| {
            let floor = (size.height - 1 - row) * 4;
            heights
                .chunks(2)
                .map(|p| {
                    let (bits, top) = cell((p[0], p[1]), floor);
                    Dot {
                        glyph: char::from_u32(0x2800 + bits)
                            .filter(|_| bits > 0)
                            .unwrap_or(' '),
                        level: top as f32 / total.max(1) as f32 * 100.0,
                        waiting: p[0].is_none() && p[1].is_none(),
                    }
                })
                .collect()
        })
        .collect()
}

/// Rates as percentages of their largest value, never scaling below `floor`.
pub fn scaled(values: &[f32], floor: f32) -> Vec<f32> {
    let max = values.iter().copied().fold(floor, f32::max);
    values.iter().map(|v| v / max * 100.0).collect()
}

impl Theme {
    /// A graph of percentages, each cell coloured by the gradient at its height.
    pub fn graph(self, values: &[f32], size: Size) -> Vec<Line<'static>> {
        self.plot(braille(values, size), |d| self.gradient(d.level))
    }

    /// A graph of rates scaled to their own peak, in the accent: height means "relative", not "bad".
    pub fn rate_graph(self, values: &[f32], size: Size) -> Vec<Line<'static>> {
        self.plot(braille(values, size), |_| self.fg(Role::Accent))
    }

    /// Graph rows as lines: the baseline dim, sampled cells in `ink`.
    fn plot(self, rows: Vec<Vec<Dot>>, ink: impl Fn(&Dot) -> Style) -> Vec<Line<'static>> {
        let style = |d: &Dot| {
            if d.waiting {
                self.fg(Role::Border)
            } else {
                ink(d)
            }
        };
        rows.into_iter()
            .map(|row| {
                let spans = row
                    .iter()
                    .map(|d| Span::styled(d.glyph.to_string(), style(d)));
                Line::from(spans.collect::<Vec<_>>())
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(values: &[f32], size: Size) -> Vec<String> {
        braille(values, size)
            .iter()
            .map(|r| r.iter().map(|d| d.glyph).collect())
            .collect()
    }

    #[test]
    fn one_row_graphs_stack_dots_from_the_bottom() {
        let one = Size {
            width: 2,
            height: 1,
        };
        assert_eq!(text(&[0.0, 25.0, 50.0, 100.0], one), vec!["⣀⣼"]);
        assert_eq!(text(&[100.0], one), vec!["⣀⣸"], "newest on the right");
        assert_eq!(
            text(&[1.0, 0.0], one),
            vec!["⣀⣀"],
            "every sample shows a dot"
        );
    }

    #[test]
    fn graphs_span_their_width_with_a_dim_baseline_before_samples_arrive() {
        let tall = Size {
            width: 3,
            height: 2,
        };
        let rows = braille(&[], tall);
        assert_eq!(text(&[], tall), vec!["   ", "⣀⣀⣀"]);
        assert!(rows[1].iter().all(|d| d.waiting));
        let some = braille(&[0.0, 0.0], tall);
        assert!(
            some[1][1].waiting && !some[1][2].waiting,
            "a real 0% is not waiting"
        );
        assert_eq!(some[1][2].glyph, '⣀');
    }

    #[test]
    fn tall_graphs_fill_lower_rows_and_colour_by_height() {
        let tall = Size {
            width: 1,
            height: 2,
        };
        let rows = braille(&[100.0, 50.0], tall);
        assert_eq!(rows[0][0].glyph, '⡇');
        assert_eq!(rows[1][0].glyph, '⣿');
        assert_eq!((rows[0][0].level, rows[1][0].level), (100.0, 50.0));
    }

    #[test]
    fn rates_scale_to_their_peak_with_a_floor() {
        assert_eq!(scaled(&[10.0, 20.0], 1.0), vec![50.0, 100.0]);
        assert_eq!(scaled(&[1.0], 4.0), vec![25.0]);
    }
}
