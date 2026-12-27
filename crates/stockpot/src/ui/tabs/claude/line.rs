//! The status line: which command draws it and where that is set, and
//! garnish's presets, each with a live preview. Using one is asked about
//! and then run as `stockpot garnish config init --preset NAME --force`.

use std::path::PathBuf;

use garnish::{
    ansi::{ColorMode, Painter},
    config::Config,
    gallery::PRESETS,
    modules::SCHEMAS,
    setup::Preview,
};
use ratatui::{
    Frame,
    crossterm::event::{KeyCode, KeyEvent, KeyModifiers},
    layout::Rect,
    text::Line,
    widgets::Paragraph,
};

use super::stock::{self, Handle, Stock};
use crate::{
    setup,
    ui::{
        kit::{
            draw::{Row, bottom, faint, heading, muted, panel, toned, top},
            rows::Rows,
            text::{clip, plain, styled},
        },
        view::{Act, Ask, Cx, Hint, Reply, Risk, Run, Tone, View, hint},
    },
};

/// The tag of the question before a preset is written.
const ASK: &str = "claude.line.ask";
/// The tag of the command that writes it.
const RUN: &str = "claude.line.run";

/// garnish's config as it is now, and the file it is in or would go to.
pub type Current = fn() -> (Config, Option<PathBuf>);

/// Reads garnish's config the way the status line does.
pub fn current() -> (Config, Option<PathBuf>) {
    let loaded = garnish::config::load(None, &SCHEMAS);
    (loaded.config, loaded.path.or_else(garnish::config::default_path))
}

/// One row of garnish's own rows for `config`, laid out for a terminal
/// `columns` wide, in colour.
fn rendered(preview: &Preview, config: &Config, columns: usize) -> Vec<Line<'static>> {
    let painter = Painter { mode: ColorMode::TrueColor, links: false, dim: false };
    preview
        .render(config, columns)
        .lines
        .iter()
        .map(|placed| styled(&painter.paint(&placed.line.segments())))
        .collect()
}

/// What the page says about the status line as it is set: a tone and a
/// sentence a line.
fn facts(stock: &Stock) -> Vec<(Tone, String)> {
    let lines = &stock.inventory.status_lines;
    let mut facts = Vec::new();
    match lines.iter().find(|line| line.active) {
        Some(line) => {
            facts.push((Tone::Plain, format!("runs    {}", plain(&line.command))));
            facts.push((
                Tone::Plain,
                format!(
                    "set in  {} ({})",
                    stock.tilde(&line.source.file),
                    stock.whence(&line.source)
                ),
            ));
            if !setup::runs_us(&line.command) && !line.command.contains("garnish") {
                let said = "That is not stockpot's or garnish's line, so a preset changes nothing it draws.";
                facts.push((Tone::Warn, said.to_owned()));
            }
        }
        None => {
            let said = "No status line is drawn now. The Setup part sets one up: a there.";
            facts.push((Tone::Warn, said.to_owned()));
        }
    }
    facts.extend(lines.iter().filter(|line| !line.active).map(|line| {
        let why = line.off_because.as_deref().map(|why| stock.tilded(why)).unwrap_or_default();
        (
            Tone::Plain,
            format!(
                "not used: {} in {}{}",
                plain(&line.command),
                stock.tilde(&line.source.file),
                if why.is_empty() { String::new() } else { format!(" ({why})") }
            ),
        )
    }));
    facts
}

/// The status line's page.
pub struct StatusLine {
    shared: Handle,
    current: Current,
    /// garnish's config as it is, read when the page first needs it and
    /// after every look.
    config: Option<(Config, Option<PathBuf>)>,
    seen: Option<u64>,
    rows: Rows,
    list: Rect,
    preview: Preview,
    /// The preview last drawn: for which row, how wide, in which second.
    drawn: Option<(usize, usize, u64, Vec<Line<'static>>)>,
    /// The preset that was asked about.
    asked: Option<&'static str>,
}

impl StatusLine {
    /// The page, on the tab's shared look. `current` reads garnish's config.
    pub fn new(shared: Handle, current: Current) -> Self {
        let mut rows = Rows::default();
        rows.fit(PRESETS.len() + 1);
        Self {
            shared,
            current,
            config: None,
            seen: None,
            rows,
            list: Rect::ZERO,
            preview: Preview::live(),
            drawn: None,
            asked: None,
        }
    }

    /// Reads garnish's config again when a look has arrived since.
    fn sync(&mut self) {
        let turn = self.shared.borrow().turn;
        if self.config.is_none() || self.seen != Some(turn) {
            self.seen = Some(turn);
            self.config = Some((self.current)());
            self.drawn = None;
        }
    }

    /// The preset under the cursor. The first row is the config in use.
    fn preset(&self) -> Option<&'static garnish::gallery::Preset> {
        self.rows.at.checked_sub(1).and_then(|at| PRESETS.get(at))
    }

    /// The preview of the row under the cursor, for a box `width` cells wide.
    fn lines(&mut self, width: usize, second: u64) -> Vec<Line<'static>> {
        self.sync();
        let at = self.rows.at;
        if let Some((row, wide, when, lines)) = &self.drawn
            && (*row, *wide, *when) == (at, width, second)
        {
            return lines.clone();
        }
        self.preview.tick();
        // garnish lays a row out for the terminal's width, less the four
        // columns Claude Code keeps for itself.
        let columns = width.saturating_add(4);
        let lines = match self.preset() {
            Some(preset) => {
                let (config, _) = garnish::config::parse(preset.source, &SCHEMAS);
                rendered(&self.preview, &config, columns)
            }
            None => self
                .config
                .as_ref()
                .map(|(config, _)| rendered(&self.preview, config, columns))
                .unwrap_or_default(),
        };
        self.drawn = Some((at, width, second, lines.clone()));
        lines
    }

    /// The question before the preset under the cursor is written.
    fn ask(&mut self) -> Act {
        let Some(preset) = self.preset() else {
            return Act::Say("That is the one in use now".to_owned(), Tone::Plain);
        };
        self.sync();
        let shared = self.shared.borrow();
        let file = self.config.as_ref().and_then(|(_, file)| file.as_deref()).map(|file| {
            shared
                .stock()
                .map_or_else(|| plain(&file.display().to_string()), |stock| stock.tilde(file))
        });
        let run = format!("run stockpot garnish config init --preset {} --force", preset.name);
        let mut lines =
            stock::head(&format!("Write garnish's config from the preset {}", preset.name));
        lines.extend(stock::under(&run));
        if let Some(file) = file {
            lines.extend(stock::under(&format!("write {file}")));
        }
        lines.extend(stock::under(
            "The config that is there now is kept beside it, with the time in its name.",
        ));
        if let Some(needs) = preset.needs {
            lines.extend(stock::under(&format!("It needs {needs} to look right.")));
        }
        self.asked = Some(preset.name);
        Act::Ask(Ask {
            title: format!("Use {} for the status line?", preset.name),
            lines,
            risk: Risk::Changes,
            yes: "Use it".to_owned(),
            word: None,
            tag: ASK,
        })
    }

    fn look_again(&mut self, cx: &Cx<'_>) -> Act {
        self.config = None;
        self.shared.borrow_mut().start(cx.dir);
        Act::Refresh
    }
}

impl View for StatusLine {
    fn title(&self) -> String {
        "Status line".to_owned()
    }

    fn hints(&self, _cx: &Cx<'_>) -> Vec<Hint> {
        let mut hints = vec![hint("↑↓", "preset")];
        if self.preset().is_some() {
            hints.push(hint("enter", "use it"));
        }
        hints.push(hint("r", "look again"));
        hints
    }

    fn draw(&mut self, f: &mut Frame<'_>, area: Rect, cx: &Cx<'_>) {
        self.sync();
        let (name, rest) = top(area, 2);
        let mut title = heading("  status line");
        title.spans.push(faint(format!("  {} presets, each as it would look", PRESETS.len())));
        f.render_widget(Paragraph::new(vec![Line::default(), title]), name);

        let said = {
            let shared = self.shared.borrow();
            match (shared.stock(), shared.error()) {
                (Some(stock), _) => facts(stock),
                (None, Some(why)) => {
                    vec![(Tone::Bad, format!("Claude Code could not be looked at: {}", plain(why)))]
                }
                (None, None) => {
                    vec![(Tone::Plain, "Looking at how Claude Code is set up".to_owned())]
                }
            }
        };
        let words = usize::from(rest.width).saturating_sub(4);
        let said: Vec<Line<'static>> = said
            .into_iter()
            .take(3)
            .map(|(tone, line)| {
                let line = clip(&line, words);
                Line::from(vec![
                    faint("  "),
                    if tone == Tone::Plain { muted(line) } else { toned(line, tone) },
                ])
            })
            .collect();
        let room = rest.height.saturating_sub(4);
        let (told, rest) = top(rest, u16::try_from(said.len() + 1).unwrap_or(4).min(room));
        f.render_widget(Paragraph::new(said), told);

        // The preview gets what its rows need, the list at least three lines.
        let inner = usize::from(rest.width.saturating_sub(4));
        let lines = self.lines(inner, cx.clock.as_secs());
        let wanted = u16::try_from(lines.len()).unwrap_or(u16::MAX).saturating_add(2);
        let (list, shown) = bottom(rest, wanted.min(rest.height.saturating_sub(3)));
        self.list = list;
        let width = usize::from(list.width);
        let longest = PRESETS.iter().map(|preset| preset.name.chars().count()).max().unwrap_or(5);
        let window = self.rows.window(usize::from(list.height));
        let rows: Vec<Line<'static>> = window
            .map(|at| {
                let (mark, name, detail, right) = match at
                    .checked_sub(1)
                    .and_then(|at| PRESETS.get(at))
                {
                    Some(preset) => ("○", preset.name, preset.summary, preset.needs.unwrap_or("")),
                    None => ("●", "yours", "garnish's config as it is now", ""),
                };
                Row {
                    mark: toned(mark, if at == 0 { Tone::Good } else { Tone::Plain }),
                    name,
                    detail,
                    right: muted(stock::aside(right, width >= 60)),
                    picked: at == self.rows.at,
                    name_width: longest.min(width / 3),
                }
                .line(width)
            })
            .collect();
        f.render_widget(Paragraph::new(rows), list);

        if shown.height >= 3 {
            let name = self.preset().map_or("yours", |preset| preset.name);
            let block = panel(&format!("as it would look: {name}"));
            let inside = block.inner(shown);
            f.render_widget(block, shown);
            f.render_widget(Paragraph::new(lines), inside);
        }
    }

    fn key(&mut self, key: KeyEvent, cx: &Cx<'_>) -> Act {
        if self.rows.key(key) {
            return Act::Redraw;
        }
        if key.modifiers.contains(KeyModifiers::CONTROL) {
            return Act::Pass;
        }
        match key.code {
            KeyCode::Enter | KeyCode::Char('a') => self.ask(),
            KeyCode::Char('r') => self.look_again(cx),
            _ => Act::Pass,
        }
    }

    fn tick(&mut self, cx: &Cx<'_>) -> Act {
        // The preview moves with the clock, a second at a time.
        let stale = self.drawn.as_ref().is_some_and(|(_, _, when, _)| *when != cx.clock.as_secs());
        if stale && cx.motion { Act::Redraw } else { Act::None }
    }

    fn reply(&mut self, reply: &Reply, cx: &Cx<'_>) -> Act {
        match reply {
            Reply::Yes(ASK) => self.asked.map_or(Act::None, |name| {
                Act::Run(Run {
                    title: format!("Use the preset {name}"),
                    args: ["garnish", "config", "init", "--preset", name, "--force"]
                        .map(str::to_owned)
                        .to_vec(),
                    tag: RUN,
                    quiet: true,
                    ..Run::default()
                })
            }),
            Reply::No(ASK) => {
                self.asked = None;
                Act::None
            }
            Reply::Ran(RUN, code) => {
                self.asked = None;
                self.config = None;
                self.shared.borrow_mut().start(cx.dir);
                if *code == Some(0) {
                    self.rows.at = 0;
                    Act::Say(
                        "The status line draws it from its next refresh".to_owned(),
                        Tone::Good,
                    )
                } else {
                    Act::Redraw
                }
            }
            _ => Act::None,
        }
    }

    fn shown(&mut self, cx: &Cx<'_>) -> Act {
        self.shared.borrow_mut().refresh(cx.dir);
        Act::None
    }

    fn wheel(&mut self, down: bool) {
        self.rows.wheel(down);
    }

    fn click(&mut self, x: u16, y: u16, _cx: &Cx<'_>) -> Act {
        if !self.list.contains((x, y).into()) {
            return Act::None;
        }
        let before = self.rows.at;
        if !self.rows.click(usize::from(y.saturating_sub(self.list.y))) {
            return Act::None;
        }
        if self.rows.at == before { self.ask() } else { Act::Redraw }
    }
}

#[cfg(test)]
mod tests {
    use ratatui::{Terminal, backend::TestBackend};

    use super::*;
    use crate::{
        snapshot::Snapshot,
        ui::tabs::{
            self,
            claude::stock::{Shared, testing::Kitchen},
        },
    };

    /// garnish's defaults, at a path under no real home.
    fn defaults() -> (Config, Option<PathBuf>) {
        (garnish::config::parse("", &SCHEMAS).0, Some(PathBuf::from("/nowhere/garnish.toml")))
    }

    fn press(page: &mut StatusLine, code: KeyCode, cx: &Cx<'_>) -> Act {
        page.key(KeyEvent::new(code, KeyModifiers::NONE), cx)
    }

    fn drawn(page: &mut StatusLine, width: u16, height: u16, cx: &Cx<'_>) -> String {
        let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
        terminal.draw(|f| page.draw(f, f.area(), cx)).unwrap();
        let buffer = terminal.backend().buffer();
        (0..height)
            .map(|y| (0..width).map(|x| buffer[(x, y)].symbol()).collect::<String>())
            .collect::<Vec<_>>()
            .join("\n")
    }

    #[test]
    fn it_says_which_command_draws_the_line_and_where_that_is_set() {
        let kitchen = Kitchen::stocked();
        let snapshot = Snapshot::default();
        let cx = tabs::test_cx(&snapshot);
        let mut page = StatusLine::new(kitchen.shared(), defaults);
        let text = drawn(&mut page, 120, 34, &cx);
        assert!(text.contains("STATUS LINE"), "{text}");
        assert!(text.contains("runs    stockpot line"), "{text}");
        assert!(text.contains("set in  ~/cfg/settings.json (user)"), "{text}");
        assert!(!text.contains("changes nothing it draws"), "{text}");
        assert!(text.contains("● yours"), "{text}");
        let first = PRESETS.first().unwrap();
        assert!(text.contains(first.name), "{text}");
        assert!(text.contains("as it would look: yours"), "{text}");

        // With no status line set, it says who sets one up.
        let empty = Kitchen::empty();
        let mut page = StatusLine::new(empty.shared(), defaults);
        let text = drawn(&mut page, 120, 34, &cx);
        assert!(text.contains("No status line is drawn now"), "{text}");

        // Somebody else's line is said to be somebody else's.
        let other = Kitchen::empty();
        crate::ui::tabs::claude::stock::testing::write(
            &other.config.join("settings.json"),
            &serde_json::json!({"statusLine": {"type": "command", "command": "starship prompt"}}),
        );
        let stock = other.stock();
        let said = facts(&stock);
        assert!(
            said.iter().any(|(tone, line)| *tone == Tone::Warn && line.contains("not stockpot's")),
            "{said:?}"
        );
    }

    #[test]
    fn every_preset_has_a_preview_and_it_follows_the_cursor() {
        let kitchen = Kitchen::stocked();
        let snapshot = Snapshot::default();
        let cx = tabs::test_cx(&snapshot);
        let mut page = StatusLine::new(kitchen.shared(), defaults);
        let yours = page.lines(100, 0);
        assert!(!yours.is_empty(), "the config in use has rows to show");
        let mut seen = 0;
        for preset in PRESETS.iter() {
            assert!(matches!(press(&mut page, KeyCode::Down, &cx), Act::Redraw));
            assert_eq!(page.preset().map(|preset| preset.name), Some(preset.name));
            let lines = page.lines(100, 0);
            assert!(!lines.is_empty(), "{} draws nothing", preset.name);
            let text: String = lines
                .iter()
                .flat_map(|line| line.spans.iter())
                .map(|span| span.content.as_ref())
                .collect();
            assert!(
                !text.contains('\u{1b}'),
                "{}: an escape sequence reached the screen",
                preset.name
            );
            seen += 1;
        }
        assert_eq!(seen, PRESETS.len());
        let text = drawn(&mut page, 110, 30, &cx);
        let last = PRESETS.last().unwrap();
        assert!(text.contains(&format!("as it would look: {}", last.name)), "{text}");
        // The same row, width and second is not rendered twice.
        let again = page.lines(usize::from(110_u16 - 4), cx.clock.as_secs());
        assert_eq!(again.len(), page.drawn.as_ref().unwrap().3.len());
    }

    #[test]
    fn a_preset_is_asked_about_and_then_written_by_garnish_itself() {
        let kitchen = Kitchen::stocked();
        let snapshot = Snapshot::default();
        let cx = tabs::test_cx(&snapshot);
        let mut page = StatusLine::new(kitchen.shared(), defaults);
        // The first row is what is in use: nothing to do.
        assert!(matches!(press(&mut page, KeyCode::Enter, &cx), Act::Say(_, Tone::Plain)));
        assert!(matches!(page.reply(&Reply::Yes(ASK), &cx), Act::None), "nothing was asked");
        press(&mut page, KeyCode::Down, &cx);
        let name = PRESETS.first().unwrap().name;
        let Act::Ask(ask) = press(&mut page, KeyCode::Enter, &cx) else { panic!("enter asks") };
        assert_eq!((ask.tag, ask.risk, ask.word.is_none()), (ASK, Risk::Changes, true));
        assert!(ask.title.contains(name), "{}", ask.title);
        let lines = ask.lines.iter().map(|line| line.trim()).collect::<Vec<_>>().join(" ");
        assert!(
            lines.contains(&format!("stockpot garnish config init --preset {name} --force")),
            "{lines}"
        );
        assert!(
            lines.contains("/nowhere/garnish.toml") && lines.contains("kept beside it"),
            "{lines}"
        );
        assert!(ask.lines.iter().all(|line| line.chars().count() <= 54), "{:?}", ask.lines);

        // The cursor may move while the question is up: what was asked is what runs.
        press(&mut page, KeyCode::Down, &cx);
        let Act::Run(run) = page.reply(&Reply::Yes(ASK), &cx) else { panic!("yes runs") };
        assert!(run.quiet, "a preset does not take the screen over");
        assert_eq!(run.args, ["garnish", "config", "init", "--preset", name, "--force"]);
        assert_eq!((run.tag, run.program.is_none()), (RUN, true));
        assert!(matches!(page.reply(&Reply::Ran(RUN, Some(0)), &cx), Act::Say(_, Tone::Good)));
        assert_eq!(page.rows.at, 0, "back on the config in use, which is the preset now");
        assert!(page.config.is_none(), "and it is read again");
        assert!(matches!(page.reply(&Reply::Ran(RUN, Some(2)), &cx), Act::Redraw));
        // A no forgets the question.
        press(&mut page, KeyCode::Down, &cx);
        press(&mut page, KeyCode::Char('a'), &cx);
        page.reply(&Reply::No(ASK), &cx);
        assert!(matches!(page.reply(&Reply::Yes(ASK), &cx), Act::None));
    }

    #[test]
    fn it_draws_at_any_size_before_the_look_and_leaves_the_screen_s_keys_alone() {
        let snapshot = Snapshot::default();
        let cx = tabs::test_cx(&snapshot);
        let mut page = StatusLine::new(Shared::new(|_, _| Err("no".to_owned())), defaults);
        let text = drawn(&mut page, 80, 20, &cx);
        assert!(text.contains("Looking at how Claude Code is set up"), "{text}");
        let kitchen = Kitchen::stocked();
        let mut page = StatusLine::new(kitchen.shared(), defaults);
        for (width, height) in [(34, 4), (50, 10), (70, 14), (132, 40), (220, 66)] {
            drawn(&mut page, width, height, &cx);
        }
        for code in [
            KeyCode::Char('1'),
            KeyCode::Tab,
            KeyCode::BackTab,
            KeyCode::Char('?'),
            KeyCode::Char(':'),
            KeyCode::Char('q'),
            KeyCode::Char('t'),
            KeyCode::Char('['),
            KeyCode::Char(']'),
            KeyCode::Esc,
            KeyCode::Left,
            KeyCode::Right,
            KeyCode::Char('h'),
            KeyCode::Char('l'),
        ] {
            assert!(matches!(press(&mut page, code, &cx), Act::Pass), "{code:?}");
        }
        assert!(!page.typing());
    }
}
