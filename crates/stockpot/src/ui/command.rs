//! The page for one command of the catalogue: its options to fill in, the
//! command line they make, and a key to run it. A command that changes
//! something is asked about first.

use ratatui::{
    Frame,
    crossterm::event::{KeyCode, KeyEvent},
    layout::Rect,
    text::{Line, Span},
    widgets::Paragraph,
};

use super::{
    catalog::{Entry, Field, Kind},
    kit::{
        draw::{self, Row, accent, bottom, faint, inset, muted, plain, strong, top},
        plan::{PlanList, Step},
        rows::Rows,
        text::{clip, fold, quoted},
    },
    view::{Act, Ask, Cx, Hint, Pick, Prompt, Reply, Risk, Run, Tone, View, hint},
};

/// What an option is set to.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Value {
    On(bool),
    At(usize),
    Text(String),
    Picked(Vec<String>),
}

/// One command, being filled in.
pub(super) struct CommandPage {
    entry: &'static Entry,
    values: Vec<Value>,
    rows: Rows,
    /// The list a `Many` option is being chosen from, and which option.
    choosing: Option<(usize, PlanList)>,
}

impl CommandPage {
    /// The page for `entry`, every option as the command has it by default.
    pub(super) fn new(entry: &'static Entry) -> Self {
        let value = |field: &Field| match field.kind {
            Kind::Switch(_) => Value::On(false),
            Kind::Choice(..) => Value::At(0),
            Kind::Text(_) | Kind::Words | Kind::Message => Value::Text(String::new()),
            Kind::Many(..) => Value::Picked(Vec::new()),
        };
        let mut rows = Rows::default();
        rows.fit(entry.fields.len());
        Self { entry, values: entry.fields.iter().map(value).collect(), rows, choosing: None }
    }

    /// The command line these options make, without the program.
    pub(super) fn args(&self) -> Vec<String> {
        let mut args: Vec<String> = self.entry.words.iter().map(ToString::to_string).collect();
        let mut last = Vec::new();
        for (field, value) in self.entry.fields.iter().zip(&self.values) {
            match (field.kind, value) {
                (Kind::Switch(flag), Value::On(true)) => args.push(flag.to_owned()),
                (Kind::Choice(flag, options), Value::At(at)) if *at > 0 => {
                    args.extend(options.get(*at).map(|option| format!("{flag}={option}")));
                }
                (Kind::Text(flag), Value::Text(text)) if !text.trim().is_empty() => {
                    args.push(format!("{flag}={}", text.trim()));
                }
                (Kind::Words, Value::Text(text)) => {
                    last.extend(text.split_whitespace().map(str::to_owned));
                }
                // After `--`, so that no message is taken for a flag or a
                // command of its own.
                (Kind::Message, Value::Text(text)) if !text.trim().is_empty() => {
                    last.extend(["--".to_owned(), text.trim().to_owned()]);
                }
                (Kind::Many(Some(flag), _), Value::Picked(names)) if !names.is_empty() => {
                    args.push(format!("{flag}={}", names.join(",")));
                }
                (Kind::Many(None, _), Value::Picked(names)) => last.extend(names.iter().cloned()),
                _ => {}
            }
        }
        args.extend(last);
        args
    }

    /// The first option that has to be filled in and is not.
    fn missing(&self) -> Option<usize> {
        self.entry.fields.iter().zip(&self.values).position(|(field, value)| {
            field.required
                && match value {
                    Value::Text(text) => text.trim().is_empty(),
                    Value::Picked(names) => names.is_empty(),
                    Value::On(_) | Value::At(_) => false,
                }
        })
    }

    /// The question to ask before this runs, if it changes anything as it is set.
    fn question(&self, args: &[String]) -> Option<Ask> {
        let confirm = self.entry.confirm.as_ref()?;
        if confirm.unless.iter().any(|flag| args.iter().any(|arg| arg == flag)) {
            return None;
        }
        Some(Ask {
            title: confirm.question.to_owned(),
            lines: vec![format!("stockpot {}", quoted(args))],
            risk: Risk::Changes,
            yes: "Run it".to_owned(),
            word: None,
            tag: "command.go",
        })
    }

    fn run(&self) -> Act {
        Act::Run(Run {
            title: self.entry.name.to_owned(),
            args: self.args(),
            tag: "command.ran",
            ..Run::default()
        })
    }

    /// Runs it, or asks first, or says what is missing.
    fn go(&mut self) -> Act {
        if let Some(at) = self.missing() {
            self.rows.at = at;
            let label = self.entry.fields.get(at).map_or("", |field| field.label);
            return Act::Say(format!("Fill in {label} first"), Tone::Warn);
        }
        let args = self.args();
        self.question(&args).map_or_else(|| self.run(), Act::Ask)
    }

    /// Enter on the option under the cursor.
    fn change(&mut self) -> Act {
        let at = self.rows.at;
        let (Some(field), Some(value)) = (self.entry.fields.get(at), self.values.get_mut(at))
        else {
            return self.go();
        };
        match (field.kind, value) {
            (Kind::Switch(_), Value::On(on)) => {
                *on = !*on;
                Act::Redraw
            }
            (Kind::Choice(_, options), Value::At(now)) => Act::Pick(Pick {
                title: field.label.to_owned(),
                choices: options.iter().map(ToString::to_string).collect(),
                at: *now,
                tag: "command.choice",
            }),
            (Kind::Text(_) | Kind::Words | Kind::Message, Value::Text(text)) => {
                Act::Prompt(Prompt {
                    title: field.label.to_owned(),
                    help: field.help.to_owned(),
                    value: text.clone(),
                    secret: false,
                    tag: "command.text",
                })
            }
            (Kind::Many(_, list), Value::Picked(names)) => {
                let steps = list()
                    .into_iter()
                    .map(|name| {
                        let on = names.contains(&name);
                        let step = Step::open(name.clone(), name, "").risking(Risk::Reads);
                        if on { step } else { step.off() }
                    })
                    .collect();
                self.choosing = Some((at, PlanList::new(steps)));
                Act::Redraw
            }
            _ => Act::None,
        }
    }

    /// How an option's value reads on the page.
    fn shown(field: &Field, value: &Value) -> (Span<'static>, String) {
        match (field.kind, value) {
            (_, Value::On(true)) => (accent("◉"), "on".to_owned()),
            (_, Value::On(false)) => (faint("○"), "off".to_owned()),
            (Kind::Choice(_, options), Value::At(at)) => {
                (muted("◇"), options.get(*at).copied().unwrap_or_default().to_owned())
            }
            (_, Value::Text(text)) if text.trim().is_empty() => {
                let mark = if field.required { draw::toned("!", Tone::Warn) } else { muted("✎") };
                (mark, if field.required { "needed".to_owned() } else { "empty".to_owned() })
            }
            (_, Value::Text(text)) => (accent("✎"), text.clone()),
            (_, Value::Picked(names)) if names.is_empty() => {
                let mark = if field.required { draw::toned("!", Tone::Warn) } else { muted("☰") };
                (mark, "none picked".to_owned())
            }
            (_, Value::Picked(names)) => (accent("☰"), names.join(", ")),
            (_, Value::At(_)) => (muted("◇"), String::new()),
        }
    }
}

impl View for CommandPage {
    fn title(&self) -> String {
        self.entry.name.to_owned()
    }

    fn hints(&self, _cx: &Cx<'_>) -> Vec<Hint> {
        if self.choosing.is_some() {
            return vec![hint("space", "pick"), hint("*", "all"), hint("enter", "done")];
        }
        let mut hints = Vec::new();
        if !self.entry.fields.is_empty() {
            hints.push(hint("enter", "change"));
        }
        hints.extend([hint("a", "run"), hint("y", "copy the command"), hint("esc", "back")]);
        hints
    }

    fn draw(&mut self, f: &mut Frame<'_>, area: Rect, _cx: &Cx<'_>) {
        let area = inset(area, 1);
        let width = usize::from(area.width).max(1);
        if let Some((at, list)) = &mut self.choosing {
            let label = self.entry.fields.get(*at).map_or("", |field| field.label);
            let (head, rest) = top(area, 2);
            let line = Line::from(vec![strong(format!("Pick {label}")), muted("  none means all")]);
            f.render_widget(Paragraph::new(line), head);
            list.draw(f, rest, true);
            return;
        }
        let about = fold(self.entry.about, width.min(90));
        let rows = u16::try_from(about.len().saturating_add(1)).unwrap_or(u16::MAX);
        let (head, rest) = top(area, rows);
        let about: Vec<Line<'static>> =
            about.into_iter().map(|row| Line::from(muted(row))).collect();
        f.render_widget(Paragraph::new(about), head);
        let (rest, foot) = bottom(rest, 3);

        let name_width = self
            .entry
            .fields
            .iter()
            .map(|field| field.label.len())
            .max()
            .unwrap_or(0)
            .saturating_add(2);
        let window = self.rows.window(usize::from(rest.height));
        let mut lines = Vec::new();
        for at in window {
            let (Some(field), Some(value)) = (self.entry.fields.get(at), self.values.get(at))
            else {
                continue;
            };
            let (mark, text) = Self::shown(field, value);
            let detail = format!("{text}   {}", field.help);
            lines.push(
                Row {
                    mark,
                    name: field.label,
                    detail: &detail,
                    right: Span::raw(""),
                    picked: at == self.rows.at,
                    name_width,
                }
                .line(width),
            );
        }
        if self.entry.fields.is_empty() {
            lines.push(Line::from(muted("No options. Press a to run it.")));
        }
        f.render_widget(Paragraph::new(lines), rest);

        let args = self.args();
        let asked = self.question(&args).is_some();
        let line = format!("stockpot {}", quoted(&args));
        let note = if asked { "asks before it runs" } else { "runs as soon as you press a" };
        let lines = vec![
            Line::from(faint("─".repeat(width))),
            Line::from(vec![accent("$ "), plain(clip(&line, width.saturating_sub(2)))]),
            Line::from(muted(note)),
        ];
        f.render_widget(Paragraph::new(lines), foot);
    }

    fn key(&mut self, key: KeyEvent, _cx: &Cx<'_>) -> Act {
        if let Some((at, list)) = &mut self.choosing {
            match key.code {
                KeyCode::Enter | KeyCode::Esc => {
                    let picked = list.chosen_ids();
                    if let Some(value) = self.values.get_mut(*at) {
                        *value = Value::Picked(picked);
                    }
                    self.choosing = None;
                }
                _ => {
                    list.key(key);
                }
            }
            return Act::Redraw;
        }
        match key.code {
            KeyCode::Enter | KeyCode::Char(' ') => self.change(),
            KeyCode::Char('a') => self.go(),
            KeyCode::Char('y') => Act::Many(vec![
                Act::Copy(format!("stockpot {}", quoted(&self.args()))),
                Act::Say("Copied the command".to_owned(), Tone::Good),
            ]),
            _ if self.rows.key(key) => Act::Redraw,
            _ => Act::Pass,
        }
    }

    fn reply(&mut self, reply: &Reply, _cx: &Cx<'_>) -> Act {
        let at = self.rows.at;
        match (reply, self.values.get_mut(at)) {
            (Reply::Yes("command.go"), _) => return self.run(),
            (Reply::Picked("command.choice", picked), Some(Value::At(now))) => *now = *picked,
            (Reply::Text("command.text", text), Some(Value::Text(now))) => now.clone_from(text),
            _ => return Act::None,
        }
        Act::Redraw
    }

    fn typing(&self) -> bool {
        false
    }

    fn wheel(&mut self, down: bool) {
        match &mut self.choosing {
            Some((_, list)) => list.wheel(down),
            None => self.rows.wheel(down),
        }
    }
}

#[cfg(test)]
mod tests {
    use ratatui::crossterm::event::KeyModifiers;

    use super::*;
    use crate::{snapshot::Snapshot, ui::catalog::ENTRIES};

    fn page(words: &[&str]) -> CommandPage {
        let entry = ENTRIES.iter().find(|entry| entry.words == words).unwrap();
        CommandPage::new(entry)
    }

    fn with<T>(run: impl FnOnce(&Cx<'_>) -> T) -> T {
        let snapshot = Snapshot::default();
        let cx = Cx {
            snapshot: &snapshot,
            looked: true,
            looking: false,
            dir: std::path::Path::new("."),
            offline: true,
            clock: std::time::Duration::ZERO,
            motion: false,
            running: None,
        };
        run(&cx)
    }

    fn press(page: &mut CommandPage, code: KeyCode) -> Act {
        with(|cx| page.key(KeyEvent::new(code, KeyModifiers::NONE), cx))
    }

    fn to(page: &mut CommandPage, label: &str) {
        page.rows.at = page.entry.fields.iter().position(|field| field.label == label).unwrap();
    }

    fn set(page: &mut CommandPage, label: &str, text: &str) {
        to(page, label);
        assert!(matches!(press(page, KeyCode::Enter), Act::Prompt(_)));
        with(|cx| page.reply(&Reply::Text("command.text", text.to_owned()), cx));
    }

    #[test]
    fn options_make_the_command_line() {
        let mut page = page(&["shuck", "logs"]);
        assert_eq!(page.args(), ["shuck", "logs"]);
        set(&mut page, "target", "acme/app 42");
        to(&mut page, "full");
        press(&mut page, KeyCode::Enter);
        set(&mut page, "run", " 99 ");
        assert_eq!(page.args(), ["shuck", "logs", "--run=99", "--full", "acme/app", "42"]);
        to(&mut page, "full");
        press(&mut page, KeyCode::Char(' '));
        assert_eq!(page.args(), ["shuck", "logs", "--run=99", "acme/app", "42"]);
    }

    #[test]
    fn a_choice_is_passed_unless_it_is_the_default() {
        let mut page = page(&["shuck", "security"]);
        to(&mut page, "state");
        let Act::Pick(pick) = press(&mut page, KeyCode::Enter) else { panic!("no choice") };
        assert_eq!(pick.choices[..2], ["open", "all"]);
        with(|cx| page.reply(&Reply::Picked("command.choice", 1), cx));
        assert_eq!(page.args(), ["shuck", "security", "--state=all"]);
        with(|cx| page.reply(&Reply::Picked("command.choice", 0), cx));
        assert_eq!(page.args(), ["shuck", "security"]);
    }

    #[test]
    fn a_message_is_never_a_flag() {
        let mut page = page(&["drop"]);
        set(&mut page, "message", "--alias=root is not a flag here");
        set(&mut page, "alias", "me");
        assert_eq!(page.args(), ["drop", "--alias=me", "--", "--alias=root is not a flag here"]);
    }

    #[test]
    fn a_needed_option_stops_the_run() {
        let mut page = page(&["drop"]);
        let Act::Say(text, Tone::Warn) = press(&mut page, KeyCode::Char('a')) else {
            panic!("ran without a message")
        };
        assert_eq!(text, "Fill in message first");
        // A list with nothing picked from it counts as empty too.
        let mut page = self::page(&["restock", "--install", "--apply"]);
        assert!(matches!(press(&mut page, KeyCode::Char('a')), Act::Say(_, Tone::Warn)));
    }

    #[test]
    fn a_change_waits_for_a_yes() {
        let mut page = page(&["setup", "--apply"]);
        let Act::Ask(ask) = press(&mut page, KeyCode::Char('a')) else { panic!("did not ask") };
        assert_eq!(ask.lines, ["stockpot setup --apply"]);
        assert_eq!(ask.risk, Risk::Changes);
        assert!(matches!(with(|cx| page.reply(&Reply::No("command.go"), cx)), Act::None));
        let Act::Run(run) = with(|cx| page.reply(&Reply::Yes("command.go"), cx)) else {
            panic!("a yes did not run it")
        };
        assert_eq!(run.args, ["setup", "--apply"]);
        assert!(run.program.is_none());
    }

    #[test]
    fn a_dry_run_needs_no_yes() {
        let mut page = page(&["setup", "--apply"]);
        to(&mut page, "plan");
        press(&mut page, KeyCode::Enter);
        let Act::Run(run) = press(&mut page, KeyCode::Char('a')) else { panic!("asked") };
        assert_eq!(run.args, ["setup", "--apply", "--plan"]);
    }

    #[test]
    fn a_list_is_picked_from_and_kept() {
        let mut page = page(&["freeze", "--plan"]);
        to(&mut page, "groups");
        assert!(matches!(press(&mut page, KeyCode::Enter), Act::Redraw));
        assert!(page.choosing.is_some());
        press(&mut page, KeyCode::Char(' '));
        press(&mut page, KeyCode::Enter);
        let first = freezer::group_names().into_iter().next().unwrap();
        assert_eq!(page.args(), ["freeze", "--plan", &format!("--groups={first}")]);
        // What was picked is still ticked on the way back in.
        press(&mut page, KeyCode::Enter);
        press(&mut page, KeyCode::Enter);
        assert_eq!(page.args().len(), 3);
    }

    #[test]
    fn every_command_has_a_page_that_draws() {
        use ratatui::{Terminal, backend::TestBackend};
        for entry in ENTRIES {
            let mut page = CommandPage::new(entry);
            for (width, height) in [(100, 30), (40, 10), (8, 3)] {
                let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
                with(|cx| terminal.draw(|f| page.draw(f, f.area(), cx)).unwrap());
            }
            assert_ne!(page.title(), "");
        }
    }
}
