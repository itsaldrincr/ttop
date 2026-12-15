//! The one place colours live: a dark-terminal palette, the green-yellow-red gradient, and NO_COLOR.

use ratatui::style::{Color, Modifier, Style};

/// How many colours the terminal can show.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Paint {
    TrueColor,
    Indexed,
    /// `NO_COLOR`: modifiers only.
    Plain,
}

/// What a piece of text is, which decides its colour.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Role {
    Border,
    Label,
    Text,
    Accent,
    Good,
    Warn,
    Bad,
    Sleep,
    Select,
}

type Rgb = (u8, u8, u8);

const GREEN: Rgb = (152, 195, 121);
const YELLOW: Rgb = (229, 192, 123);
const RED: Rgb = (224, 108, 117);
const LEVELS: [u8; 6] = [0, 95, 135, 175, 215, 255];

fn rgb_of(role: Role) -> Rgb {
    match role {
        Role::Border => (72, 78, 92),
        Role::Label => (128, 135, 150),
        Role::Text => (220, 223, 228),
        Role::Accent => (97, 175, 239),
        Role::Good => GREEN,
        Role::Warn => YELLOW,
        Role::Bad => RED,
        Role::Sleep => (163, 140, 222),
        Role::Select => (42, 48, 60),
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Theme {
    paint: Paint,
}

impl Theme {
    #[cfg(test)]
    pub fn new(paint: Paint) -> Self {
        Theme { paint }
    }

    /// From the `NO_COLOR` and `COLORTERM` variables (no-color.org, clig.dev).
    pub fn from_env(no_color: Option<&str>, colorterm: Option<&str>) -> Self {
        let paint = match (no_color, colorterm) {
            (Some(v), _) if !v.is_empty() => Paint::Plain,
            (_, Some(t)) if t.contains("truecolor") || t.contains("24bit") => Paint::TrueColor,
            _ => Paint::Indexed,
        };
        Theme { paint }
    }

    fn color(self, rgb: Rgb) -> Option<Color> {
        match self.paint {
            Paint::TrueColor => Some(Color::Rgb(rgb.0, rgb.1, rgb.2)),
            Paint::Indexed => Some(Color::Indexed(to_256(rgb))),
            Paint::Plain => None,
        }
    }

    pub fn fg(self, role: Role) -> Style {
        match (self.color(rgb_of(role)), role) {
            (Some(c), _) => Style::new().fg(c),
            (None, Role::Label | Role::Border) => Style::new().add_modifier(Modifier::DIM),
            (None, _) => Style::new(),
        }
    }

    pub fn bg(self, role: Role) -> Style {
        self.color(rgb_of(role))
            .map_or(Style::new(), |c| Style::new().bg(c))
    }

    /// Green at 0 %, yellow at 50 %, red at 100 %.
    pub fn gradient(self, pct: f32) -> Style {
        self.color(gradient_rgb(pct))
            .map_or(Style::new(), |c| Style::new().fg(c))
    }

    /// A number that needs attention turns yellow from 80 % and red from 90 %.
    pub fn alarm(self, pct: f32) -> Style {
        match pct {
            p if p >= 90.0 => self.fg(Role::Bad),
            p if p >= 80.0 => self.fg(Role::Warn),
            _ => self.fg(Role::Text),
        }
    }
}

fn lerp((from, to): (Rgb, Rgb), t: f32) -> Rgb {
    let mix = |a: u8, b: u8| (a as f32 + (b as f32 - a as f32) * t).round() as u8;
    (mix(from.0, to.0), mix(from.1, to.1), mix(from.2, to.2))
}

pub fn gradient_rgb(pct: f32) -> Rgb {
    let t = pct.clamp(0.0, 100.0) / 100.0;
    if t < 0.5 {
        lerp((GREEN, YELLOW), t * 2.0)
    } else {
        lerp((YELLOW, RED), (t - 0.5) * 2.0)
    }
}

fn nearest_level(v: u8) -> usize {
    (0..LEVELS.len())
        .min_by_key(|&i| (LEVELS[i] as i32 - v as i32).abs())
        .unwrap_or(0)
}

fn distance(a: Rgb, b: Rgb) -> i32 {
    let d = |x: u8, y: u8| (x as i32 - y as i32).pow(2);
    d(a.0, b.0) + d(a.1, b.1) + d(a.2, b.2)
}

/// The nearest xterm-256 colour: the 6x6x6 cube or the grey ramp, whichever is closer.
pub fn to_256(rgb: Rgb) -> u8 {
    let (r, g, b) = (
        nearest_level(rgb.0),
        nearest_level(rgb.1),
        nearest_level(rgb.2),
    );
    let cube = (LEVELS[r], LEVELS[g], LEVELS[b]);
    let avg = (rgb.0 as i32 + rgb.1 as i32 + rgb.2 as i32) / 3;
    let step = ((avg - 8 + 5) / 10).clamp(0, 23) as u8;
    let grey = 8 + step * 10;
    if distance(rgb, (grey, grey, grey)) < distance(rgb, cube) {
        232 + step
    } else {
        (16 + 36 * r + 6 * g + b) as u8
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_gradient_runs_green_yellow_red() {
        assert_eq!(gradient_rgb(0.0), GREEN);
        assert_eq!(gradient_rgb(50.0), YELLOW);
        assert_eq!(gradient_rgb(100.0), RED);
        assert_eq!(gradient_rgb(250.0), RED);
        let quarter = gradient_rgb(25.0);
        assert!(quarter.0 > GREEN.0 && quarter.0 < YELLOW.0);
    }

    #[test]
    fn indexed_colour_picks_the_cube_or_the_grey_ramp() {
        assert_eq!(to_256((255, 0, 0)), 196);
        assert_eq!(to_256((0, 0, 0)), 16);
        assert_eq!(to_256((48, 48, 48)), 236);
    }

    #[test]
    fn no_color_wins_and_colorterm_picks_truecolor() {
        let plain = Theme::from_env(Some("1"), Some("truecolor"));
        assert_eq!(plain.paint, Paint::Plain);
        assert_eq!(plain.gradient(90.0), Style::new());
        assert_eq!(
            Theme::from_env(Some(""), Some("24bit")).paint,
            Paint::TrueColor
        );
        assert_eq!(Theme::from_env(None, None).paint, Paint::Indexed);
        assert_eq!(
            Theme::new(Paint::Indexed).fg(Role::Bad),
            Style::new().fg(Color::Indexed(to_256(RED)))
        );
    }
}
