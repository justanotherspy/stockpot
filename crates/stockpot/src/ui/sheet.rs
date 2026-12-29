//! What lies over a page for a moment: a question, a choice, a field, the
//! list of keys, the list of commands. A sheet takes every key until it closes.

use ratatui::{
    Frame,
    crossterm::event::{KeyCode, KeyEvent, KeyModifiers},
    layout::{Alignment, Rect},
    style::{Modifier, Style},
    text::{Line, Span},
    widgets::{Block, BorderType, Borders, Clear, Padding, Paragraph},
};

use super::{
    kit::{
        draw::{self, bottom, centred, faint, key as key_span, muted, plain, strong, top},
        input::Input,
        pager::Pager,
        rows::Rows,
        text::{cells, clip, fold},
    },
    view::{Ask, Pick, Prompt, Reply, Risk},
};
use crate::theme;

/// What a key did to a sheet.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Done {
    /// It is still open.
    Stay,
    /// It closed, with nothing to tell.
    Close,
    /// It closed with an answer for the page that opened it.
    Reply(Reply),
    /// It closed on the command with this number.
    Command(usize),
}

/// The sheet that is open.
pub(super) enum Sheet {
    /// A yes or no.
    Confirm(Confirm),
    /// One of a few.
    Pick(Picker),
    /// A line of text.
    Prompt(Prompter),
    /// Text to read: the keys, the welcome.
    Text(TextSheet),
    /// Every command, to search.
    Palette(Palette),
}

impl Sheet {
    /// A key, for whichever sheet it is.
    pub(super) fn key(&mut self, key: KeyEvent) -> Done {
        match self {
            Self::Confirm(sheet) => sheet.key(key),
            Self::Pick(sheet) => sheet.key(key),
            Self::Prompt(sheet) => sheet.key(key),
            Self::Text(sheet) => sheet.key(key),
            Self::Palette(sheet) => sheet.key(key),
        }
    }

    /// Pasted text, for the sheets with a field.
    pub(super) fn paste(&mut self, text: &str) {
        match self {
            Self::Confirm(sheet) => sheet.typed.paste(text),
            Self::Prompt(sheet) => sheet.input.paste(text),
            Self::Palette(sheet) => {
                sheet.input.paste(text);
                sheet.filter();
            }
            Self::Pick(_) | Self::Text(_) => {}
        }
    }

    /// The wheel, for the sheets that scroll.
    pub(super) fn wheel(&mut self, down: bool) {
        match self {
            Self::Confirm(sheet) => sheet.rows.wheel(down),
            Self::Pick(sheet) => sheet.rows.wheel(down),
            Self::Text(sheet) => sheet.pager.wheel(down),
            Self::Palette(sheet) => sheet.rows.wheel(down),
            Self::Prompt(_) => {}
        }
    }

    /// Draws it over the middle of `area`.
    pub(super) fn draw(&mut self, f: &mut Frame<'_>, area: Rect) {
        match self {
            Self::Confirm(sheet) => sheet.draw(f, area),
            Self::Pick(sheet) => sheet.draw(f, area),
            Self::Prompt(sheet) => sheet.draw(f, area),
            Self::Text(sheet) => sheet.draw(f, area),
            Self::Palette(sheet) => sheet.draw(f, area),
        }
    }
}

/// The box every sheet is drawn in: cleared, bordered, titled, with the keys
/// at its foot. Returns the room inside.
fn sheet_box(
    f: &mut Frame<'_>,
    area: Rect,
    size: (u16, u16),
    title: &str,
    colour: ratatui::style::Color,
    foot: &[(&str, &str)],
) -> Rect {
    let place = centred(area, size.0.min(area.width.saturating_sub(2)), size.1);
    f.render_widget(Clear, place);
    let mut keys = vec![Span::raw(" ")];
    for (at, (name, does)) in foot.iter().enumerate() {
        if at > 0 {
            keys.push(faint(" · "));
        }
        keys.push(key_span(name));
        keys.push(muted(format!(" {does}")));
    }
    keys.push(Span::raw(" "));
    let block = Block::new()
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(Style::new().fg(colour))
        .style(Style::new().bg(theme::back()).fg(theme::text()))
        .padding(Padding::new(2, 2, 1, 0))
        .title(Line::from(vec![
            Span::raw(" "),
            Span::styled(title.to_owned(), Style::new().fg(colour).add_modifier(Modifier::BOLD)),
            Span::raw(" "),
        ]))
        .title_bottom(Line::from(keys).alignment(Alignment::Center));
    let inner = block.inner(place);
    f.render_widget(block, place);
    inner
}

fn fit(lines: usize, most: u16) -> u16 {
    u16::try_from(lines).unwrap_or(u16::MAX).min(most)
}

/// A question asked before anything is changed.
pub(super) struct Confirm {
    ask: Ask,
    /// Whether the yes button has the cursor.
    on_yes: bool,
    rows: Rows,
    typed: Input,
}

impl Confirm {
    /// The sheet for `ask`. The cursor starts on yes only when that is safe.
    pub(super) fn new(ask: Ask) -> Self {
        let on_yes = ask.risk < Risk::Destroys && ask.word.is_none();
        let mut rows = Rows::default();
        rows.fit(ask.lines.len());
        Self { ask, on_yes, rows, typed: Input::default() }
    }

    /// Whether yes can be said yet: the word, when there is one, is typed.
    fn armed(&self) -> bool {
        self.ask.word.as_ref().is_none_or(|word| self.typed.value().trim() == word.as_str())
    }

    fn yes(&self) -> Done {
        if self.armed() { Done::Reply(Reply::Yes(self.ask.tag)) } else { Done::Stay }
    }

    const fn no(&self) -> Done {
        Done::Reply(Reply::No(self.ask.tag))
    }

    fn key(&mut self, key: KeyEvent) -> Done {
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        match key.code {
            KeyCode::Char('c') if ctrl => return self.no(),
            KeyCode::Enter if self.on_yes || self.ask.word.is_some() => return self.yes(),
            // Enter is a no only once the arm above has passed it by.
            KeyCode::Esc | KeyCode::Enter => return self.no(),
            KeyCode::Tab | KeyCode::BackTab => self.on_yes = !self.on_yes,
            KeyCode::PageUp | KeyCode::PageDown | KeyCode::Up | KeyCode::Down => {
                self.rows.key(key);
            }
            // With a word to type, letters are that word.
            _ if self.ask.word.is_some() => {
                self.typed.key(key);
            }
            KeyCode::Left | KeyCode::Char('h') => self.on_yes = true,
            KeyCode::Right | KeyCode::Char('l') => self.on_yes = false,
            KeyCode::Char('y' | 'Y') if !ctrl => return self.yes(),
            KeyCode::Char('n' | 'N' | 'q') if !ctrl => return self.no(),
            _ => {
                self.rows.key(key);
            }
        }
        Done::Stay
    }

    fn draw(&mut self, f: &mut Frame<'_>, area: Rect) {
        let colour = draw::risk(self.ask.risk);
        let stake = match self.ask.risk {
            Risk::Reads => "This only looks. Nothing on this machine changes.",
            Risk::Changes => "This changes things on this machine.",
            Risk::Destroys => "This cannot be undone.",
        };
        let width = 64.min(area.width.saturating_sub(2));
        let wide = usize::from(width.saturating_sub(6));
        let word_rows: u16 = if self.ask.word.is_some() { 2 } else { 0 };
        let most = area.height.saturating_sub(word_rows.saturating_add(9)).max(1);
        let listed = fit(self.ask.lines.len(), most);
        let height = listed
            .saturating_add(7)
            .saturating_add(u16::from(listed > 0))
            .saturating_add(word_rows);
        let foot: &[(&str, &str)] = if self.ask.word.is_some() {
            &[("enter", "go on"), ("esc", "cancel")]
        } else {
            &[("y", "yes"), ("n", "no"), ("←→", "choose"), ("enter", "press")]
        };
        let inner = sheet_box(f, area, (width, height), &self.ask.title, colour, foot);

        let (head, rest) = top(inner, 2);
        let stake_style = Style::new().fg(colour).add_modifier(Modifier::BOLD);
        f.render_widget(Paragraph::new(Span::styled(stake, stake_style)), head);
        let (rest, buttons) = bottom(rest, 2);
        let (list, word) = bottom(rest, word_rows);

        let window = self.rows.window(usize::from(listed));
        let more = self.ask.lines.len().saturating_sub(window.end);
        let mut lines: Vec<Line<'static>> = self
            .ask
            .lines
            .iter()
            .enumerate()
            .skip(window.start)
            .take(window.len())
            .map(|(_, line)| {
                Line::from(vec![
                    Span::styled("• ", Style::new().fg(colour)),
                    plain(clip(line, wide.saturating_sub(2))),
                ])
            })
            .collect();
        if more > 0
            && let Some(last) = lines.last_mut()
        {
            *last = Line::from(muted(format!("… and {} more (↓)", more.saturating_add(1))));
        }
        f.render_widget(Paragraph::new(lines), list);

        if let Some(expected) = &self.ask.word {
            let mut line = vec![muted(format!("Type {expected} to go on: "))];
            let room = usize::from(word.width).saturating_sub(cells(expected).saturating_add(20));
            line.extend(self.typed.line(room.max(4), true).spans);
            f.render_widget(Paragraph::new(Line::from(line)), word);
        }

        let button = |label: &str, lit: bool, colour| {
            if lit {
                Span::styled(
                    format!("  {label}  "),
                    Style::new().fg(theme::back()).bg(colour).add_modifier(Modifier::BOLD),
                )
            } else {
                Span::styled(format!("  {label}  "), Style::new().fg(theme::muted()))
            }
        };
        let armed = self.armed();
        let yes_colour = if armed { colour } else { theme::faint() };
        let with_word = self.ask.word.is_some();
        let line = Line::from(vec![
            button(&self.ask.yes, (self.on_yes || with_word) && armed, yes_colour),
            Span::raw("   "),
            button("Cancel", !self.on_yes && !with_word, theme::muted()),
        ]);
        let (_, row) = bottom(buttons, 1);
        f.render_widget(Paragraph::new(line).alignment(Alignment::Center), row);
    }
}

/// A choice of one.
pub(super) struct Picker {
    pick: Pick,
    rows: Rows,
}

impl Picker {
    /// The sheet for `pick`, the cursor where it asks.
    pub(super) fn new(pick: Pick) -> Self {
        let mut rows = Rows::default();
        rows.fit(pick.choices.len());
        rows.at = pick.at.min(pick.choices.len().saturating_sub(1));
        Self { pick, rows }
    }

    fn key(&mut self, key: KeyEvent) -> Done {
        match key.code {
            KeyCode::Esc | KeyCode::Char('q') => Done::Reply(Reply::No(self.pick.tag)),
            KeyCode::Enter | KeyCode::Char(' ') if !self.pick.choices.is_empty() => {
                Done::Reply(Reply::Picked(self.pick.tag, self.rows.at))
            }
            _ => {
                self.rows.key(key);
                Done::Stay
            }
        }
    }

    fn draw(&mut self, f: &mut Frame<'_>, area: Rect) {
        let widest = self.pick.choices.iter().map(|choice| cells(choice)).max().unwrap_or(0);
        let width = u16::try_from(widest.saturating_add(10)).unwrap_or(u16::MAX).clamp(36, 72);
        let most = area.height.saturating_sub(6).max(1);
        let listed = fit(self.pick.choices.len(), most);
        let foot = [("↑↓", "move"), ("enter", "choose"), ("esc", "cancel")];
        let size = (width, listed.saturating_add(4));
        let inner = sheet_box(f, area, size, &self.pick.title, theme::accent(), &foot);
        let window = self.rows.window(usize::from(listed));
        let wide = usize::from(inner.width);
        let lines: Vec<Line<'static>> = window
            .filter_map(|at| self.pick.choices.get(at).map(|choice| (at, choice)))
            .map(|(at, choice)| {
                draw::Row {
                    mark: if at == self.pick.at { draw::accent("●") } else { faint("○") },
                    name: choice,
                    detail: "",
                    right: Span::raw(""),
                    picked: at == self.rows.at,
                    name_width: 0,
                }
                .line(wide)
            })
            .collect();
        f.render_widget(Paragraph::new(lines), inner);
    }
}

/// A line of text to type.
pub(super) struct Prompter {
    prompt: Prompt,
    input: Input,
}

impl Prompter {
    /// The sheet for `prompt`, its field filled as it asks.
    pub(super) fn new(prompt: Prompt) -> Self {
        let mut input = Input::new(&prompt.value);
        input.secret = prompt.secret;
        Self { prompt, input }
    }

    fn key(&mut self, key: KeyEvent) -> Done {
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        match key.code {
            KeyCode::Esc => Done::Reply(Reply::No(self.prompt.tag)),
            KeyCode::Char('c') if ctrl => Done::Reply(Reply::No(self.prompt.tag)),
            KeyCode::Enter => Done::Reply(Reply::Text(self.prompt.tag, self.input.value())),
            _ => {
                self.input.key(key);
                Done::Stay
            }
        }
    }

    fn draw(&self, f: &mut Frame<'_>, area: Rect) {
        let width = 68.min(area.width.saturating_sub(2));
        let wide = usize::from(width.saturating_sub(6)).max(1);
        let help = fold(&self.prompt.help, wide);
        let help_rows = fit(help.len(), 6);
        let foot = [("enter", "done"), ("esc", "cancel")];
        let size = (width, help_rows.saturating_add(5).saturating_add(u16::from(help_rows > 0)));
        let inner = sheet_box(f, area, size, &self.prompt.title, theme::accent(), &foot);
        let (field, rest) = top(inner, 1);
        let mut line = vec![draw::accent("› ")];
        line.extend(self.input.line(wide.saturating_sub(2), true).spans);
        f.render_widget(Paragraph::new(Line::from(line)), field);
        let (_, rest) = top(rest, 1);
        let help: Vec<Line<'static>> = help.into_iter().map(|row| Line::from(muted(row))).collect();
        f.render_widget(Paragraph::new(help), rest);
    }
}

/// Text to read, and nothing to decide.
pub(super) struct TextSheet {
    title: String,
    pager: Pager,
    lines: usize,
    widest: usize,
}

impl TextSheet {
    /// A sheet titled `title` over `lines`.
    pub(super) fn new(title: impl Into<String>, lines: Vec<Line<'static>>) -> Self {
        let widest = lines.iter().map(Line::width).max().unwrap_or(0);
        Self { title: title.into(), lines: lines.len(), pager: Pager::new(lines), widest }
    }

    fn key(&mut self, key: KeyEvent) -> Done {
        if self.pager.typing() {
            self.pager.key(key);
            return Done::Stay;
        }
        match key.code {
            KeyCode::Esc | KeyCode::Enter | KeyCode::Char('q' | '?') => Done::Close,
            _ => {
                self.pager.key(key);
                Done::Stay
            }
        }
    }

    fn draw(&mut self, f: &mut Frame<'_>, area: Rect) {
        let width = u16::try_from(self.widest.saturating_add(6)).unwrap_or(u16::MAX).clamp(40, 84);
        let height = fit(self.lines.saturating_add(4), area.height.saturating_sub(2).max(5));
        let foot = [("↑↓", "scroll"), ("/", "find"), ("esc", "close")];
        let inner = sheet_box(f, area, (width, height), &self.title, theme::accent(), &foot);
        self.pager.draw(f, inner);
    }
}

/// One thing the palette offers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Entry {
    /// Where it belongs: a tab's name, "Go to", "Run".
    pub group: String,
    /// What it is called.
    pub name: String,
    /// A line about it.
    pub about: String,
}

/// Every command, narrowed as one types.
pub(super) struct Palette {
    entries: Vec<Entry>,
    input: Input,
    /// The entries that match, best first, by their number.
    hits: Vec<usize>,
    rows: Rows,
}

impl Palette {
    /// A palette over `entries`, all of them listed to begin with.
    pub(super) fn new(entries: Vec<Entry>) -> Self {
        let mut palette =
            Self { entries, input: Input::default(), hits: Vec::new(), rows: Rows::default() };
        palette.filter();
        palette
    }

    /// Narrows the list to what the field says: every word typed has to be in
    /// the entry, and a match in the name beats one in the rest.
    fn filter(&mut self) {
        let typed = self.input.value().to_lowercase();
        let words: Vec<&str> = typed.split_whitespace().collect();
        let mut scored: Vec<(u32, usize)> = self
            .entries
            .iter()
            .enumerate()
            .filter_map(|(at, entry)| {
                let name = entry.name.to_lowercase();
                let rest = format!("{} {}", entry.group, entry.about).to_lowercase();
                let mut score = 0_u32;
                for word in &words {
                    let worse = if name.starts_with(word) {
                        0
                    } else if name.split_whitespace().any(|part| part.starts_with(word)) {
                        1
                    } else if name.contains(word) {
                        2
                    } else if rest.split_whitespace().any(|part| part.starts_with(word)) {
                        // The start of a command's own word: "res" finds restock.
                        3
                    } else if rest.contains(word) {
                        4
                    } else {
                        return None;
                    };
                    score = score.saturating_add(worse);
                }
                Some((score, at))
            })
            .collect();
        // Stable: among equals the order of the list stays.
        scored.sort_by_key(|(score, _)| *score);
        self.hits = scored.into_iter().map(|(_, at)| at).collect();
        self.rows = Rows::default();
        self.rows.fit(self.hits.len());
    }

    fn key(&mut self, key: KeyEvent) -> Done {
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        match key.code {
            KeyCode::Esc => Done::Close,
            KeyCode::Char('c') if ctrl => Done::Close,
            KeyCode::Enter => {
                self.hits.get(self.rows.at).map_or(Done::Stay, |at| Done::Command(*at))
            }
            KeyCode::Up | KeyCode::Down | KeyCode::PageUp | KeyCode::PageDown => {
                self.rows.key(key);
                Done::Stay
            }
            KeyCode::Char('n') if ctrl => {
                self.rows.key(KeyEvent::new(KeyCode::Down, KeyModifiers::NONE));
                Done::Stay
            }
            KeyCode::Char('p') if ctrl => {
                self.rows.key(KeyEvent::new(KeyCode::Up, KeyModifiers::NONE));
                Done::Stay
            }
            _ => {
                if self.input.key(key) {
                    self.filter();
                }
                Done::Stay
            }
        }
    }

    fn draw(&mut self, f: &mut Frame<'_>, area: Rect) {
        let width = 76.min(area.width.saturating_sub(2));
        let listed = area.height.saturating_sub(10).clamp(3, 14);
        let foot = [("↑↓", "move"), ("enter", "go"), ("esc", "close")];
        let size = (width, listed.saturating_add(6));
        let inner = sheet_box(f, area, size, "Commands", theme::accent(), &foot);
        let (field, rest) = top(inner, 2);
        let mut line = vec![draw::accent("› ")];
        if self.input.is_empty() {
            line.push(Span::styled(" ", Style::new().bg(theme::accent())));
            line.push(faint(" type to search every command"));
        } else {
            line.extend(self.input.line(usize::from(field.width).saturating_sub(2), true).spans);
        }
        f.render_widget(Paragraph::new(Line::from(line)), field);
        let wide = usize::from(rest.width);
        let group_width =
            self.entries.iter().map(|entry| cells(&entry.group)).max().unwrap_or(0).min(12);
        let name_width = self
            .hits
            .iter()
            .filter_map(|at| self.entries.get(*at))
            .map(|entry| cells(&entry.name))
            .max()
            .unwrap_or(0)
            .min(wide / 2);
        let window = self.rows.window(usize::from(rest.height));
        let lines: Vec<Line<'static>> = if self.hits.is_empty() {
            vec![Line::from(muted("nothing by that name"))]
        } else {
            window
                .filter_map(|row| self.hits.get(row).map(|at| (row, *at)))
                .filter_map(|(row, at)| self.entries.get(at).map(|entry| (row, entry)))
                .map(|(row, entry)| {
                    draw::Row {
                        mark: muted(format!("{:<group_width$}", clip(&entry.group, group_width))),
                        name: &entry.name,
                        detail: &entry.about,
                        right: Span::raw(""),
                        picked: row == self.rows.at,
                        name_width,
                    }
                    .line(wide)
                })
                .collect()
        };
        f.render_widget(Paragraph::new(lines), rest);
    }
}

/// The lines of a key table: a heading, then `keys  what they do`.
pub(super) fn key_table(title: &str, keys: &[(String, String)]) -> Vec<Line<'static>> {
    let width = keys.iter().map(|(name, _)| cells(name)).max().unwrap_or(0);
    let mut lines = vec![draw::heading(title)];
    lines.extend(keys.iter().map(|(name, does)| {
        Line::from(vec![
            Span::raw("  "),
            key_span(&format!("{name:<width$}")),
            Span::raw("  "),
            plain(does.clone()),
        ])
    }));
    lines.push(Line::default());
    lines
}

/// A heading and a paragraph, for a sheet of prose.
pub(super) fn prose(title: &str, text: &str, width: usize) -> Vec<Line<'static>> {
    let mut lines = vec![Line::from(strong(title))];
    lines.extend(fold(text, width).into_iter().map(|row| Line::from(muted(row))));
    lines.push(Line::default());
    lines
}

#[cfg(test)]
mod tests {
    use ratatui::{Terminal, backend::TestBackend};

    use super::*;

    fn press(sheet: &mut Sheet, code: KeyCode) -> Done {
        sheet.key(KeyEvent::new(code, KeyModifiers::NONE))
    }

    fn type_in(sheet: &mut Sheet, text: &str) {
        for c in text.chars() {
            press(sheet, KeyCode::Char(c));
        }
    }

    fn drawn(sheet: &mut Sheet, width: u16, height: u16) -> String {
        let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
        terminal.draw(|f| sheet.draw(f, f.area())).unwrap();
        let buffer = terminal.backend().buffer().clone();
        (0..height)
            .map(|y| (0..width).map(|x| buffer[(x, y)].symbol().to_owned()).collect::<String>())
            .map(|row| row.trim_end().to_owned())
            .collect::<Vec<_>>()
            .join("\n")
    }

    fn ask(risk: Risk, word: Option<&str>) -> Ask {
        Ask {
            title: "Update 2 things?".into(),
            lines: vec!["Rust: 1.90 to 1.91".into(), "Node: 24 to 25".into()],
            risk,
            yes: "Update".into(),
            word: word.map(str::to_owned),
            tag: "go",
        }
    }

    #[test]
    fn a_change_is_one_key_away_and_can_be_refused() {
        let mut sheet = Sheet::Confirm(Confirm::new(ask(Risk::Changes, None)));
        let text = drawn(&mut sheet, 80, 24);
        assert!(text.contains("Update 2 things?"), "{text}");
        assert!(text.contains("This changes things on this machine."), "{text}");
        assert!(
            text.contains("• Rust: 1.90 to 1.91") && text.contains("• Node: 24 to 25"),
            "{text}"
        );
        assert_eq!(press(&mut sheet, KeyCode::Enter), Done::Reply(Reply::Yes("go")));
        assert_eq!(press(&mut sheet, KeyCode::Char('y')), Done::Reply(Reply::Yes("go")));
        assert_eq!(press(&mut sheet, KeyCode::Char('n')), Done::Reply(Reply::No("go")));
        assert_eq!(press(&mut sheet, KeyCode::Esc), Done::Reply(Reply::No("go")));
        assert_eq!(press(&mut sheet, KeyCode::Right), Done::Stay);
        assert_eq!(press(&mut sheet, KeyCode::Enter), Done::Reply(Reply::No("go")));
    }

    #[test]
    fn what_cannot_be_undone_starts_on_cancel() {
        let mut sheet = Sheet::Confirm(Confirm::new(ask(Risk::Destroys, None)));
        assert!(drawn(&mut sheet, 80, 24).contains("This cannot be undone."));
        assert_eq!(press(&mut sheet, KeyCode::Enter), Done::Reply(Reply::No("go")));
        assert_eq!(press(&mut sheet, KeyCode::Left), Done::Stay);
        assert_eq!(press(&mut sheet, KeyCode::Enter), Done::Reply(Reply::Yes("go")));
    }

    #[test]
    fn a_word_has_to_be_typed_before_yes_counts() {
        let mut sheet = Sheet::Confirm(Confirm::new(ask(Risk::Destroys, Some("flash"))));
        assert!(drawn(&mut sheet, 80, 24).contains("Type flash to go on:"));
        assert_eq!(press(&mut sheet, KeyCode::Enter), Done::Stay);
        // The letters are the word: y does not say yes, and n does not say no.
        assert_eq!(press(&mut sheet, KeyCode::Char('y')), Done::Stay);
        assert_eq!(press(&mut sheet, KeyCode::Char('n')), Done::Stay);
        assert_eq!(press(&mut sheet, KeyCode::Backspace), Done::Stay);
        assert_eq!(press(&mut sheet, KeyCode::Backspace), Done::Stay);
        type_in(&mut sheet, "flas");
        assert_eq!(press(&mut sheet, KeyCode::Enter), Done::Stay);
        type_in(&mut sheet, "h");
        assert_eq!(press(&mut sheet, KeyCode::Enter), Done::Reply(Reply::Yes("go")));
        assert_eq!(press(&mut sheet, KeyCode::Esc), Done::Reply(Reply::No("go")));
    }

    #[test]
    fn a_long_list_is_cut_and_says_so() {
        let mut long = ask(Risk::Changes, None);
        long.lines = (0..40).map(|at| format!("thing {at}")).collect();
        let mut sheet = Sheet::Confirm(Confirm::new(long));
        let text = drawn(&mut sheet, 80, 20);
        assert!(text.contains("• thing 0"), "{text}");
        assert!(text.contains("more (↓)"), "{text}");
        assert!(text.contains("Update") && text.contains("Cancel"), "{text}");
    }

    #[test]
    fn a_choice_answers_with_its_number() {
        let pick = Pick {
            title: "Theme".into(),
            choices: vec!["stockpot".into(), "mocha".into(), "paper".into()],
            at: 1,
            tag: "theme",
        };
        let mut sheet = Sheet::Pick(Picker::new(pick));
        assert!(drawn(&mut sheet, 60, 20).contains("● mocha"));
        press(&mut sheet, KeyCode::Down);
        assert_eq!(press(&mut sheet, KeyCode::Enter), Done::Reply(Reply::Picked("theme", 2)));
        assert_eq!(press(&mut sheet, KeyCode::Esc), Done::Reply(Reply::No("theme")));
    }

    #[test]
    fn a_field_answers_with_what_was_typed() {
        let prompt = Prompt {
            title: "Name".into(),
            help: "What to call it.".into(),
            value: "pot".into(),
            secret: false,
            tag: "name",
        };
        let mut sheet = Sheet::Prompt(Prompter::new(prompt));
        type_in(&mut sheet, "s");
        sheet.paste(" and\npans");
        let text = drawn(&mut sheet, 60, 20);
        assert!(text.contains("› pots and pans") && text.contains("What to call it."), "{text}");
        let done = press(&mut sheet, KeyCode::Enter);
        assert_eq!(done, Done::Reply(Reply::Text("name", "pots and pans".into())));
        assert_eq!(press(&mut sheet, KeyCode::Esc), Done::Reply(Reply::No("name")));
    }

    #[test]
    fn the_palette_narrows_as_one_types() {
        let entry = |group: &str, name: &str, about: &str| Entry {
            group: group.into(),
            name: name.into(),
            about: about.into(),
        };
        let mut sheet = Sheet::Palette(Palette::new(vec![
            entry("Go to", "Software", "updates and disk space"),
            entry("Go to", "Backups", "freeze and thaw"),
            entry("Run", "restock --plan", "what an update would do"),
            entry("Screen", "Next theme", "change the colours"),
        ]));
        assert_eq!(press(&mut sheet, KeyCode::Enter), Done::Command(0));
        type_in(&mut sheet, "upd");
        let text = drawn(&mut sheet, 90, 24);
        assert!(text.contains("Software") && text.contains("restock --plan"), "{text}");
        assert!(!text.contains("Backups") && !text.contains("Next theme"), "{text}");
        type_in(&mut sheet, " plan");
        assert_eq!(press(&mut sheet, KeyCode::Enter), Done::Command(2));
        type_in(&mut sheet, "zzz");
        assert!(drawn(&mut sheet, 90, 24).contains("nothing by that name"));
        assert_eq!(press(&mut sheet, KeyCode::Enter), Done::Stay);
        assert_eq!(press(&mut sheet, KeyCode::Esc), Done::Close);
    }

    #[test]
    fn a_name_beats_a_mention() {
        let entry = |name: &str, about: &str| Entry {
            group: "Run".into(),
            name: name.into(),
            about: about.into(),
        };
        let mut palette = Palette::new(vec![
            entry("status", "says whether a backup is due"),
            entry("freeze", "make a backup"),
            entry("backup now", "the same, with last time's choices"),
        ]);
        for c in "backup".chars() {
            palette.key(KeyEvent::new(KeyCode::Char(c), KeyModifiers::NONE));
        }
        assert_eq!(palette.hits, [2, 0, 1]);
    }

    #[test]
    fn the_start_of_a_command_word_beats_its_middle() {
        let entry = |name: &str, about: &str| Entry {
            group: "Run".into(),
            name: name.into(),
            about: about.into(),
        };
        let mut palette = Palette::new(vec![
            entry("Time", "stockpot garlic status with interest"),
            entry("Update everything", "stockpot restock"),
            entry("Restore", "stockpot thaw"),
        ]);
        for c in "rest".chars() {
            palette.key(KeyEvent::new(KeyCode::Char(c), KeyModifiers::NONE));
        }
        assert_eq!(palette.hits, [2, 1, 0]);
    }

    #[test]
    fn text_closes_on_any_way_out() {
        let lines = key_table("Everywhere", &[("q".into(), "quit".into())]);
        let mut sheet = Sheet::Text(TextSheet::new("Keys", lines));
        let text = drawn(&mut sheet, 60, 20);
        assert!(text.contains("EVERYWHERE") && text.contains("q  quit"), "{text}");
        assert_eq!(press(&mut sheet, KeyCode::Down), Done::Stay);
        assert_eq!(press(&mut sheet, KeyCode::Char('?')), Done::Close);
        assert_eq!(press(&mut sheet, KeyCode::Esc), Done::Close);
    }
}
