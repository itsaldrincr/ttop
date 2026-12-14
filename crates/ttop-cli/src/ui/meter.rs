//! Fixed-width meters: eighth-block partial fill, each filled cell coloured by the gradient at its position.

use ratatui::text::Span;

use super::theme::{Role, Theme};

const EIGHTHS: [char; 8] = [' ', '▏', '▎', '▍', '▌', '▋', '▊', '▉'];

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum MeterCell {
    /// A filled or partly filled cell, coloured by the gradient at `at` percent.
    Fill {
        glyph: char,
        at: f32,
    },
    Track,
}

pub fn cells(pct: f32, width: usize) -> Vec<MeterCell> {
    let eighths = (pct.clamp(0.0, 100.0) / 100.0 * width as f32 * 8.0).round() as usize;
    (0..width)
        .map(|i| {
            let at = (i as f32 + 0.5) / width as f32 * 100.0;
            match eighths.saturating_sub(i * 8).min(8) {
                0 => MeterCell::Track,
                8 => MeterCell::Fill { glyph: '█', at },
                n => MeterCell::Fill {
                    glyph: EIGHTHS[n],
                    at,
                },
            }
        })
        .collect()
}

impl Theme {
    /// A meter `width` cells wide filled to `pct`.
    pub fn meter(self, pct: f32, width: usize) -> Vec<Span<'static>> {
        cells(pct, width)
            .into_iter()
            .map(|c| self.meter_cell(c))
            .collect()
    }

    /// An empty meter, for a value that is not known.
    pub fn empty_meter(self, width: usize) -> Vec<Span<'static>> {
        (0..width)
            .map(|_| self.meter_cell(MeterCell::Track))
            .collect()
    }

    fn meter_cell(self, cell: MeterCell) -> Span<'static> {
        match cell {
            MeterCell::Track => Span::styled("·", self.fg(Role::Border)),
            MeterCell::Fill { glyph, at } => Span::styled(glyph.to_string(), self.gradient(at)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn glyphs(pct: f32, width: usize) -> String {
        cells(pct, width)
            .iter()
            .map(|c| match c {
                MeterCell::Fill { glyph, .. } => *glyph,
                MeterCell::Track => '·',
            })
            .collect()
    }

    #[test]
    fn meters_fill_in_eighths() {
        assert_eq!(glyphs(0.0, 4), "····");
        assert_eq!(glyphs(100.0, 4), "████");
        assert_eq!(glyphs(50.0, 4), "██··");
        assert_eq!(glyphs(37.5, 1), "▍");
        assert_eq!(glyphs(30.0, 4), "█▎··");
        assert_eq!(glyphs(150.0, 2), "██");
    }

    #[test]
    fn each_filled_cell_is_coloured_by_its_position() {
        let at: Vec<f32> = cells(100.0, 4)
            .iter()
            .filter_map(|c| match c {
                MeterCell::Fill { at, .. } => Some(*at),
                MeterCell::Track => None,
            })
            .collect();
        assert_eq!(at, vec![12.5, 37.5, 62.5, 87.5]);
    }
}
