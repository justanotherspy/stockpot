//! The Settings page: garlic's settings as rows to change, and the shared
//! backend. A change is shown as a plan of one step and made by
//! `stockpot garlic set key=value`.

use std::time::Instant;

use garlic::{
    commands::{ParsedValue, parse_config_value},
    config::{Config, VALID_NUDGE_STYLES},
};
use ratatui::{
    Frame,
    crossterm::event::{KeyCode, KeyEvent},
    layout::Rect,
    style::{Modifier, Style},
    text::{Line, Span},
    widgets::Paragraph,
};

use super::{
    address::short,
    seen::{Backend, Source, Watch},
    shapes::{ASK_WIDTH, asked, runs, spread, width_of},
    today::hour,
};
use crate::{
    theme,
    ui::{
        kit::{
            draw::{self, accent, bottom, faint, heading, inset, muted, top, waiting},
            rows::Rows,
            text::{ago, cells, clip, fold, pad, plain},
        },
        view::{Act, Ask, Cx, Hint, Pick, Prompt, Reply, Risk, Tone, View, hint},
    },
};

const STYLE: &str = "time.settings.style";
const GAP: &str = "time.settings.gap";
const TURN: &str = "time.settings.turn";
const HOUR: &str = "time.settings.hour";
const NUDGES: &str = "time.settings.nudges";
/// The question before a setting is changed, and the command after it.
const SET: &str = "time.settings.set";
/// The question before a sync, and the command after it.
const SYNC: &str = "time.settings.sync";

/// How wide the names of the rows are.
const NAMES: usize = 14;
/// The widest a value is drawn in its row.
const WIDEST_VALUE: usize = 40;

/// One of garlic's settings, as the page offers it.
#[derive(Debug)]
struct Setting {
    /// Its key in `config.toml` and in `garlic set`.
    key: &'static str,
    /// What a person calls it.
    name: &'static str,
    /// A line about it.
    about: &'static str,
    /// What its `Prompt` or `Pick` comes back as.
    tag: &'static str,
}

/// Every setting garlic has, in the order of its own `config.toml`.
const SETTINGS: [Setting; 5] = [
    Setting {
        key: "max_prompt_gap_minutes",
        name: "Longest pause",
        about: "Minutes. A pause before your next prompt that is longer than this is a step \
                away from the stove, and counts for nothing.",
        tag: GAP,
    },
    Setting {
        key: "max_generation_minutes",
        name: "Longest turn",
        about: "Minutes. One agent turn counts for this long at most, so a turn that hangs \
                cannot fill the day.",
        tag: TURN,
    },
    Setting {
        key: "reset_hour",
        name: "New day at",
        about: "The hour the day starts over, 0 to 23. Work before it still belongs to \
                yesterday.",
        tag: HOUR,
    },
    Setting {
        key: "nudge_thresholds_minutes",
        name: "Nudges at",
        about: "The minutes of work at which a nudge comes, rising, with commas or spaces \
                between them. The last one is the day's target.",
        tag: NUDGES,
    },
    Setting {
        key: "nudge_style",
        name: "Nudge style",
        about: "How the nudges talk: gentle, firm or spicy.",
        tag: STYLE,
    },
];

impl Setting {
    /// Its value in `config`, as `garlic set` takes it.
    fn raw(&self, config: &Config) -> String {
        match self.key {
            "max_prompt_gap_minutes" => config.max_prompt_gap_minutes.to_string(),
            "max_generation_minutes" => config.max_generation_minutes.to_string(),
            "reset_hour" => config.reset_hour.to_string(),
            "nudge_thresholds_minutes" => join(&config.nudge_thresholds_minutes),
            // The one that is text from a file.
            _ => plain(&config.nudge_style),
        }
    }

    /// A value of it for a person to read.
    fn shown(&self, raw: &str) -> String {
        match self.key {
            "max_prompt_gap_minutes" | "max_generation_minutes" => format!("{raw} min"),
            "reset_hour" => raw.parse().map_or_else(|_| raw.to_owned(), hour),
            "nudge_thresholds_minutes" => format!("{} min", raw.replace(',', " ")),
            _ => raw.to_owned(),
        }
    }

    /// What is typed for it, as `garlic set` wants it, or why garlic would
    /// refuse it. garlic's own check decides.
    fn checked(&self, typed: &str) -> Result<String, String> {
        let typed = if self.key == "nudge_thresholds_minutes" {
            typed.split([',', ' ']).filter(|part| !part.is_empty()).collect::<Vec<_>>().join(",")
        } else {
            typed.trim().to_owned()
        };
        Ok(match parse_config_value(self.key, &typed)? {
            ParsedValue::Int(number) => number.to_string(),
            ParsedValue::Thresholds(numbers) => join(&numbers),
            ParsedValue::Style(style) => style,
        })
    }

    /// The sheet that asks for a new value.
    fn ask(&self, config: &Config) -> Act {
        let now = self.raw(config);
        if self.key == "nudge_style" {
            return Act::Pick(Pick {
                title: self.name.to_owned(),
                choices: VALID_NUDGE_STYLES.iter().map(ToString::to_string).collect(),
                at: VALID_NUDGE_STYLES.iter().position(|style| *style == now).unwrap_or(0),
                tag: self.tag,
            });
        }
        Act::Prompt(Prompt {
            title: self.name.to_owned(),
            help: self.about.to_owned(),
            value: now,
            secret: false,
            tag: self.tag,
        })
    }
}

fn join(numbers: &[i64]) -> String {
    numbers.iter().map(i64::to_string).collect::<Vec<_>>().join(",")
}

/// garlic's settings, and its backend.
pub(super) struct Settings {
    watch: Watch,
    rows: Rows,
    /// The change that was asked about and waits for its yes: which setting,
    /// and its new value.
    pending: Option<(usize, String)>,
    /// When a sync started from this page last ended well.
    synced: Option<Instant>,
    /// Where each row was drawn, for the mouse: the line, and which row.
    spots: Vec<(u16, usize)>,
}

impl Settings {
    /// The page over `source`.
    pub(super) fn new(source: Source) -> Self {
        Self {
            watch: Watch::new(source),
            rows: Rows::default(),
            pending: None,
            synced: None,
            spots: Vec::new(),
        }
    }

    /// The page over a look already taken, for tests.
    #[cfg(test)]
    fn looked(source: Source) -> Self {
        Self { watch: Watch::looked(source), ..Self::new_empty() }
    }

    #[cfg(test)]
    fn new_empty() -> Self {
        Self::new(super::seen::testing::source().1)
    }

    /// How many rows there are: the settings, the backend, and its last sync
    /// when there is a backend.
    const fn count(&self) -> usize {
        SETTINGS.len().saturating_add(if matches!(self.watch.backend(), Backend::Set { .. }) {
            2
        } else {
            1
        })
    }

    /// Enter on the row under the cursor.
    fn open(&self) -> Act {
        let Some(seen) = self.watch.seen() else { return Act::Pass };
        SETTINGS.get(self.rows.at).map_or_else(|| self.sync(), |setting| setting.ask(&seen.config))
    }

    /// A new value was typed or picked: check it, then show the plan.
    fn propose(&mut self, at: usize, typed: &str) -> Act {
        let (Some(setting), Some(seen)) = (SETTINGS.get(at), self.watch.seen()) else {
            return Act::None;
        };
        let new = match setting.checked(typed) {
            Ok(new) => new,
            // garlic names the setting by its key; the page calls it by its row.
            Err(why) => {
                let why = plain(&why).replace(setting.key, setting.name);
                return Act::Say(format!("Not changed: {why}"), Tone::Warn);
            }
        };
        let now = setting.raw(&seen.config);
        if new == now {
            let shown = setting.shown(&now);
            return Act::Say(format!("{} is {shown} already", setting.name), Tone::Plain);
        }
        // Each line is short enough for the sheet that asks: a change too
        // long for one line takes two.
        let (was, will) = (setting.shown(&now), setting.shown(&new));
        let change = format!("{}: {was} becomes {will}", setting.name);
        let mut lines = if cells(&change) <= ASK_WIDTH {
            vec![change]
        } else {
            let mut lines = asked(&format!("{} now: {was}", setting.name));
            lines.extend(asked(&format!("and then: {will}")));
            lines
        };
        let file = short(&self.watch.paths().config(), ASK_WIDTH.saturating_sub(11));
        lines.push(format!("Written to {file}"));
        let set = format!("{}={new}", setting.key);
        lines.extend(runs(&["garlic".to_owned(), "set".to_owned(), set]));
        let ask = Ask {
            title: format!("Change {}?", setting.name.to_lowercase()),
            lines,
            risk: Risk::Changes,
            yes: "Change".to_owned(),
            word: None,
            tag: SET,
        };
        self.pending = Some((at, new));
        Act::Ask(ask)
    }

    /// The question before a sync, or why there is nothing to sync with.
    fn sync(&self) -> Act {
        match self.watch.backend() {
            Backend::Set { host, refused: None } => Act::Ask(Ask {
                title: "Sync with the shared backend?".to_owned(),
                lines: vec![
                    format!("Sends today's tracked time to {}.", clip(host, 25)),
                    "Reads back the total every machine shares.".to_owned(),
                    "Runs: stockpot garlic sync".to_owned(),
                ],
                risk: Risk::Changes,
                yes: "Sync".to_owned(),
                word: None,
                tag: SYNC,
            }),
            Backend::Set { refused: Some(why), .. } => {
                Act::Say(format!("garlic will not contact it: {why}"), Tone::Warn)
            }
            Backend::Half(missing) => Act::Say(
                format!("{missing} is not set, so there is nothing to sync with"),
                Tone::Warn,
            ),
            Backend::Unset => Act::Say(
                "No shared backend: GARLIC_URL and GARLIC_TOKEN are not set".to_owned(),
                Tone::Plain,
            ),
        }
    }

    /// The backend's two rows: a name, a value, its tone and a line about it.
    fn backend_rows(&self, reset_waits: bool) -> Vec<(&'static str, String, Tone, String)> {
        let mut rows = Vec::new();
        match self.watch.backend() {
            Backend::Unset => rows.push((
                "Backend",
                "not set".to_owned(),
                Tone::Plain,
                "This machine keeps its own time. With GARLIC_URL and GARLIC_TOKEN set, every \
                 machine shares one total."
                    .to_owned(),
            )),
            Backend::Half(missing) => rows.push((
                "Backend",
                "half set".to_owned(),
                Tone::Warn,
                format!("{missing} is missing, so nothing is shared."),
            )),
            Backend::Set { host, refused } => {
                let (tone, about) = refused.as_ref().map_or_else(
                    || (Tone::Good, "A token is set. Enter or s syncs now.".to_owned()),
                    |why| (Tone::Warn, format!("Never contacted: {why}.")),
                );
                rows.push(("Backend", host.clone(), tone, about));
                let mut about = "garlic keeps no record of its syncs: status and sync both do \
                                 one, and so can a hook."
                    .to_owned();
                if reset_waits {
                    about.push_str(" A reset still waits to reach the backend.");
                }
                let when = self.synced.map_or_else(
                    || "not known".to_owned(),
                    |at| format!("{} ago, from here", ago(at.elapsed().as_secs())),
                );
                rows.push(("Last sync", when, Tone::Plain, about));
            }
        }
        rows
    }
}

/// One row: a pointer, the name, the value, and what there is room for of
/// the words about it.
fn row(
    name: &str,
    value: &str,
    tone: Tone,
    about: &str,
    picked: bool,
    values: usize,
    width: usize,
) -> Line<'static> {
    let ground = if picked { theme::picked() } else { theme::back() };
    let name_style = if picked {
        Style::new().fg(theme::text()).add_modifier(Modifier::BOLD)
    } else {
        Style::new().fg(theme::text())
    };
    let value_style = match tone {
        Tone::Plain => Style::new().fg(theme::accent()),
        tone => Style::new().fg(draw::tone(tone)),
    };
    let fixed = (2 + NAMES + 2).saturating_add(values).saturating_add(2);
    let left = width.saturating_sub(fixed.saturating_add(1));
    // A few words of it are a teaser; fewer than that are only noise.
    let about = if left >= 24 { pad(about, left) } else { " ".repeat(left) };
    Line::from(vec![
        if picked { accent("▌") } else { Span::raw(" ") },
        Span::raw(" "),
        Span::styled(pad(name, NAMES), name_style),
        Span::raw("  "),
        Span::styled(pad(value, values), value_style),
        Span::raw("  "),
        faint(about),
        Span::raw(" "),
    ])
    .style(Style::new().bg(ground))
}

impl View for Settings {
    fn title(&self) -> String {
        "Settings".to_owned()
    }

    fn hints(&self, _cx: &Cx<'_>) -> Vec<Hint> {
        if self.watch.seen().is_none() {
            return Vec::new();
        }
        let mut hints = vec![hint("↑↓", "move")];
        let on_setting = self.rows.at < SETTINGS.len();
        if on_setting {
            hints.push(hint("enter", "change it"));
        }
        if self.watch.backend().usable() {
            hints.push(hint(if on_setting { "s" } else { "enter" }, "sync now"));
        }
        hints
    }

    fn draw(&mut self, f: &mut Frame<'_>, area: Rect, cx: &Cx<'_>) {
        self.watch.drawn();
        self.spots.clear();
        self.rows.fit(self.count());
        let Some(seen) = self.watch.seen() else {
            waiting(f, area, "Reading garlic's settings", cx.clock);
            return;
        };
        let area = inset(area, 1);
        let width = usize::from(area.width);
        let settings: Vec<(&'static str, String, Tone, String)> = SETTINGS
            .iter()
            .map(|setting| {
                let value = setting.shown(&setting.raw(&seen.config));
                (setting.name, value, Tone::Plain, setting.about.to_owned())
            })
            .collect();
        let backend = self.backend_rows(seen.state.reset_pending);
        let values = settings
            .iter()
            .chain(&backend)
            .map(|(_, value, ..)| cells(value))
            .max()
            .unwrap_or(0)
            .min(WIDEST_VALUE)
            .min(width.saturating_sub(NAMES + 6));

        let mut title = vec![Span::raw(" ")];
        title.extend(heading("garlic's settings").spans);
        let file = if seen.config_file {
            short(
                &self.watch.paths().config(),
                width.saturating_sub(width_of(&title).saturating_add(4)),
            )
        } else {
            "garlic's defaults: nothing is written yet".to_owned()
        };
        // Each line, and the row it is when it is one.
        let mut all: Vec<(Option<usize>, Line<'static>)> = vec![
            (None, spread(title, vec![faint(format!("{file} "))], width)),
            (None, Line::default()),
        ];
        let at = self.rows.at;
        let push = |all: &mut Vec<(Option<usize>, Line<'static>)>,
                    rows: &[(&str, String, Tone, String)]| {
            for (name, value, tone, about) in rows {
                let index = all.iter().filter(|(row, _)| row.is_some()).count();
                let line = row(name, value, *tone, about, index == at, values, width);
                all.push((Some(index), line));
            }
        };
        push(&mut all, &settings);
        all.push((None, Line::default()));
        let mut shared = vec![Span::raw(" ")];
        shared.extend(heading("shared backend").spans);
        all.push((None, Line::from(shared)));
        all.push((None, Line::default()));
        push(&mut all, &backend);

        // What the row under the cursor is about, in full, when there is room.
        let about = settings.iter().chain(&backend).nth(at).map(|(.., about)| about.clone());
        let spare = usize::from(area.height).saturating_sub(all.len().saturating_add(1));
        let (list, foot) = bottom(area, u16::try_from(spare.min(4)).unwrap_or(0));
        let room = usize::from(list.height);
        if all.len() > room {
            // No room for air; then scroll so the cursor stays in sight.
            all.retain(|(row, line)| row.is_some() || line.width() > 0);
        }
        let picked = all.iter().position(|(row, _)| *row == Some(at)).unwrap_or(0);
        let skip = picked.saturating_add(1).saturating_sub(room);
        let (_, list) = top(list, u16::from(all.len() < room));
        let mut lines = Vec::new();
        for (line_at, (row, line)) in all.into_iter().skip(skip).take(room).enumerate() {
            if let (Some(row), Ok(down)) = (row, u16::try_from(line_at)) {
                self.spots.push((list.y.saturating_add(down), row));
            }
            lines.push(line);
        }
        f.render_widget(Paragraph::new(lines), list);

        if let Some(about) = about {
            let words = usize::from(foot.width).saturating_sub(4);
            let mut lines = vec![Line::default()];
            lines.extend(
                fold(&about, words)
                    .into_iter()
                    .take(usize::from(foot.height.saturating_sub(1)))
                    .map(|line| Line::from(vec![Span::raw("  "), muted(clip(&line, words))])),
            );
            f.render_widget(Paragraph::new(lines), foot);
        }
    }

    fn key(&mut self, key: KeyEvent, _cx: &Cx<'_>) -> Act {
        if self.watch.seen().is_none() {
            return Act::Pass;
        }
        self.rows.fit(self.count());
        if self.rows.key(key) {
            return Act::Redraw;
        }
        match key.code {
            KeyCode::Enter | KeyCode::Char(' ') => self.open(),
            KeyCode::Char('s') => self.sync(),
            _ => Act::Pass,
        }
    }

    fn tick(&mut self, _cx: &Cx<'_>) -> Act {
        if self.watch.tick() { Act::Redraw } else { Act::None }
    }

    fn reply(&mut self, reply: &Reply, _cx: &Cx<'_>) -> Act {
        match reply {
            Reply::Picked(STYLE, at) => {
                let style = VALID_NUDGE_STYLES.get(*at).copied().unwrap_or_default();
                let setting = SETTINGS.iter().position(|setting| setting.tag == STYLE);
                setting.map_or(Act::None, |setting| self.propose(setting, style))
            }
            Reply::Text(tag, typed) => SETTINGS
                .iter()
                .position(|setting| setting.tag == *tag)
                .map_or(Act::None, |setting| self.propose(setting, typed)),
            Reply::Yes(SET) => {
                let Some((at, new)) = self.pending.take() else { return Act::None };
                let Some(setting) = SETTINGS.get(at) else { return Act::None };
                let change = format!("{}={new}", setting.key);
                let title = format!("Set {}", setting.name.to_lowercase());
                Act::Run(super::quiet(&title, &["garlic", "set", &change], SET))
            }
            Reply::No(SET) => {
                self.pending = None;
                Act::None
            }
            Reply::Yes(SYNC) => Act::Run(super::quiet("Sync time", &["garlic", "sync"], SYNC)),
            Reply::Ran(tag @ (SET | SYNC), code) => {
                if *tag == SYNC && *code == Some(0) {
                    self.synced = Some(Instant::now());
                }
                self.watch.again();
                Act::Redraw
            }
            _ => Act::None,
        }
    }

    fn shown(&mut self, _cx: &Cx<'_>) -> Act {
        self.watch.shown();
        Act::None
    }

    fn wheel(&mut self, down: bool) {
        self.rows.wheel(down);
    }

    fn click(&mut self, _x: u16, y: u16, _cx: &Cx<'_>) -> Act {
        let Some(&(_, row)) = self.spots.iter().find(|(line, _)| *line == y) else {
            return Act::None;
        };
        if self.rows.at == row {
            return self.open();
        }
        self.rows.at = row;
        Act::Redraw
    }

    fn busy(&self) -> bool {
        self.watch.in_sight() && self.watch.seen().is_none()
    }
}

#[cfg(test)]
mod tests {
    use garlic::config::CONFIG_KEYS;
    use ratatui::{Terminal, backend::TestBackend, crossterm::event::KeyModifiers};

    use super::{
        super::{seen::testing::source, shapes::fits},
        *,
    };
    use crate::{snapshot::Snapshot, ui::tabs};

    fn drawn(page: &mut Settings, width: u16, height: u16) -> String {
        let snapshot = Snapshot::default();
        let cx = tabs::test_cx(&snapshot);
        let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
        terminal.draw(|f| page.draw(f, f.area(), &cx)).unwrap();
        let buffer = terminal.backend().buffer().clone();
        (0..height)
            .map(|y| (0..width).map(|x| buffer[(x, y)].symbol().to_owned()).collect::<String>())
            .map(|row| row.trim_end().to_owned())
            .collect::<Vec<_>>()
            .join("\n")
    }

    fn press(page: &mut Settings, code: KeyCode) -> Act {
        let snapshot = Snapshot::default();
        let cx = tabs::test_cx(&snapshot);
        page.key(KeyEvent::new(code, KeyModifiers::NONE), &cx)
    }

    fn reply(page: &mut Settings, reply: &Reply) -> Act {
        let snapshot = Snapshot::default();
        page.reply(reply, &tabs::test_cx(&snapshot))
    }

    #[test]
    fn every_setting_garlic_has_is_a_row_with_a_tag_of_its_own() {
        let mut keys: Vec<&str> = SETTINGS.iter().map(|setting| setting.key).collect();
        let mut theirs = CONFIG_KEYS.to_vec();
        keys.sort_unstable();
        theirs.sort_unstable();
        assert_eq!(keys, theirs);
        let mut tags: Vec<&str> = SETTINGS.iter().map(|setting| setting.tag).collect();
        tags.sort_unstable();
        tags.dedup();
        assert_eq!(tags.len(), SETTINGS.len());
        for tag in tags.into_iter().chain([SET, SYNC]) {
            assert!(tag.starts_with("time.settings."), "{tag}");
        }
    }

    #[test]
    fn the_settings_are_rows_and_the_backend_shows_only_its_host() {
        let (_dir, mut source) = source();
        source.backend =
            Backend::from(Some("https://ada:hunter2@garlic.example.com/v1?t=abc"), true);
        let mut page = Settings::looked(source);
        let text = drawn(&mut page, 120, 24);
        assert!(text.contains("GARLIC'S SETTINGS"), "{text}");
        assert!(text.contains("garlic's defaults: nothing is written yet"), "{text}");
        assert!(text.contains("▌ Longest pause   40 min"), "{text}");
        assert!(text.contains("Longest turn    120 min"), "{text}");
        assert!(text.contains("New day at      02:00"), "{text}");
        assert!(text.contains("Nudges at       30 60 90 120 150 180 210 240 min"), "{text}");
        assert!(text.contains("Nudge style     gentle"), "{text}");
        assert!(text.contains("SHARED BACKEND"), "{text}");
        assert!(text.contains("Backend         garlic.example.com"), "{text}");
        assert!(text.contains("Last sync       not known"), "{text}");
        for secret in ["hunter2", "ada", "abc", "https://"] {
            assert!(!text.contains(secret), "{secret} is on the screen\n{text}");
        }
        // The line about the row under the cursor is written out under the list.
        assert!(text.contains("is a step away from the stove"), "{text}");
    }

    #[test]
    fn a_number_is_asked_for_checked_planned_and_then_set_by_the_real_command() {
        let (_dir, source) = source();
        let mut page = Settings::looked(source);
        let Act::Prompt(prompt) = press(&mut page, KeyCode::Enter) else { panic!("it asks") };
        assert_eq!((prompt.title.as_str(), prompt.value.as_str()), ("Longest pause", "40"));
        assert!(!prompt.secret);

        // garlic's own check refuses what it would refuse.
        let Act::Say(why, Tone::Warn) = reply(&mut page, &Reply::Text(prompt.tag, "soon".into()))
        else {
            panic!("it says why");
        };
        assert_eq!(why, "Not changed: Longest pause must be an integer");
        assert!(matches!(reply(&mut page, &Reply::Yes(SET)), Act::None), "nothing is pending");
        // The value it has already is no change.
        assert!(matches!(
            reply(&mut page, &Reply::Text(prompt.tag, " 40 ".into())),
            Act::Say(_, Tone::Plain)
        ));

        let Act::Ask(ask) = reply(&mut page, &Reply::Text(prompt.tag, " 55 ".into())) else {
            panic!("it shows the plan");
        };
        assert_eq!(ask.title, "Change longest pause?");
        assert_eq!(ask.risk, Risk::Changes);
        assert_eq!(ask.lines[0], "Longest pause: 40 min becomes 55 min");
        assert!(ask.lines[1].starts_with("Written to ") && ask.lines[1].ends_with("config.toml"));
        assert_eq!(ask.lines[2], "Runs: stockpot garlic set max_prompt_gap_minutes=55");
        assert!(fits(&ask.lines), "{:?}", ask.lines);
        let Act::Run(run) = reply(&mut page, &Reply::Yes(ask.tag)) else { panic!("it runs") };
        assert_eq!(run.args, ["garlic", "set", "max_prompt_gap_minutes=55"]);
        assert!(run.quiet && run.program.is_none());
        // One yes, one run.
        assert!(matches!(reply(&mut page, &Reply::Yes(SET)), Act::None));
    }

    #[test]
    fn a_no_forgets_the_change() {
        let (_dir, source) = source();
        let mut page = Settings::looked(source);
        assert!(matches!(reply(&mut page, &Reply::Text(HOUR, "5".into())), Act::Ask(_)));
        reply(&mut page, &Reply::No(SET));
        assert!(matches!(reply(&mut page, &Reply::Yes(SET)), Act::None));
    }

    #[test]
    fn the_style_is_picked_and_the_nudges_take_spaces_or_commas() {
        let (_dir, source) = source();
        let mut page = Settings::looked(source);
        press(&mut page, KeyCode::End);
        // No backend: the last row is the backend's, the one before the style.
        press(&mut page, KeyCode::Up);
        let Act::Pick(pick) = press(&mut page, KeyCode::Enter) else { panic!("it offers") };
        assert_eq!(pick.choices, ["gentle", "firm", "spicy"]);
        assert_eq!(pick.at, 0);
        let Act::Ask(ask) = reply(&mut page, &Reply::Picked(pick.tag, 2)) else { panic!("a plan") };
        assert_eq!(ask.lines[0], "Nudge style: gentle becomes spicy");
        let Act::Run(run) = reply(&mut page, &Reply::Yes(ask.tag)) else { panic!("it runs") };
        assert_eq!(run.args, ["garlic", "set", "nudge_style=spicy"]);
        assert!(matches!(reply(&mut page, &Reply::Picked(pick.tag, 0)), Act::Say(_, Tone::Plain)));

        let Act::Ask(ask) = reply(&mut page, &Reply::Text(NUDGES, "45 90, 180".into())) else {
            panic!("a plan");
        };
        // Too long for one line of the sheet: the change and the command take two each.
        assert_eq!(
            ask.lines,
            [
                "Nudges at now: 30 60 90 120 150 180 210 240 min",
                "and then: 45 90 180 min",
                ask.lines[2].as_str(),
                "Runs: stockpot garlic set",
                "  nudge_thresholds_minutes=45,90,180",
            ]
        );
        assert!(fits(&ask.lines), "{:?}", ask.lines);
        let Act::Say(why, _) = reply(&mut page, &Reply::Text(NUDGES, "90 45".into())) else {
            panic!("it says why");
        };
        assert!(why.contains("ascending order"), "{why}");
        let Act::Say(why, _) = reply(&mut page, &Reply::Text(HOUR, "24".into())) else {
            panic!("it says why");
        };
        assert_eq!(why, "Not changed: New day at must be between 0 and 23");
    }

    #[test]
    fn the_page_shows_what_the_command_wrote() {
        let (_dir, source) = source();
        let mut page = Settings::looked(source.clone());
        // What `stockpot garlic set` does, in this test's own folder.
        let mut out = Vec::new();
        let code =
            garlic::commands::cmd_set(&source.paths, "reset_hour=5", &mut out, &mut Vec::new());
        assert_eq!(code, 0, "{}", String::from_utf8_lossy(&out));
        assert!(matches!(reply(&mut page, &Reply::Ran(SET, Some(0))), Act::Redraw));
        let snapshot = Snapshot::default();
        while !matches!(page.tick(&tabs::test_cx(&snapshot)), Act::Redraw) {
            std::thread::yield_now();
        }
        let text = drawn(&mut page, 120, 24);
        assert!(text.contains("New day at      05:00"), "{text}");
        assert!(text.contains("config.toml"), "{text}");
        assert!(!text.contains("garlic's defaults"), "{text}");
    }

    #[test]
    fn syncing_asks_first_and_only_when_there_is_somewhere_to_go() {
        let (_dir, mut source) = source();
        let mut none = Settings::looked(source.clone());
        assert!(matches!(press(&mut none, KeyCode::Char('s')), Act::Say(_, Tone::Plain)));
        let text = drawn(&mut none, 110, 24);
        assert!(text.contains("Backend         not set"), "{text}");
        assert!(!text.contains("Last sync"), "{text}");

        source.backend = Backend::Half("GARLIC_TOKEN");
        let mut half = Settings::looked(source.clone());
        assert!(matches!(press(&mut half, KeyCode::Char('s')), Act::Say(_, Tone::Warn)));
        assert!(drawn(&mut half, 110, 24).contains("GARLIC_TOKEN is missing"));

        source.backend = Backend::from(Some("http://garlic.example.com"), true);
        let mut refused = Settings::looked(source.clone());
        assert!(matches!(press(&mut refused, KeyCode::Char('s')), Act::Say(_, Tone::Warn)));

        source.backend = Backend::from(Some("https://garlic.example.com"), true);
        let mut page = Settings::looked(source);
        press(&mut page, KeyCode::End);
        let Act::Ask(ask) = press(&mut page, KeyCode::Enter) else { panic!("it asks") };
        assert_eq!(ask.lines[0], "Sends today's tracked time to garlic.example.com.");
        assert_eq!(ask.lines.last().unwrap(), "Runs: stockpot garlic sync");
        assert!(fits(&ask.lines), "{:?}", ask.lines);
        let Act::Run(run) = reply(&mut page, &Reply::Yes(ask.tag)) else { panic!("it runs") };
        assert_eq!(run.args, ["garlic", "sync"]);
        assert!(run.quiet);
        // A sync that failed is not a sync.
        reply(&mut page, &Reply::Ran(SYNC, Some(1)));
        assert!(drawn(&mut page, 110, 24).contains("Last sync       not known"));
        reply(&mut page, &Reply::Ran(SYNC, Some(0)));
        assert!(drawn(&mut page, 110, 24).contains("Last sync       0 s ago, from here"));
    }

    #[test]
    fn keys_pass_rows_click_and_it_draws_at_any_size() {
        let snapshot = Snapshot::default();
        let cx = tabs::test_cx(&snapshot);
        let (_dir, source) = source();
        let mut before = Settings::new(source.clone());
        let mut page = Settings::looked(source);
        for code in
            [KeyCode::Left, KeyCode::Right, KeyCode::Char('h'), KeyCode::Char('r'), KeyCode::Esc]
        {
            assert!(matches!(press(&mut page, code), Act::Pass), "{code:?}");
            assert!(matches!(press(&mut before, code), Act::Pass), "{code:?}");
        }
        assert!(matches!(press(&mut before, KeyCode::Enter), Act::Pass));
        for (width, height) in [(1, 1), (20, 3), (34, 4), (50, 9), (70, 12), (132, 40), (220, 60)] {
            drawn(&mut before, width, height);
            drawn(&mut page, width, height);
        }
        // In a pane too short for every row, the cursor stays in sight.
        for _ in 0..3 {
            press(&mut page, KeyCode::Down);
        }
        let text = drawn(&mut page, 80, 4);
        assert!(text.contains("▌ Nudges at"), "{text}");

        drawn(&mut page, 100, 24);
        let (line, row) = page.spots.iter().copied().find(|(_, row)| *row == 1).unwrap();
        assert!(matches!(page.click(10, line, &cx), Act::Redraw));
        assert_eq!(page.rows.at, row);
        assert!(matches!(page.click(10, line, &cx), Act::Prompt(_)));
        assert!(matches!(page.click(10, 0, &cx), Act::None));
    }
}
