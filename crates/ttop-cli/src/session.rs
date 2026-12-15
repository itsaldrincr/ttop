//! The interactive fleet monitor: terminal setup, the event loop and its event sources.

use std::path::PathBuf;
use std::time::{Duration, Instant};

use ratatui::crossterm::event::{
    self, DisableMouseCapture, EnableMouseCapture, Event as TermEvent, KeyCode, KeyEventKind,
    KeyModifiers, MouseButton, MouseEvent, MouseEventKind,
};
use ratatui::crossterm::execute;
use ratatui::layout::Position;
use ratatui::DefaultTerminal;
use ttop_transport::fleet::Update;

use crate::app::{App, Command, HostView, Key, Pointer};
use crate::config::Config;
use crate::demo::{self, Demo};
use crate::feed::{Feed, Live};
use crate::ui::{self, Regions, Theme, View};
use crate::{flag, start_fleet, USAGE};

struct Session {
    app: App,
    feed: Box<dyn Feed>,
    theme: Theme,
    /// What the last frame drew where, for mouse clicks.
    regions: Regions,
}

/// One thing the terminal sent.
enum Input {
    Key(Key),
    Mouse(MouseEvent),
    Other,
}

enum Terminal {
    Idle,
    Redraw,
    Quit,
}

pub fn run(args: &[String]) -> Result<(), String> {
    reject_unknown_option(args)?;
    let session = open_session(args)?;
    let mut terminal = ratatui::init();
    capture_mouse();
    let result = session.event_loop(&mut terminal);
    release_mouse();
    ratatui::restore();
    result
}

/// Turns mouse reporting on, and off again before a panic message prints.
fn capture_mouse() {
    let _ = execute!(std::io::stdout(), EnableMouseCapture);
    let restore_terminal = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        release_mouse();
        restore_terminal(info);
    }));
}

fn release_mouse() {
    let _ = execute!(std::io::stdout(), DisableMouseCapture);
}

fn reject_unknown_option(args: &[String]) -> Result<(), String> {
    match args
        .iter()
        .find(|a| a.starts_with('-') && !a.starts_with("--config") && *a != "--demo")
    {
        Some(unknown) => Err(format!("unknown option {unknown}\n{USAGE}")),
        None => Ok(()),
    }
}

/// The made-up machines with `--demo`, otherwise the fleet in the config.
fn open_feed(args: &[String]) -> Result<Box<dyn Feed>, String> {
    if args.iter().any(|a| a == "--demo") {
        return Ok(Box::new(Demo::new(demo::SEED)));
    }
    let cfg = Config::load(flag(args, "--config").map(PathBuf::from))?;
    let (fleet, events) = start_fleet(&cfg)?;
    Ok(Box::new(Live::new(fleet, events)))
}

fn open_session(args: &[String]) -> Result<Session, String> {
    let feed = open_feed(args)?;
    let hosts = feed
        .seeds()
        .into_iter()
        .zip(feed.states())
        .map(|(s, st)| HostView::new(s, st))
        .collect();
    let env = |name| std::env::var(name).ok();
    let theme = Theme::from_env(env("NO_COLOR").as_deref(), env("COLORTERM").as_deref());
    Ok(Session {
        app: App::new(hosts),
        feed,
        theme,
        regions: Regions::default(),
    })
}

impl Session {
    fn event_loop(mut self, terminal: &mut DefaultTerminal) -> Result<(), String> {
        let mut last_tick = Instant::now();
        let mut dirty = true;
        loop {
            if dirty {
                self.draw(terminal)?;
                dirty = false;
            }
            match self.poll_terminal()? {
                Terminal::Quit => return Ok(()),
                Terminal::Redraw => dirty = true,
                Terminal::Idle => {}
            }
            dirty |= self.pump();
            dirty |= self.app.tick(Instant::now());
            if last_tick.elapsed() >= Duration::from_secs(1) {
                self.tick_fleet();
                last_tick = Instant::now();
                dirty = true;
            }
        }
    }

    fn draw(&mut self, terminal: &mut DefaultTerminal) -> Result<(), String> {
        let view = View::new(&self.app, self.theme);
        let mut regions = Regions::default();
        terminal
            .draw(|f| regions = ui::draw(f, &view))
            .map_err(|e| e.to_string())?;
        self.app.scroll = regions.scroll(self.app.scroll);
        self.regions = regions;
        Ok(())
    }

    fn poll_terminal(&mut self) -> Result<Terminal, String> {
        if !event::poll(Duration::from_millis(100)).map_err(|e| e.to_string())? {
            return Ok(Terminal::Idle);
        }
        let cmd = match read_input().map_err(|e| e.to_string())? {
            Input::Key(key) => self.app.on_key(key),
            Input::Mouse(m) => match self.pointer(m) {
                Some(p) => self.app.on_pointer(p),
                None => return Ok(Terminal::Idle),
            },
            Input::Other => None,
        };
        Ok(match cmd {
            Some(Command::Quit) => Terminal::Quit,
            Some(cmd) => {
                self.carry_out(cmd);
                Terminal::Redraw
            }
            None => Terminal::Redraw,
        })
    }

    /// A wheel step, or a left click on something the last frame drew.
    fn pointer(&self, m: MouseEvent) -> Option<Pointer> {
        match m.kind {
            MouseEventKind::ScrollDown => Some(Pointer::Wheel(1)),
            MouseEventKind::ScrollUp => Some(Pointer::Wheel(-1)),
            MouseEventKind::Down(MouseButton::Left) => self
                .regions
                .target_at(Position::new(m.column, m.row))
                .map(Pointer::Click),
            _ => None,
        }
    }

    /// Shows what the feed sent since the last call; true when anything arrived.
    fn pump(&mut self) -> bool {
        let mut changed = false;
        for update in self.feed.poll(Instant::now()) {
            if let Update::Msg(id, msg) = update {
                self.app.on_message(id, msg);
            }
            changed = true;
        }
        if changed {
            self.sync_states();
        }
        changed
    }

    fn tick_fleet(&mut self) {
        self.feed.tick(Instant::now());
        self.sync_states();
    }

    fn sync_states(&mut self) {
        for (view, state) in self.app.hosts.iter_mut().zip(self.feed.states()) {
            if view.state != state {
                view.state = state;
            }
        }
    }

    fn carry_out(&mut self, cmd: Command) {
        match cmd {
            Command::Focus(id) => self.feed.focus(id),
            Command::Reconnect(id) => self.feed.reconnect(id),
            Command::Signal(p) => {
                let note = self.feed.signal(&p);
                self.app.notice = Some((note, Instant::now()));
            }
            Command::Quit => {}
        }
    }
}

/// The next key press or mouse event; other events (a resize) only redraw.
fn read_input() -> std::io::Result<Input> {
    Ok(match event::read()? {
        TermEvent::Key(k) if k.kind == KeyEventKind::Press => {
            if k.modifiers.contains(KeyModifiers::CONTROL) && k.code == KeyCode::Char('c') {
                return Ok(Input::Key(Key::Char('q')));
            }
            key_of(k.code).map_or(Input::Other, Input::Key)
        }
        TermEvent::Mouse(m) => Input::Mouse(m),
        _ => Input::Other,
    })
}

fn key_of(code: KeyCode) -> Option<Key> {
    Some(match code {
        KeyCode::Up => Key::Up,
        KeyCode::Down => Key::Down,
        KeyCode::PageUp => Key::PageUp,
        KeyCode::PageDown => Key::PageDown,
        KeyCode::Left => Key::Left,
        KeyCode::Right => Key::Right,
        KeyCode::Enter => Key::Enter,
        KeyCode::Esc => Key::Esc,
        KeyCode::Tab => Key::Tab,
        KeyCode::BackTab => Key::BackTab,
        KeyCode::Backspace => Key::Backspace,
        KeyCode::F(1) => Key::F1,
        KeyCode::Char(c) => Key::Char(c),
        _ => return None,
    })
}
