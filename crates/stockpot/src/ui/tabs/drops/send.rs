//! The Send page: a drop written on the screen, shown as a plan, then sent by
//! the real `stockpot drop`.

use ratatui::{
    Frame,
    crossterm::event::{KeyCode, KeyEvent},
    layout::Rect,
    style::{Modifier, Style},
    text::{Line, Span},
    widgets::Paragraph,
};
use serve::dropbox::{
    sanitize::{js_len, js_trim},
    schema::{MAX_ALIAS_CHARS, MAX_MESSAGE_CHARS},
};

use super::{
    super::time::{
        quiet,
        shapes::{count, runs, spread},
        watch::Watch,
    },
    seen::{Endpoint, PACE, Said, Seen, Source, look},
};
use crate::{
    theme,
    ui::{
        kit::{
            draw::{self, accent, faint, heading, inset, muted, toned, top},
            rows::Rows,
            text::{cells, clip, fold, pad, plain},
        },
        view::{Act, Ask, Cx, Hint, Prompt, Reply, Risk, Tone, View, hint},
    },
};

const MESSAGE: &str = "drops.send.message";
const ALIAS: &str = "drops.send.alias";
const ENDPOINT: &str = "drops.send.endpoint";
/// The question before a drop is sent, and the command after it.
const SEND: &str = "drops.send.send";

/// How wide the names of the rows are.
const NAMES: usize = 8;
/// The rows of the form, in order.
const ROWS: [&str; 4] = ["Message", "Signed", "Goes to", "Send"];
/// How much of a message a plan quotes.
const QUOTED: usize = 44;

/// What was typed for a message, as it will be sent: plain text, trimmed the
/// way the server trims it.
fn tidy(typed: &str) -> String {
    let lines: Vec<String> = typed.lines().map(plain).collect();
    js_trim(&lines.join("\n")).to_owned()
}

/// One row of the form: a pointer, its name, its value, and a note at the
/// right edge when there is room for one.
fn row(
    name: &str,
    value: &Span<'static>,
    right: Span<'static>,
    picked: bool,
    width: usize,
) -> Line<'static> {
    let ground = if picked { theme::picked() } else { theme::back() };
    let name_style = if picked {
        Style::new().fg(theme::text()).add_modifier(Modifier::BOLD)
    } else {
        Style::new().fg(theme::text())
    };
    let room = width.saturating_sub(2 + NAMES + 2 + 1);
    let note = cells(right.content.as_ref());
    // The note goes before the value does.
    let note = if note > 0 && note.saturating_add(14) <= room { note.saturating_add(2) } else { 0 };
    let value_room = room.saturating_sub(note);
    let value =
        Span::styled(pad(&clip(value.content.as_ref(), value_room), value_room), value.style);
    let mut spans = vec![
        if picked { accent("▌") } else { Span::raw(" ") },
        Span::raw(" "),
        Span::styled(pad(name, NAMES), name_style),
        Span::raw("  "),
        value,
    ];
    if note > 0 {
        spans.push(Span::raw("  "));
        spans.push(right);
    }
    spans.push(Span::raw(" "));
    Line::from(spans).style(Style::new().bg(ground))
}

/// A drop to write and send.
pub(super) struct SendPage {
    source: Source,
    /// Where drops go when nothing is typed here.
    base: Endpoint,
    watch: Watch<Seen>,
    rows: Rows,
    /// The message so far.
    message: String,
    /// The name it is signed with; empty for none.
    alias: String,
    /// The command that was asked about and waits for its yes.
    pending: Option<Vec<String>>,
    /// The drop that is on its way: what it says and the host it goes to.
    sending: Option<(String, String)>,
    /// What the last send came to.
    last: Option<(String, Tone)>,
    /// Where each row was drawn, for the mouse: the line, and which row.
    spots: Vec<(u16, usize)>,
}

impl SendPage {
    /// The page over `source`.
    pub(super) fn new(source: Source) -> Self {
        let from = source.clone();
        Self {
            base: source.endpoint.clone(),
            source,
            watch: Watch::new(PACE, move || look(&from)),
            rows: Rows::default(),
            message: String::new(),
            alias: String::new(),
            pending: None,
            sending: None,
            last: None,
            spots: Vec::new(),
        }
    }

    /// The page over a look already taken, for tests.
    #[cfg(test)]
    fn looked(source: Source) -> Self {
        let from = source.clone();
        Self { watch: Watch::looked(PACE, move || look(&from)), ..Self::new(source) }
    }

    /// Drops go to `endpoint` from now on: what is known of the old door is
    /// forgotten and the new one is looked at.
    fn aim(&mut self, endpoint: Endpoint) {
        self.source.endpoint = endpoint;
        let from = self.source.clone();
        self.watch = Watch::new(PACE, move || look(&from));
        self.watch.again();
    }

    /// How long the message is, as the server counts it.
    fn length(&self) -> usize {
        js_len(&self.message)
    }

    /// The sheet a row opens.
    fn open(&mut self) -> Act {
        let endpoint = &self.source.endpoint;
        match self.rows.at {
            0 => Act::Prompt(Prompt {
                title: "The message".to_owned(),
                help: format!(
                    "Plain text, {MAX_MESSAGE_CHARS} characters at most. It lands in the Slack \
                     channel behind the server."
                ),
                value: self.message.clone(),
                secret: false,
                tag: MESSAGE,
            }),
            1 => Act::Prompt(Prompt {
                title: "Signed".to_owned(),
                help: format!(
                    "A name, {MAX_ALIAS_CHARS} characters at most. Leave it empty to stay \
                     anonymous."
                ),
                value: self.alias.clone(),
                secret: false,
                tag: ALIAS,
            }),
            2 => Act::Prompt(Prompt {
                title: "Where drops go".to_owned(),
                help: format!(
                    "A server's /drop address, like https://example.org/drop. Leave it empty for {}.",
                    self.base.host()
                ),
                // Only an address typed here comes back: one from the
                // environment may carry a key, and is never shown whole.
                value: endpoint.to_pass().unwrap_or_default().to_owned(),
                secret: false,
                tag: ENDPOINT,
            }),
            _ => self.plan(),
        }
    }

    /// Why the drop cannot go as it stands.
    fn wrong(&self) -> Option<String> {
        let length = self.length();
        let name = js_len(&self.alias);
        if self.sending.is_some() {
            Some("A drop is on its way: one at a time".to_owned())
        } else if self.message.is_empty() {
            Some("There is no message yet: enter on Message writes one".to_owned())
        } else if length > MAX_MESSAGE_CHARS {
            Some(format!(
                "The message is {} too long: a drop carries {MAX_MESSAGE_CHARS} at most",
                count(length.saturating_sub(MAX_MESSAGE_CHARS), "character")
            ))
        } else if name > MAX_ALIAS_CHARS {
            Some(format!(
                "The name is {} too long: {MAX_ALIAS_CHARS} at most",
                count(name.saturating_sub(MAX_ALIAS_CHARS), "character")
            ))
        } else {
            None
        }
    }

    /// The words after `stockpot` that send the drop as it stands.
    fn words(&self) -> Vec<String> {
        let mut words = vec!["drop".to_owned()];
        // A value goes in the same word as its option: a name that starts
        // with a dash is still a name, and never an option of its own.
        if !self.alias.is_empty() {
            words.push(format!("--alias={}", self.alias));
        }
        if let Some(url) = self.source.endpoint.to_pass() {
            words.push(format!("--endpoint={url}"));
        }
        // After `--` a message may start with a dash, or be `queue`.
        words.extend(["--".to_owned(), self.message.clone()]);
        words
    }

    /// The plan: what would be sent and where, and nothing sent yet.
    fn plan(&mut self) -> Act {
        if let Some(why) = self.wrong() {
            return Act::Say(why, Tone::Warn);
        }
        let endpoint = &self.source.endpoint;
        let host = endpoint.host();
        let words = self.words();
        // Each line is short enough for the sheet that asks: see `ASK_WIDTH`.
        let mut lines = vec![
            format!("This sends {} to {}.", count(self.length(), "character"), clip(&host, 25)),
            if self.alias.is_empty() {
                "It goes anonymous: no name is sent with it.".to_owned()
            } else {
                format!("It is signed {}.", clip(&self.alias, 40))
            },
        ];
        if endpoint.exposed() {
            lines.push("Plain http: anyone on the way there can read it.".to_owned());
        }
        if self.watch.get().and_then(|seen| seen.answering) == Some(false) {
            lines.push("Nothing answers there now, so it will likely fail.".to_owned());
        }
        lines.push("Once sent it cannot be taken back.".to_owned());
        let mut shown = words.clone();
        if let Some(message) = shown.last_mut() {
            *message = clip(&message.replace('\n', " "), QUOTED);
        }
        lines.extend(runs(&shown));
        self.pending = Some(words);
        Act::Ask(Ask {
            title: "Send this drop?".to_owned(),
            lines,
            risk: Risk::Changes,
            yes: "Send".to_owned(),
            word: None,
            tag: SEND,
        })
    }

    /// The four rows: a value and a note for each.
    fn fields(&self) -> [(Span<'static>, Span<'static>); 4] {
        let endpoint = &self.source.endpoint;
        let length = self.length();
        let message = if self.message.is_empty() {
            (faint("nothing written yet"), Span::default())
        } else {
            let of = format!("{length} of {MAX_MESSAGE_CHARS}");
            let note = if length > MAX_MESSAGE_CHARS { toned(of, Tone::Bad) } else { muted(of) };
            (draw::plain(self.message.replace('\n', " ")), note)
        };
        let name = js_len(&self.alias);
        let signed = if self.alias.is_empty() {
            (muted("anonymous"), Span::default())
        } else if name > MAX_ALIAS_CHARS {
            (
                draw::plain(self.alias.clone()),
                toned(format!("{name} of {MAX_ALIAS_CHARS}"), Tone::Bad),
            )
        } else {
            (draw::plain(self.alias.clone()), Span::default())
        };
        let goes = (
            draw::plain(endpoint.host()),
            if endpoint.exposed() {
                toned("plain http: not private on the way", Tone::Warn)
            } else {
                muted(match endpoint.said {
                    Said::Nobody => "the server on this machine",
                    Said::Environment => "from STOCKPOT_DROP_URL",
                    Said::Typed => "typed here",
                })
            },
        );
        let send = if self.sending.is_some() {
            (accent("on its way"), Span::default())
        } else if self.wrong().is_some() {
            (faint("not ready"), Span::default())
        } else {
            (accent("ready"), muted("s shows the plan first"))
        };
        [message, signed, goes, send]
    }

    /// What the row under the cursor is about.
    fn about(&self) -> String {
        match self.rows.at {
            0 => format!(
                "What the drop says, as plain text: {MAX_MESSAGE_CHARS} characters at most. Enter \
                 writes it or changes it."
            ),
            1 => format!(
                "A name to sign with, {MAX_ALIAS_CHARS} characters at most. An anonymous drop \
                 gives whoever reads it nobody to answer."
            ),
            2 => format!(
                "The server that takes the drop in. Empty goes back to {}. An address typed here \
                 is handed to stockpot drop as --endpoint, so it may carry no password and no key.",
                self.base.host()
            ),
            _ => self.wrong().map_or_else(
                || {
                    "Nothing leaves this machine until you say yes to the plan. s does the same \
                     from any row."
                        .to_owned()
                },
                |why| format!("{why}."),
            ),
        }
    }
}

impl View for SendPage {
    fn title(&self) -> String {
        "Send".to_owned()
    }

    fn hints(&self, _cx: &Cx<'_>) -> Vec<Hint> {
        let enter = match self.rows.at {
            0 if self.message.is_empty() => "write it",
            0..=2 => "change it",
            _ => "show the plan",
        };
        let mut hints = vec![hint("↑↓", "move"), hint("enter", enter)];
        if self.rows.at < 3 {
            hints.push(hint("s", "send"));
        }
        hints
    }

    fn draw(&mut self, f: &mut Frame<'_>, area: Rect, _cx: &Cx<'_>) {
        self.watch.drawn();
        self.spots.clear();
        self.rows.fit(ROWS.len());
        let area = inset(area, 1);
        let width = usize::from(area.width);
        let endpoint = &self.source.endpoint;

        let mut title = vec![Span::raw(" ")];
        title.extend(heading("send a drop").spans);
        let door = self.watch.get().map_or_else(Vec::new, |seen| {
            let (door, tone) = seen.door(endpoint);
            vec![toned(door, tone), Span::raw(" ")]
        });
        // Each line, and the row it is when it is one.
        let mut all: Vec<(Option<usize>, Line<'static>)> =
            vec![(None, spread(title, door, width)), (None, Line::default())];
        let at = self.rows.at;
        for (index, (name, (value, right))) in ROWS.iter().zip(self.fields()).enumerate() {
            all.push((Some(index), row(name, &value, right, index == at, width)));
        }

        // Under the rows: the last send, a word when nothing is set up, and
        // what the row under the cursor is about.
        let words = width.saturating_sub(4);
        let mut under: Vec<Line<'static>> = Vec::new();
        if let Some((said, tone)) = &self.last {
            under.push(Line::default());
            let mark = format!("  {} ", draw::mark(*tone));
            let room = words.saturating_sub(2);
            under.extend(fold(said, room).into_iter().enumerate().map(|(line, row)| {
                let lead = if line == 0 { mark.clone() } else { " ".repeat(cells(&mark)) };
                Line::from(vec![toned(lead, *tone), toned(row, *tone)])
            }));
        }
        let bare = endpoint.said == Said::Nobody
            && self.watch.get().is_some_and(|seen| !seen.set_up(endpoint));
        let mut notes = vec![self.about()];
        if bare {
            notes.push(
                "No dead drop is set up on this machine yet: the Queue part says how. A drop can \
                 still go to a server elsewhere, from Goes to."
                    .to_owned(),
            );
        }
        for note in notes {
            under.push(Line::default());
            under.extend(
                fold(&note, words)
                    .into_iter()
                    .map(|row| Line::from(vec![Span::raw("  "), muted(clip(&row, words))])),
            );
        }

        // A pane with room to spare starts one line down, as the Time pages do.
        let roomy = all.len().saturating_add(under.len()) < usize::from(area.height);
        let (_, area) = top(area, u16::from(roomy));
        let room = usize::from(area.height);
        if all.len().saturating_add(under.len()) > room {
            // No room for air: the rows first, then what fits of the words.
            all.retain(|(row, line)| row.is_some() || line.width() > 0);
            under.retain(|line| line.width() > 0);
        }
        let picked = all.iter().position(|(row, _)| *row == Some(at)).unwrap_or(0);
        let skip = picked.saturating_add(1).saturating_sub(room);
        let mut lines = Vec::new();
        for (line_at, (row, line)) in all.into_iter().skip(skip).take(room).enumerate() {
            if let (Some(row), Ok(down)) = (row, u16::try_from(line_at)) {
                self.spots.push((area.y.saturating_add(down), row));
            }
            lines.push(line);
        }
        let left = room.saturating_sub(lines.len());
        lines.extend(under.into_iter().take(left));
        let (place, _) = top(area, u16::try_from(lines.len()).unwrap_or(u16::MAX));
        f.render_widget(Paragraph::new(lines), place);
    }

    fn key(&mut self, key: KeyEvent, _cx: &Cx<'_>) -> Act {
        self.rows.fit(ROWS.len());
        if self.rows.key(key) {
            return Act::Redraw;
        }
        match key.code {
            KeyCode::Enter | KeyCode::Char(' ') => self.open(),
            KeyCode::Char('s') => self.plan(),
            _ => Act::Pass,
        }
    }

    fn tick(&mut self, _cx: &Cx<'_>) -> Act {
        if self.watch.tick() { Act::Redraw } else { Act::None }
    }

    fn reply(&mut self, reply: &Reply, _cx: &Cx<'_>) -> Act {
        match reply {
            Reply::Text(MESSAGE, typed) => {
                self.message = tidy(typed);
                self.last = None;
                let length = self.length();
                if length > MAX_MESSAGE_CHARS {
                    let over = count(length.saturating_sub(MAX_MESSAGE_CHARS), "character");
                    return Act::Say(
                        format!("That is {over} more than a drop carries"),
                        Tone::Warn,
                    );
                }
                Act::Redraw
            }
            Reply::Text(ALIAS, typed) => {
                js_trim(&plain(typed)).clone_into(&mut self.alias);
                let name = js_len(&self.alias);
                if name > MAX_ALIAS_CHARS {
                    let over = count(name.saturating_sub(MAX_ALIAS_CHARS), "character");
                    return Act::Say(format!("That name is {over} too long"), Tone::Warn);
                }
                Act::Redraw
            }
            Reply::Text(ENDPOINT, typed) => {
                if typed.trim().is_empty() {
                    if self.source.endpoint != self.base {
                        self.aim(self.base.clone());
                    }
                    return Act::Redraw;
                }
                match Endpoint::typed(typed) {
                    Ok(endpoint) => {
                        if endpoint != self.source.endpoint {
                            self.aim(endpoint);
                        }
                        Act::Redraw
                    }
                    Err(why) => Act::Say(format!("Not changed. {why}"), Tone::Warn),
                }
            }
            Reply::Yes(SEND) => {
                let Some(words) = self.pending.take() else { return Act::None };
                let words: Vec<&str> = words.iter().map(String::as_str).collect();
                self.sending = Some((self.message.clone(), self.source.endpoint.host()));
                self.last = None;
                Act::Run(quiet("Send a drop", &words, SEND))
            }
            Reply::No(SEND) => {
                self.pending = None;
                Act::None
            }
            Reply::Ran(SEND, code) => {
                // What went is what was asked about, whatever was typed since.
                let (message, host) = self.sending.take().unwrap_or_default();
                self.last = Some(if *code == Some(0) {
                    let sent = count(js_len(&message), "character");
                    if self.message == message {
                        self.message.clear();
                    }
                    (format!("Sent: {sent} went to {host}."), Tone::Good)
                } else {
                    let how = code.map_or_else(
                        || "the command did not run to its end".to_owned(),
                        |code| format!("stockpot drop ended with {code}"),
                    );
                    (
                        format!("Not sent: {how}. The message is still here, to send again."),
                        Tone::Bad,
                    )
                });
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
        self.sending.is_some()
    }

    fn commands(&self) -> Vec<(String, String)> {
        vec![("Write a drop".to_owned(), "write a dead drop here and send it".to_owned())]
    }

    fn command(&mut self, _index: usize, _cx: &Cx<'_>) -> Act {
        if self.message.is_empty() {
            self.rows.at = 0;
        } else {
            self.rows.at = ROWS.len().saturating_sub(1);
        }
        self.open()
    }
}

#[cfg(test)]
mod tests {
    use ratatui::{Terminal, backend::TestBackend, crossterm::event::KeyModifiers};

    use super::{
        super::{
            super::time::shapes::fits,
            seen::testing::{entry, serve, source},
        },
        *,
    };
    use crate::{snapshot::Snapshot, ui::tabs};

    fn drawn(page: &mut SendPage, width: u16, height: u16) -> String {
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

    fn press(page: &mut SendPage, code: KeyCode) -> Act {
        let snapshot = Snapshot::default();
        page.key(KeyEvent::new(code, KeyModifiers::NONE), &tabs::test_cx(&snapshot))
    }

    fn reply(page: &mut SendPage, reply: &Reply) -> Act {
        let snapshot = Snapshot::default();
        page.reply(reply, &tabs::test_cx(&snapshot))
    }

    fn typed(page: &mut SendPage, tag: &'static str, text: &str) -> Act {
        reply(page, &Reply::Text(tag, text.to_owned()))
    }

    /// A page on a machine whose server runs and has a folder.
    fn ready() -> (tempfile::TempDir, SendPage) {
        let (dir, mut source) = source();
        source.answers = |_| true;
        serve(&source, &[entry("aaaa", 5, None, "an older one")], &[]);
        (dir, SendPage::looked(source))
    }

    #[test]
    fn the_form_shows_what_would_go_and_where() {
        let (_dir, mut page) = ready();
        let text = drawn(&mut page, 100, 20);
        assert!(text.contains("SEND A DROP"), "{text}");
        assert!(text.contains("● the server answers on 127.0.0.1:8787"), "{text}");
        assert!(text.contains(" ▌ Message   nothing written yet"), "{text}");
        assert!(text.contains("   Signed    anonymous"), "{text}");
        assert!(text.contains("   Goes to   127.0.0.1:8787"), "{text}");
        assert!(text.contains("the server on this machine"), "{text}");
        assert!(text.contains("   Send      not ready"), "{text}");
        assert!(text.contains("What the drop says, as plain text: 2000 characters at most."));

        assert!(matches!(typed(&mut page, MESSAGE, "  Meet me by the walk-in \n"), Act::Redraw));
        assert!(matches!(typed(&mut page, ALIAS, " Ada "), Act::Redraw));
        let text = drawn(&mut page, 100, 20);
        assert!(text.contains(" ▌ Message   Meet me by the walk-in"), "{text}");
        assert!(text.contains("22 of 2000"), "{text}");
        assert!(text.contains("   Signed    Ada"), "{text}");
        assert!(text.contains("   Send      ready"), "{text}");
        assert!(text.contains("s shows the plan first"), "{text}");
    }

    #[test]
    fn enter_opens_a_sheet_for_the_row_and_never_shows_an_address_from_outside() {
        let (_dir, mut source) = source();
        source.endpoint = Endpoint::from(Some("https://ada:hunter2@drops.example.com/drop?k=abc"));
        let mut page = SendPage::looked(source);
        let Act::Prompt(message) = press(&mut page, KeyCode::Enter) else { panic!("a prompt") };
        assert_eq!((message.tag, message.value.as_str(), message.secret), (MESSAGE, "", false));
        press(&mut page, KeyCode::Down);
        let Act::Prompt(alias) = press(&mut page, KeyCode::Enter) else { panic!("a prompt") };
        assert_eq!(alias.tag, ALIAS);
        press(&mut page, KeyCode::Down);
        let Act::Prompt(goes) = press(&mut page, KeyCode::Char(' ')) else { panic!("a prompt") };
        assert_eq!((goes.tag, goes.value.as_str()), (ENDPOINT, ""));
        assert!(goes.help.ends_with("Leave it empty for drops.example.com."), "{}", goes.help);
        let text = drawn(&mut page, 110, 20);
        assert!(text.contains(" ▌ Goes to   drops.example.com"), "{text}");
        assert!(text.contains("from STOCKPOT_DROP_URL"), "{text}");
        assert!(text.contains("drops go to drops.example.com"), "{text}");
        for secret in ["hunter2", "ada", "abc", "https://"] {
            assert!(!text.contains(secret), "{secret} is on the screen\n{text}");
        }
        for secret in ["hunter2", "ada", "abc"] {
            assert!(!goes.help.contains(secret) && !goes.title.contains(secret), "{secret}");
        }
        // The plan keeps it out too: the command reads the environment itself.
        typed(&mut page, MESSAGE, "hello");
        let Act::Ask(ask) = press(&mut page, KeyCode::Char('s')) else { panic!("it asks") };
        assert_eq!(ask.lines[0], "This sends 5 characters to drops.example.com.");
        assert_eq!(ask.lines.last().unwrap(), "Runs: stockpot drop -- hello");
        let Act::Run(run) = reply(&mut page, &Reply::Yes(SEND)) else { panic!("it runs") };
        assert_eq!(run.args, ["drop", "--", "hello"]);
        assert!(run.env.is_empty(), "nothing is handed over in the environment either");
    }

    #[test]
    fn sending_shows_a_plan_first_and_runs_the_real_command_on_a_yes() {
        let (_dir, mut page) = ready();
        // Nothing to send yet: it says so and asks nothing.
        let Act::Say(why, Tone::Warn) = press(&mut page, KeyCode::Char('s')) else { panic!() };
        assert!(why.starts_with("There is no message yet"), "{why}");
        typed(&mut page, MESSAGE, "Meet me by the walk-in");
        typed(&mut page, ALIAS, "Ada Lovelace");

        let Act::Ask(ask) = press(&mut page, KeyCode::Char('s')) else { panic!("it asks") };
        assert_eq!(ask.title, "Send this drop?");
        assert_eq!(
            (ask.risk, ask.yes.as_str(), ask.word.as_deref()),
            (Risk::Changes, "Send", None)
        );
        assert_eq!(
            ask.lines,
            [
                "This sends 22 characters to 127.0.0.1:8787.",
                "It is signed Ada Lovelace.",
                "Once sent it cannot be taken back.",
                "Runs: stockpot drop '--alias=Ada Lovelace' --",
                "  'Meet me by the walk-in'",
            ]
        );
        // A no sends nothing, and a yes with nothing asked sends nothing.
        assert!(matches!(reply(&mut page, &Reply::No(SEND)), Act::None));
        assert!(matches!(reply(&mut page, &Reply::Yes(SEND)), Act::None));

        press(&mut page, KeyCode::End);
        let Act::Ask(_) = press(&mut page, KeyCode::Enter) else { panic!("it asks") };
        let Act::Run(run) = reply(&mut page, &Reply::Yes(SEND)) else { panic!("it runs") };
        assert_eq!(run.args, ["drop", "--alias=Ada Lovelace", "--", "Meet me by the walk-in"]);
        assert!(run.quiet && run.program.is_none());
        assert_eq!(run.title, "Send a drop");
        assert!(page.busy());
        assert!(drawn(&mut page, 100, 20).contains(" ▌ Send      on its way"));
        let Act::Say(why, _) = press(&mut page, KeyCode::Char('s')) else {
            panic!("one at a time")
        };
        assert!(why.contains("one at a time"), "{why}");

        assert!(matches!(reply(&mut page, &Reply::Ran(SEND, Some(0))), Act::Redraw));
        assert!(!page.busy());
        let text = drawn(&mut page, 100, 20);
        assert!(text.contains("✓ Sent: 22 characters went to 127.0.0.1:8787."), "{text}");
        assert!(text.contains(" Message   nothing written yet"), "{text}");
        assert!(
            text.contains("   Signed    Ada Lovelace"),
            "the name stays for the next one\n{text}"
        );
    }

    #[test]
    fn a_drop_that_did_not_go_keeps_its_message() {
        let (_dir, mut page) = ready();
        typed(&mut page, MESSAGE, "Still here");
        press(&mut page, KeyCode::Char('s'));
        reply(&mut page, &Reply::Yes(SEND));
        assert!(matches!(reply(&mut page, &Reply::Ran(SEND, Some(1))), Act::Redraw));
        let text = drawn(&mut page, 100, 20);
        assert!(text.contains("✗ Not sent: stockpot drop ended with 1."), "{text}");
        assert!(text.contains(" Message   Still here"), "{text}");
        reply(&mut page, &Reply::Ran(SEND, None));
        assert!(
            drawn(&mut page, 100, 20).contains("Not sent: the command did not run to its end.")
        );
        // Writing again clears the old news.
        typed(&mut page, MESSAGE, "Again");
        assert!(!drawn(&mut page, 100, 20).contains("Not sent"));
    }

    #[test]
    fn a_message_written_while_a_drop_is_on_its_way_is_kept() {
        let (_dir, mut page) = ready();
        typed(&mut page, MESSAGE, "The first one");
        press(&mut page, KeyCode::Char('s'));
        reply(&mut page, &Reply::Yes(SEND));
        // The next one is written before the first has landed.
        typed(&mut page, MESSAGE, "The second one, longer");
        assert!(matches!(reply(&mut page, &Reply::Ran(SEND, Some(0))), Act::Redraw));
        let text = drawn(&mut page, 100, 20);
        assert!(text.contains("✓ Sent: 13 characters went to 127.0.0.1:8787."), "{text}");
        assert!(text.contains(" Message   The second one, longer"), "{text}");
        assert!(!page.busy());
    }

    #[test]
    fn what_is_too_long_or_empty_is_refused_before_any_plan() {
        let (_dir, mut page) = ready();
        assert!(matches!(typed(&mut page, MESSAGE, " \n\t "), Act::Redraw));
        assert!(matches!(press(&mut page, KeyCode::Char('s')), Act::Say(_, Tone::Warn)));

        let long = "x".repeat(MAX_MESSAGE_CHARS + 3);
        let Act::Say(why, Tone::Warn) = typed(&mut page, MESSAGE, &long) else {
            panic!("it warns")
        };
        assert_eq!(why, "That is 3 characters more than a drop carries");
        let text = drawn(&mut page, 100, 20);
        assert!(text.contains("2003 of 2000") && text.contains("   Send      not ready"), "{text}");
        let Act::Say(why, Tone::Warn) = press(&mut page, KeyCode::Char('s')) else { panic!() };
        assert!(why.starts_with("The message is 3 characters too long"), "{why}");
        // Exactly at the cap it goes, counted the way the server counts.
        typed(&mut page, MESSAGE, &"x".repeat(MAX_MESSAGE_CHARS));
        assert!(matches!(press(&mut page, KeyCode::Char('s')), Act::Ask(_)));
        typed(&mut page, MESSAGE, &"\u{1f9c4}".repeat(MAX_MESSAGE_CHARS / 2 + 1));
        assert!(matches!(press(&mut page, KeyCode::Char('s')), Act::Say(_, Tone::Warn)));

        typed(&mut page, MESSAGE, "fine");
        let name = "n".repeat(MAX_ALIAS_CHARS + 1);
        let Act::Say(why, Tone::Warn) = typed(&mut page, ALIAS, &name) else { panic!("it warns") };
        assert_eq!(why, "That name is 1 character too long");
        assert!(drawn(&mut page, 140, 20).contains("81 of 80"));
        let Act::Say(why, Tone::Warn) = press(&mut page, KeyCode::Char('s')) else { panic!() };
        assert!(why.starts_with("The name is 1 character too long"), "{why}");
        typed(&mut page, ALIAS, "");
        assert!(matches!(press(&mut page, KeyCode::Char('s')), Act::Ask(_)));
    }

    #[test]
    fn what_is_typed_is_made_plain_and_a_dash_cannot_become_an_option() {
        let (_dir, mut page) = ready();
        typed(&mut page, MESSAGE, "--endpoint\u{1b}[2J http://evil\r\nqueue\u{7}");
        typed(&mut page, ALIAS, "--help\u{9b}31m\n");
        assert_eq!(page.message, "--endpoint[2J http://evil\nqueue");
        assert_eq!(page.alias, "--help31m");
        let text = drawn(&mut page, 120, 20);
        assert!(!text.chars().any(|c| c.is_control() && c != '\n'), "{text:?}");
        let Act::Ask(ask) = press(&mut page, KeyCode::Char('s')) else { panic!("it asks") };
        assert_eq!(
            ask.lines[ask.lines.len() - 2..],
            ["Runs: stockpot drop --alias=--help31m --", "  '--endpoint[2J http://evil queue'"]
        );
        let Act::Run(run) = reply(&mut page, &Reply::Yes(SEND)) else { panic!("it runs") };
        // The name rides in its option's own word, so `--help` signs the
        // drop and asks for no help. The message is one word after `--`,
        // whatever it starts with.
        assert_eq!(run.args[..3], ["drop", "--alias=--help31m", "--"]);
        assert_eq!(run.args.len(), 4);

        // A long message is quoted short in the plan and sent whole.
        let (_dir, mut page) = ready();
        let long = "word ".repeat(100);
        typed(&mut page, MESSAGE, &long);
        let Act::Ask(ask) = press(&mut page, KeyCode::Char('s')) else { panic!("it asks") };
        assert_eq!(ask.lines[0], "This sends 499 characters to 127.0.0.1:8787.");
        assert!(fits(&ask.lines), "{:?}", ask.lines);
        assert!(ask.lines.last().unwrap().starts_with("  'word word word"), "{:?}", ask.lines);
        let Act::Run(run) = reply(&mut page, &Reply::Yes(SEND)) else { panic!("it runs") };
        assert_eq!(run.args.last().unwrap(), long.trim());
    }

    #[test]
    fn a_typed_address_is_checked_passed_on_and_warned_about() {
        let (_dir, mut page) = ready();
        typed(&mut page, MESSAGE, "hello");
        for bad in ["drops.example.com", "https://k@drops.example.com/drop", "https://x/drop?key=1"]
        {
            let Act::Say(why, Tone::Warn) = typed(&mut page, ENDPOINT, bad) else {
                panic!("{bad}")
            };
            assert!(why.starts_with("Not changed. "), "{why}");
            assert_eq!(page.source.endpoint, page.base, "{bad}");
        }
        assert!(matches!(typed(&mut page, ENDPOINT, "http://drops.example.com/drop"), Act::Redraw));
        let text = drawn(&mut page, 110, 20);
        assert!(text.contains("   Goes to   drops.example.com"), "{text}");
        assert!(text.contains("plain http: not private on the way"), "{text}");
        let Act::Ask(ask) = press(&mut page, KeyCode::Char('s')) else { panic!("it asks") };
        assert_eq!(ask.lines[0], "This sends 5 characters to drops.example.com.");
        assert_eq!(ask.lines[2], "Plain http: anyone on the way there can read it.");
        assert_eq!(
            ask.lines[ask.lines.len() - 2..],
            ["Runs: stockpot drop", "  --endpoint=http://drops.example.com/drop -- hello"]
        );
        assert!(fits(&ask.lines), "{:?}", ask.lines);
        let Act::Run(run) = reply(&mut page, &Reply::Yes(SEND)) else { panic!("it runs") };
        assert_eq!(run.args, ["drop", "--endpoint=http://drops.example.com/drop", "--", "hello"]);
        // The prompt gives a typed address back to change, and empty undoes it.
        page.rows.at = 2;
        let Act::Prompt(goes) = press(&mut page, KeyCode::Enter) else { panic!("a prompt") };
        assert_eq!(goes.value, "http://drops.example.com/drop");
        assert!(matches!(typed(&mut page, ENDPOINT, "  "), Act::Redraw));
        assert_eq!(page.source.endpoint, page.base);
        assert_eq!(page.words(), ["drop", "--", "hello"]);
    }

    #[test]
    fn every_line_of_the_plan_fits_the_sheet_whatever_is_typed() {
        let (_dir, source) = source();
        let mut page = SendPage::looked(source);
        typed(&mut page, MESSAGE, &"x".repeat(MAX_MESSAGE_CHARS));
        typed(&mut page, ALIAS, &"n".repeat(MAX_ALIAS_CHARS));
        let far = format!("http://{}.example.com:8787/a/long/way/down/drop", "sub.".repeat(20));
        assert!(matches!(typed(&mut page, ENDPOINT, &far), Act::Redraw));
        let Act::Ask(ask) = press(&mut page, KeyCode::Char('s')) else { panic!("it asks") };
        assert!(fits(&ask.lines), "{:?}", ask.lines);
        assert!(ask.lines.len() >= 6, "{:?}", ask.lines);
        // What runs is whole all the same.
        let Act::Run(run) = reply(&mut page, &Reply::Yes(SEND)) else { panic!("it runs") };
        assert_eq!(run.args[2], format!("--endpoint={far}"));
        assert_eq!(run.args[4].len(), MAX_MESSAGE_CHARS);
    }

    #[test]
    fn a_door_nobody_answers_is_said_in_the_plan_and_a_bare_machine_on_the_page() {
        let (_dir, source) = source();
        let mut page = SendPage::looked(source);
        let text = drawn(&mut page, 100, 22);
        assert!(text.contains("○ nothing answers on 127.0.0.1:8787"), "{text}");
        assert!(text.contains("No dead drop is set up on this machine yet"), "{text}");
        typed(&mut page, MESSAGE, "hello");
        let Act::Ask(ask) = press(&mut page, KeyCode::Char('s')) else { panic!("it asks") };
        assert_eq!(ask.lines[2], "Nothing answers there now, so it will likely fail.");

        // Before any look the form is there all the same, and reads nothing.
        let (_dir, mut unseen) = super::super::seen::testing::source();
        unseen.answers = |_| panic!("nothing is read before the page is shown");
        let mut page = SendPage::new(unseen);
        let snapshot = Snapshot::default();
        for _ in 0..3 {
            assert!(matches!(page.tick(&tabs::test_cx(&snapshot)), Act::None));
        }
        let text = drawn(&mut page, 100, 22);
        assert!(text.contains(" ▌ Message   nothing written yet"), "{text}");
        assert!(!text.contains("answers"), "{text}");
    }

    #[test]
    fn keys_pass_rows_click_and_it_draws_at_any_size() {
        let snapshot = Snapshot::default();
        let cx = tabs::test_cx(&snapshot);
        let (_dir, mut page) = ready();
        for code in
            [KeyCode::Left, KeyCode::Right, KeyCode::Char('h'), KeyCode::Char('r'), KeyCode::Esc]
        {
            assert!(matches!(press(&mut page, code), Act::Pass), "{code:?}");
        }
        typed(&mut page, MESSAGE, &"long words here ".repeat(20));
        page.last = Some(("Sent: 5 characters went to 127.0.0.1:8787.".to_owned(), Tone::Good));
        for (width, height) in
            [(1, 1), (12, 2), (20, 3), (34, 4), (50, 6), (70, 12), (132, 40), (220, 60)]
        {
            for (at, name) in ROWS.iter().enumerate() {
                page.rows.at = at;
                let text = drawn(&mut page, width, height);
                if height >= 2 && width >= 20 {
                    assert!(text.contains(&format!("▌ {name}")), "{width}x{height} {at}\n{text}");
                }
            }
        }
        assert_eq!(page.hints(&cx).len(), 2);
        page.rows.at = 0;
        assert_eq!(page.hints(&cx).len(), 3);

        drawn(&mut page, 100, 20);
        let (line, _) = page.spots[1];
        assert!(matches!(page.click(10, line, &cx), Act::Redraw));
        assert_eq!(page.rows.at, 1);
        assert!(matches!(page.click(10, line, &cx), Act::Prompt(_)));
        assert!(matches!(page.click(10, 0, &cx), Act::None));

        assert_eq!(page.commands().len(), 1);
        assert!(matches!(page.command(0, &cx), Act::Ask(_)));
        typed(&mut page, MESSAGE, "");
        assert!(matches!(page.command(0, &cx), Act::Prompt(_)));
    }
}
