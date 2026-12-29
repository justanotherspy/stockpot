//! The Queue page: the drops the server on this machine still holds, newest
//! first, and one of them opened to read.

use ratatui::{
    Frame,
    crossterm::event::{KeyCode, KeyEvent},
    layout::Rect,
    style::Style,
    text::{Line, Span},
    widgets::Paragraph,
};

use super::{
    super::time::{
        quiet,
        shapes::{count, spread},
        watch::Watch,
    },
    seen::{Endpoint, PACE, Queued, Seen, Source, look},
    setup,
};
use crate::{
    theme,
    ui::{
        kit::{
            draw::{self, Row, empty, faint, heading, inset, muted, toned, top, waiting},
            pager::Pager,
            rows::Rows,
            text::{ago, cells, clip, fold},
        },
        view::{Act, Ask, Cx, Hint, Reply, Risk, Tone, View, hint},
    },
};

/// The question before the dead ones are queued again, and the command
/// after it.
const RETRY: &str = "drops.queue.retry";
/// How wide the senders' names are in the list.
const NAMES: usize = 16;
/// The lines a full page needs beside its rows: the head, the gaps and the
/// words under the list. A pane taller than that has a line of air to spare.
const AIR: usize = 8;

/// `1 try`, `3 tries`.
fn tries(tries: u32) -> String {
    if tries == 1 { "1 try".to_owned() } else { format!("{tries} tries") }
}

/// `once`, `twice`, `5 times`.
fn times(times: u32) -> String {
    match times {
        1 => "once".to_owned(),
        2 => "twice".to_owned(),
        times => format!("{times} times"),
    }
}

/// How long ago a drop came in.
fn came(drop: &Queued, now: u64) -> String {
    drop.age(now).map_or_else(|| "some time ago".to_owned(), |age| format!("{} ago", ago(age)))
}

/// How many wait and how many were given up on, in a few words.
fn sum(seen: &Seen) -> String {
    let waiting = match seen.waiting() {
        0 => "nothing waits".to_owned(),
        1 => "1 waits".to_owned(),
        waiting => format!("{waiting} wait"),
    };
    match seen.dead() {
        0 => waiting,
        dead => format!("{waiting} · {dead} given up on"),
    }
}

/// One drop as a row: who, how it begins, and how it stands.
fn row(drop: &Queued, picked: bool, now: u64, width: usize) -> Line<'static> {
    let came = came(drop, now);
    let (mark, right) = if drop.dead {
        (toned(draw::mark(Tone::Bad), Tone::Bad), toned(format!("given up · {came}"), Tone::Bad))
    } else {
        let right = if drop.tries > 0 { format!("{} · {came}", tries(drop.tries)) } else { came };
        (Span::styled("●", Style::new().fg(theme::wait())), muted(right))
    };
    // The kit's row lets a long detail run up against what is at the right
    // edge, so the opening is cut two cells short of it here.
    let taken = 3_usize.saturating_add(cells(right.content.as_ref())).saturating_add(2 + NAMES + 2);
    let opening = clip(drop.opening(), width.saturating_sub(taken.saturating_add(2)));
    Row { mark, name: drop.who(), detail: &opening, right, picked, name_width: NAMES }.line(width)
}

/// A drop is tried within seconds of coming in. One that a running server has
/// left untried for longer than this is not going anywhere by itself.
const STUCK_AFTER: u64 = 60;

/// How long `drop` has waited without one try while the server answers, when
/// that is long enough to say so.
fn stuck(drop: &Queued, seen: &Seen, now: u64) -> Option<u64> {
    let waits = !drop.dead && drop.tries == 0 && seen.answering == Some(true);
    drop.age(now).filter(|age| waits && *age > STUCK_AFTER)
}

/// What there is to say under the list about the drop the cursor is on.
fn foot(seen: &Seen, at: usize, now: u64, endpoint: &Endpoint) -> Vec<String> {
    let mut words = Vec::new();
    if let Some(drop) = seen.drops.get(at) {
        words.push(if drop.dead {
            let which = if seen.dead() == 1 { "it" } else { "every drop given up on" };
            format!("Given up on after {}. Press a to queue {which} again.", tries(drop.tries))
        } else if let Some(left) = drop.held_for(now) {
            format!("Tried {}. The next try is in {}.", times(drop.tries), ago(left))
        } else if seen.answering == Some(false) {
            format!(
                "Waits for the server: nothing answers on {}. stockpot serve starts it.",
                endpoint.host()
            )
        } else if let Some(age) = stuck(drop, seen, now) {
            format!(
                "Untried after {}: the server on {} most likely runs without SLACK_BOT_TOKEN and \
                 SLACK_CHANNEL_ID, and then it keeps every drop and passes none on.",
                ago(age),
                endpoint.host()
            )
        } else {
            "Waits for its turn to go on to Slack.".to_owned()
        });
    }
    if seen.unreadable > 0 {
        let (is, it) = if seen.unreadable == 1 { ("is", "it") } else { ("are", "them") };
        words.push(format!(
            "Also in the queue: {} that {is} not a drop. Nothing here touches {it}.",
            count(seen.unreadable, "file")
        ));
    }
    words
}

/// Why there is no queue to show when a dead drop is set up all the same.
fn elsewhere(seen: &Seen, endpoint: &Endpoint) -> String {
    let host = endpoint.host();
    if seen.answering == Some(true) {
        format!(
            "A server answers on {host}, but its folder is not where this screen looks, so its \
             queue cannot be read here. stockpot drop queue --data-dir DIR lists it."
        )
    } else {
        format!(
            "Drops sent from here go to {host}. That server keeps its own queue: this machine \
             only sends."
        )
    }
}

/// Puts what `drop` says on the clipboard, and says so.
fn copied(drop: &Queued) -> Act {
    Act::Many(vec![Act::Copy(drop.text()), Act::Say("Copied the message".to_owned(), Tone::Good)])
}

/// What waits on this machine.
pub(super) struct QueuePage {
    source: Source,
    watch: Watch<Seen>,
    rows: Rows,
    /// Where the list was last drawn, for the mouse.
    list: Rect,
}

impl QueuePage {
    /// The page over `source`.
    pub(super) fn new(source: Source) -> Self {
        let from = source.clone();
        Self {
            source,
            watch: Watch::new(PACE, move || look(&from)),
            rows: Rows::default(),
            list: Rect::default(),
        }
    }

    /// The page over a look already taken, for tests.
    #[cfg(test)]
    fn looked(source: Source) -> Self {
        let from = source.clone();
        Self { watch: Watch::looked(PACE, move || look(&from)), ..Self::new(source) }
    }

    /// What was seen, once a dead drop is set up at all.
    fn set_up(&self) -> Option<&Seen> {
        self.watch.get().filter(|seen| seen.set_up(&self.source.endpoint))
    }

    /// The drop the cursor is on.
    fn picked(&self) -> Option<&Queued> {
        self.set_up().and_then(|seen| seen.drops.get(self.rows.at))
    }

    /// Opens the drop the cursor is on.
    fn open(&self) -> Act {
        let now = (self.source.now)();
        let (Some(seen), Some(drop)) = (self.set_up(), self.picked()) else { return Act::Pass };
        Act::Push(Box::new(Letter::new(drop.clone(), stuck(drop, seen, now).is_some(), now)))
    }

    /// The question before every drop given up on is queued again.
    fn retry(&self) -> Act {
        let Some(seen) = self.set_up() else { return Act::Pass };
        let dead = seen.dead();
        if dead == 0 {
            let none = "No drop was given up on, so there is nothing to queue again";
            return Act::Say(none.to_owned(), Tone::Plain);
        }
        // Each line is short enough for the sheet that asks: see `ASK_WIDTH`.
        let goes = if dead == 1 { "goes" } else { "go" };
        let next = if seen.answering == Some(true) {
            "The server is running and takes it from there."
        } else {
            "The server passes them on when it next runs."
        };
        Act::Ask(Ask {
            title: format!("Queue {} again?", count(dead, "drop")),
            lines: vec![
                format!("{} given up on {goes} back in the queue, untried.", count(dead, "drop")),
                next.to_owned(),
                "Runs: stockpot drop retry".to_owned(),
            ],
            risk: Risk::Changes,
            yes: "Queue again".to_owned(),
            word: None,
            tag: RETRY,
        })
    }
}

impl View for QueuePage {
    fn title(&self) -> String {
        "Queue".to_owned()
    }

    fn hints(&self, _cx: &Cx<'_>) -> Vec<Hint> {
        let Some(seen) = self.watch.get() else { return Vec::new() };
        if !seen.set_up(&self.source.endpoint) {
            return vec![hint("enter", "open the server's page")];
        }
        if seen.drops.is_empty() {
            return Vec::new();
        }
        let mut hints = vec![hint("↑↓", "move"), hint("enter", "read it"), hint("y", "copy it")];
        if seen.dead() > 0 {
            hints.push(hint("a", "queue the dead again"));
        }
        hints
    }

    fn draw(&mut self, f: &mut Frame<'_>, area: Rect, cx: &Cx<'_>) {
        self.watch.drawn();
        self.list = Rect::default();
        let Some(seen) = self.watch.get() else {
            waiting(f, area, "Looking in the queue", cx.clock);
            return;
        };
        let endpoint = &self.source.endpoint;
        if !seen.set_up(endpoint) {
            setup::draw(f, area, &self.source);
            return;
        }
        let now = (self.source.now)();
        let area = inset(area, 1);
        let width = usize::from(area.width);
        // A pane with room to spare starts one line down, as the Time pages do.
        let roomy = usize::from(area.height) > seen.drops.len().saturating_add(AIR);
        let (_, area) = top(area, u16::from(roomy));

        let (head, body) = top(area, 2);
        let mut title = vec![Span::raw(" ")];
        title.extend(heading("the queue").spans);
        if seen.served {
            title.push(muted(format!("  {}", sum(seen))));
        }
        let (door, tone) = seen.door(endpoint);
        let door = vec![toned(door, tone), Span::raw(" ")];
        f.render_widget(Paragraph::new(spread(title, door, width)), head);

        if !seen.served {
            empty(f, body, "The queue is not on this machine", &elsewhere(seen, endpoint));
            return;
        }
        if seen.drops.is_empty() {
            let mut why = "Every drop this server took in has gone on to Slack. A new one shows \
                           up here while it waits."
                .to_owned();
            if seen.answering == Some(false) {
                why.push_str(" The server is not running now: stockpot serve starts it.");
            }
            empty(f, body, "Nothing waits", &why);
            return;
        }

        self.rows.fit(seen.drops.len());
        let words = usize::from(body.width).saturating_sub(4);
        let foot_lines: Vec<Line<'static>> = foot(seen, self.rows.at, now, endpoint)
            .iter()
            .flat_map(|words_of| fold(words_of, words))
            .map(|row| Line::from(vec![Span::raw("  "), muted(clip(&row, words))]))
            .collect();
        let spare =
            usize::from(body.height).saturating_sub(seen.drops.len().min(3).saturating_add(1));
        let foot_height = foot_lines.len().min(spare).min(4);
        // The words go right under the list, not at the far end of the pane.
        let kept = if foot_height > 0 { foot_height.saturating_add(1) } else { 0 };
        let room = usize::from(body.height).saturating_sub(kept).min(seen.drops.len());
        let (list, under) = top(body, u16::try_from(room).unwrap_or(0));
        let window = self.rows.window(usize::from(list.height));
        let at = self.rows.at;
        let lines: Vec<Line<'static>> = seen
            .drops
            .iter()
            .enumerate()
            .skip(window.start)
            .take(window.len())
            .map(|(index, drop)| row(drop, index == at, now, width))
            .collect();
        self.list = Rect { height: u16::try_from(lines.len()).unwrap_or(0), ..list };
        f.render_widget(Paragraph::new(lines), list);
        let (_, under) = top(under, 1);
        let (under, _) = top(under, u16::try_from(foot_height).unwrap_or(0));
        f.render_widget(Paragraph::new(foot_lines), under);
    }

    fn key(&mut self, key: KeyEvent, _cx: &Cx<'_>) -> Act {
        let Some(seen) = self.watch.get() else { return Act::Pass };
        if !seen.set_up(&self.source.endpoint) {
            return if key.code == KeyCode::Enter { setup::open_serve() } else { Act::Pass };
        }
        if seen.drops.is_empty() {
            return Act::Pass;
        }
        self.rows.fit(seen.drops.len());
        if self.rows.key(key) {
            return Act::Redraw;
        }
        match key.code {
            KeyCode::Enter => self.open(),
            KeyCode::Char('a') => self.retry(),
            KeyCode::Char('y') => self.picked().map_or(Act::Pass, copied),
            _ => Act::Pass,
        }
    }

    fn tick(&mut self, _cx: &Cx<'_>) -> Act {
        if self.watch.tick() { Act::Redraw } else { Act::None }
    }

    fn reply(&mut self, reply: &Reply, _cx: &Cx<'_>) -> Act {
        match reply {
            Reply::Yes(RETRY) => {
                Act::Run(quiet("Queue the drops given up on again", &["drop", "retry"], RETRY))
            }
            Reply::Ran(RETRY, _) => {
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
        let Some(line) = y.checked_sub(self.list.y).filter(|line| *line < self.list.height) else {
            return Act::None;
        };
        let before = self.rows.at;
        if !self.rows.click(usize::from(line)) {
            return Act::None;
        }
        if self.rows.at == before { self.open() } else { Act::Redraw }
    }

    fn busy(&self) -> bool {
        self.watch.in_sight() && self.watch.get().is_none()
    }

    fn badge(&self, cx: &Cx<'_>) -> Option<(String, Tone)> {
        // Until this page has looked, the screen's own look will do.
        let (waiting, dead) =
            self.watch.get().map_or((cx.snapshot.drops.queued, cx.snapshot.drops.dead), |seen| {
                (seen.waiting(), seen.dead())
            });
        if dead > 0 {
            Some((dead.to_string(), Tone::Bad))
        } else {
            (waiting > 0).then(|| (waiting.to_string(), Tone::Plain))
        }
    }

    fn commands(&self) -> Vec<(String, String)> {
        vec![(
            "Queue the dead drops again".to_owned(),
            "put every drop given up on back in the queue".to_owned(),
        )]
    }

    fn command(&mut self, _index: usize, _cx: &Cx<'_>) -> Act {
        match self.retry() {
            Act::Pass if self.watch.get().is_none() => Act::Say(
                "Still looking in the queue: ask again in a moment".to_owned(),
                Tone::Plain,
            ),
            Act::Pass => Act::Say("There is no queue on this machine yet".to_owned(), Tone::Plain),
            act => act,
        }
    }
}

/// The lines of one drop opened to read: what is known about it, then what
/// it says.
fn letter(drop: &Queued, seen_stuck: bool, now: u64, width: usize) -> Vec<Line<'static>> {
    const NAMES: usize = 5;
    let when = drop.at.and_then(|at| jiff::Timestamp::from_second(at).ok()).map_or_else(
        || drop.stamp.clone(),
        |at| format!("{}, {}", at.strftime("%-d %b %Y %H:%M UTC"), came(drop, now)),
    );
    let state = if drop.dead {
        toned(format!("given up on after {}", tries(drop.tries)), Tone::Bad)
    } else {
        draw::plain(match (drop.tries, drop.held_for(now)) {
            (0, _) if seen_stuck => "waits, untried: the server passes nothing on".to_owned(),
            (0, _) => "waits to go on to Slack".to_owned(),
            (tried, Some(left)) => {
                format!("waits · tried {} · next try in {}", times(tried), ago(left))
            }
            (tried, None) => format!("waits · tried {}", times(tried)),
        })
    };
    let mut lines = vec![
        draw::fact("From", drop.who().to_owned(), NAMES),
        draw::fact("When", when, NAMES),
        Line::from(vec![muted(format!("{:<NAMES$}  ", "State")), state]),
        draw::fact("Id", drop.id.clone(), NAMES),
        Line::default(),
    ];
    // A line that fits stays as it was written; a longer one breaks at its
    // spaces, not wherever the pane happens to end.
    let width = width.max(20);
    lines.extend(
        drop.message
            .iter()
            .flat_map(
                |line| if cells(line) <= width { vec![line.clone()] } else { fold(line, width) },
            )
            .map(|row| Line::from(draw::plain(row))),
    );
    lines.push(Line::default());
    let note = "A drop carries no return address: it is answered where it lands, in the Slack \
                channel. stockpot drop cannot take one drop off the queue yet, so nothing here \
                marks it handled.";
    lines.extend(fold(note, width).into_iter().map(|row| Line::from(faint(row))));
    lines
}

/// One drop, opened to read.
pub(super) struct Letter {
    drop: Queued,
    /// Whether a running server has left it untried for too long.
    stuck: bool,
    /// When it was opened, in Unix seconds.
    now: u64,
    pager: Pager,
    /// The width its lines were last folded to.
    width: u16,
}

impl Letter {
    /// The width a letter is folded to before it was ever drawn.
    const WIDTH: u16 = 80;

    /// The page for `drop`, as of `now` (Unix seconds).
    pub(super) fn new(drop: Queued, stuck: bool, now: u64) -> Self {
        let pager = Pager::new(letter(&drop, stuck, now, usize::from(Self::WIDTH)));
        Self { drop, stuck, now, pager, width: Self::WIDTH }
    }
}

impl View for Letter {
    fn title(&self) -> String {
        format!("From {}", clip(self.drop.who(), 24))
    }

    fn hints(&self, _cx: &Cx<'_>) -> Vec<Hint> {
        let mut hints = self.pager.hints();
        if !self.pager.typing() {
            hints.push(hint("y", "copy the message"));
        }
        hints
    }

    fn draw(&mut self, f: &mut Frame<'_>, area: Rect, _cx: &Cx<'_>) {
        let (_, area) = top(inset(area, 2), 1);
        if area.width != self.width {
            self.width = area.width;
            self.pager.set(letter(&self.drop, self.stuck, self.now, usize::from(area.width)));
        }
        self.pager.draw(f, area);
    }

    fn key(&mut self, key: KeyEvent, _cx: &Cx<'_>) -> Act {
        if self.pager.key(key) {
            return Act::Redraw;
        }
        match key.code {
            KeyCode::Char('y') => copied(&self.drop),
            _ => Act::Pass,
        }
    }

    fn typing(&self) -> bool {
        self.pager.typing()
    }

    fn paste(&mut self, text: &str) {
        self.pager.paste(text);
    }

    fn wheel(&mut self, down: bool) {
        self.pager.wheel(down);
    }
}

#[cfg(test)]
mod tests {
    use ratatui::{Terminal, backend::TestBackend, crossterm::event::KeyModifiers};

    use super::{
        super::{
            super::time::shapes::fits,
            seen::testing::{NOW, entry, serve, source},
        },
        *,
    };
    use crate::{snapshot::Snapshot, ui::tabs};

    fn drawn(page: &mut dyn View, width: u16, height: u16) -> String {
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

    fn press(page: &mut dyn View, code: KeyCode) -> Act {
        let snapshot = Snapshot::default();
        page.key(KeyEvent::new(code, KeyModifiers::NONE), &tabs::test_cx(&snapshot))
    }

    fn reply(page: &mut dyn View, reply: &Reply) -> Act {
        let snapshot = Snapshot::default();
        page.reply(reply, &tabs::test_cx(&snapshot))
    }

    /// A queue with two that wait and one given up on.
    /// The text a key put on the clipboard, once the page also said so.
    fn copy_of(act: Act) -> String {
        let Act::Many(acts) = act else { panic!("it copies and says so") };
        let [Act::Copy(text), Act::Say(said, Tone::Good)] = &acts[..] else {
            panic!("it copies and says so")
        };
        assert_eq!(said, "Copied the message");
        text.clone()
    }

    fn stocked() -> (tempfile::TempDir, Source) {
        let (dir, mut source) = source();
        source.answers = |_| true;
        let mut tried = entry("bbbb", 90, Some("Ada"), "The oven is still on");
        tried.attempts = 2;
        tried.not_before = NOW + 40;
        let mut dead = entry("cccc", 30, Some("Bob"), "Third time lucky");
        dead.attempts = 6;
        let first = entry("aaaa", 5, None, "Meet me by the walk-in\nBring the good knife");
        serve(&source, &[first, tried], &[dead]);
        (dir, source)
    }

    #[test]
    fn the_queue_lists_what_waits_newest_first_with_who_and_when() {
        let (_dir, source) = stocked();
        let mut page = QueuePage::looked(source);
        let text = drawn(&mut page, 100, 16);
        assert!(text.contains("THE QUEUE  2 wait · 1 given up on"), "{text}");
        assert!(text.contains("● the server answers on 127.0.0.1:8787"), "{text}");
        let rows: Vec<&str> = text.lines().filter(|line| line.contains(" ago")).collect();
        assert_eq!(rows.len(), 3, "{text}");
        assert!(rows[0].starts_with(" ▌● anonymous         Meet me by the walk-in"), "{}", rows[0]);
        assert!(rows[0].ends_with("5 min ago"), "{}", rows[0]);
        assert!(rows[1].starts_with("  ✗ Bob               Third time lucky"), "{}", rows[1]);
        assert!(rows[1].ends_with("given up · 30 min ago"), "{}", rows[1]);
        assert!(rows[2].starts_with("  ● Ada               The oven is still on"), "{}", rows[2]);
        assert!(rows[2].ends_with("2 tries · 1 h ago"), "{}", rows[2]);
        // The words about the drop under the cursor sit right under the list.
        let lines: Vec<&str> = text.lines().collect();
        let last = lines.iter().rposition(|line| line.contains(" ago")).unwrap();
        assert_eq!(lines[last + 1], "", "{text}");
        assert!(
            lines[last + 2].starts_with("   Untried after 5 min: the server on 127.0.0.1:8787")
        );
        let words = text.split_whitespace().collect::<Vec<_>>().join(" ");
        assert!(words.contains("runs without SLACK_BOT_TOKEN and SLACK_CHANNEL_ID"), "{text}");

        press(&mut page, KeyCode::Down);
        let text = drawn(&mut page, 100, 16);
        assert!(text.contains("Given up on after 6 tries. Press a to queue it again."), "{text}");
        press(&mut page, KeyCode::Down);
        let text = drawn(&mut page, 100, 16);
        assert!(text.contains("Tried twice. The next try is in 40 s."), "{text}");
    }

    #[test]
    fn enter_opens_a_drop_to_read_and_y_copies_it() {
        let snapshot = Snapshot::default();
        let cx = tabs::test_cx(&snapshot);
        let (_dir, source) = stocked();
        let mut page = QueuePage::looked(source);
        let text = copy_of(press(&mut page, KeyCode::Char('y')));
        assert_eq!(text, "Meet me by the walk-in\nBring the good knife");
        let Act::Push(mut letter) = press(&mut page, KeyCode::Enter) else { panic!("it opens") };
        assert_eq!(letter.title(), "From anonymous");
        let text = drawn(letter.as_mut(), 90, 16);
        assert!(text.contains("From   anonymous"), "{text}");
        assert!(text.contains("When   25 May 2026 14:55 UTC, 5 min ago"), "{text}");
        assert!(text.contains("State  waits, untried: the server passes nothing on"), "{text}");
        assert!(text.contains("Id     aaaa"), "{text}");
        assert!(text.contains("Meet me by the walk-in\n  Bring the good knife"), "{text}");
        assert!(text.contains("A drop carries no return address"), "{text}");
        let text = copy_of(press(letter.as_mut(), KeyCode::Char('y')));
        assert!(text.ends_with("Bring the good knife"));
        // The pager's keys are its own; the rest goes back to the screen.
        assert!(matches!(press(letter.as_mut(), KeyCode::Down), Act::Redraw));
        assert!(matches!(press(letter.as_mut(), KeyCode::Esc), Act::Pass));
        assert!(matches!(press(letter.as_mut(), KeyCode::Char('/')), Act::Redraw));
        assert!(letter.typing());
        assert_eq!(letter.hints(&cx).len(), 2);
    }

    #[test]
    fn a_fresh_drop_waits_its_turn_and_one_a_dark_server_holds_waits_for_it() {
        let (_dir, mut source) = source();
        source.answers = |_| true;
        serve(&source, &[entry("aaaa", 1, None, "Just in"), entry("bbbb", 2, None, "Older")], &[]);
        let mut page = QueuePage::looked(source.clone());
        let text = drawn(&mut page, 100, 16);
        assert!(text.contains("Waits for its turn to go on to Slack."), "{text}");
        let Act::Push(mut letter) = press(&mut page, KeyCode::Enter) else { panic!("it opens") };
        assert!(drawn(letter.as_mut(), 90, 16).contains("State  waits to go on to Slack"));
        // A minute on with no try, it is not going anywhere by itself.
        press(&mut page, KeyCode::Down);
        assert!(drawn(&mut page, 100, 16).contains("Untried after 2 min"));

        source.answers = |_| false;
        let mut page = QueuePage::looked(source);
        let text = drawn(&mut page, 100, 16);
        assert!(
            text.contains("Waits for the server: nothing answers on 127.0.0.1:8787."),
            "{text}"
        );
        assert!(text.contains("stockpot serve starts it."), "{text}");
    }

    #[test]
    fn a_long_opening_stops_short_of_what_is_at_the_right_edge() {
        let (_dir, source) = source();
        let long = "simmer gently ".repeat(30);
        serve(&source, &[entry("aaaa", 3, Some("Ada"), &long)], &[]);
        let mut page = QueuePage::looked(source);
        for width in [60, 80, 100, 140] {
            let text = drawn(&mut page, width, 12);
            let row = text.lines().find(|line| line.contains("▌● Ada")).unwrap();
            assert!(row.ends_with("…  3 min ago"), "{width}: {row:?}");
            assert_eq!(cells(row), usize::from(width) - 3, "{width}: {row:?}");
        }
    }

    #[test]
    fn a_long_line_in_a_drop_breaks_at_its_spaces_and_a_short_one_is_left_alone() {
        let (_dir, source) = source();
        let long = "simmer gently ".repeat(30);
        let message = format!("  indented    as written\n{long}");
        serve(&source, &[entry("aaaa", 1, Some("Ada"), &message)], &[]);
        let seen = look(&source);
        let mut letter = Letter::new(seen.drops[0].clone(), false, NOW);
        for width in [44, 61, 100] {
            let text = drawn(&mut letter, width, 40);
            assert!(text.contains("\n    indented    as written\n"), "{width}\n{text}");
            let body: Vec<&str> = text.lines().filter(|line| line.contains("simmer")).collect();
            assert!(body.len() > 2, "{width}\n{text}");
            for line in body {
                let whole =
                    line.split_whitespace().all(|word| word == "simmer" || word == "gently");
                assert!(whole, "a word was cut at {width}: {line:?}");
            }
            for line in text.lines().filter(|line| line.contains("return address")) {
                assert!(line.len() <= usize::from(width), "{line:?}");
            }
            assert!(text.contains("nothing here"), "{text}");
        }
    }

    #[test]
    fn a_drop_that_was_tried_or_given_up_on_says_so_when_opened() {
        let (_dir, source) = stocked();
        let seen = look(&source);
        let [_, dead, held] = seen.drops.as_slice() else { panic!("three drops") };
        let text = |drop: &Queued| {
            let mut page = Letter::new(drop.clone(), false, NOW);
            drawn(&mut page, 90, 14)
        };
        assert!(text(dead).contains("State  given up on after 6 tries"), "{}", text(dead));
        assert!(text(held).contains("State  waits · tried twice · next try in 40 s"));
        assert!(text(held).contains("When   25 May 2026 13:30 UTC, 1 h ago"), "{}", text(held));
        assert_eq!(Letter::new(held.clone(), false, NOW).title(), "From Ada");
        assert_eq!(
            (tries(1), tries(0), times(1), times(3)),
            ("1 try".to_owned(), "0 tries".to_owned(), "once".to_owned(), "3 times".to_owned())
        );
    }

    #[test]
    fn queueing_the_dead_again_asks_first_and_then_runs_the_real_command() {
        let (_dir, source) = stocked();
        let mut page = QueuePage::looked(source.clone());
        let Act::Ask(ask) = press(&mut page, KeyCode::Char('a')) else { panic!("it asks") };
        assert_eq!(ask.title, "Queue 1 drop again?");
        assert_eq!(ask.risk, Risk::Changes);
        assert_eq!(ask.lines[0], "1 drop given up on goes back in the queue, untried.");
        assert!(fits(&ask.lines), "{:?}", ask.lines);
        assert_eq!(ask.lines.last().unwrap(), "Runs: stockpot drop retry");
        // A no runs nothing.
        assert!(matches!(reply(&mut page, &Reply::No(ask.tag)), Act::None));
        let Act::Run(run) = reply(&mut page, &Reply::Yes(ask.tag)) else { panic!("it runs") };
        assert_eq!(run.args, ["drop", "retry"]);
        assert!(run.quiet && run.program.is_none());

        // What the command does, in this test's own folder: then the page reads again.
        let revived =
            serve::dropbox::queue::Queue::at(source.data_dir.as_deref().unwrap()).revive();
        assert_eq!(revived, (1, 0));
        assert!(matches!(reply(&mut page, &Reply::Ran(RETRY, Some(0))), Act::Redraw));
        let snapshot = Snapshot::default();
        while !matches!(page.tick(&tabs::test_cx(&snapshot)), Act::Redraw) {
            std::thread::yield_now();
        }
        let text = drawn(&mut page, 100, 16);
        assert!(text.contains("THE QUEUE  3 wait"), "{text}");
        assert!(!text.contains("given up"), "{text}");
        assert!(matches!(press(&mut page, KeyCode::Char('a')), Act::Say(_, Tone::Plain)));
        assert_eq!(page.hints(&tabs::test_cx(&snapshot)).len(), 3);
    }

    #[test]
    fn the_badge_counts_the_dead_first_and_borrows_the_screens_look_until_its_own() {
        let mut snapshot = Snapshot::default();
        snapshot.drops.queued = 4;
        let (_dir, source) = stocked();
        let before = QueuePage::new(source.clone());
        assert_eq!(before.badge(&tabs::test_cx(&snapshot)), Some(("4".to_owned(), Tone::Plain)));
        snapshot.drops.dead = 2;
        assert_eq!(before.badge(&tabs::test_cx(&snapshot)), Some(("2".to_owned(), Tone::Bad)));
        let page = QueuePage::looked(source);
        assert_eq!(page.badge(&tabs::test_cx(&snapshot)), Some(("1".to_owned(), Tone::Bad)));
        let (_dir, empty) = super::super::seen::testing::source();
        let snapshot = Snapshot::default();
        assert_eq!(QueuePage::looked(empty).badge(&tabs::test_cx(&snapshot)), None);
    }

    #[test]
    fn with_no_dead_drop_set_up_the_page_says_so_and_opens_the_servers_page() {
        let snapshot = Snapshot::default();
        let cx = tabs::test_cx(&snapshot);
        let (_dir, source) = source();
        let mut page = QueuePage::looked(source);
        let text = drawn(&mut page, 100, 24);
        assert!(text.contains("NO DEAD DROP HERE YET"), "{text}");
        assert!(text.contains("2  The server"), "{text}");
        assert_eq!(page.hints(&cx).len(), 1);
        assert!(matches!(press(&mut page, KeyCode::Char('a')), Act::Pass));
        assert!(matches!(press(&mut page, KeyCode::Enter), Act::Push(_)));
        let Act::Say(why, Tone::Plain) = page.command(0, &cx) else { panic!("it says why not") };
        assert_eq!(why, "There is no queue on this machine yet");
        // Before the page has looked it does not claim to know that.
        let (_dir, unread) = super::super::seen::testing::source();
        let Act::Say(why, _) = QueuePage::new(unread).command(0, &cx) else { panic!("it says") };
        assert_eq!(why, "Still looking in the queue: ask again in a moment");
    }

    #[test]
    fn an_empty_queue_and_a_queue_kept_elsewhere_each_get_their_own_words() {
        let (_dir, source) = source();
        serve(&source, &[], &[]);
        let mut page = QueuePage::looked(source);
        let text = drawn(&mut page, 100, 20);
        assert!(text.contains("THE QUEUE  nothing waits"), "{text}");
        assert!(text.contains("○ nothing answers on 127.0.0.1:8787"), "{text}");
        assert!(text.contains("Nothing waits"), "{text}");
        assert!(text.contains("stockpot serve starts it."), "{text}");
        assert!(matches!(press(&mut page, KeyCode::Enter), Act::Pass));

        // Another machine takes the drops: nothing here to list, nobody knocked on.
        let (_other, mut away) = super::super::seen::testing::source();
        away.endpoint = Endpoint::from(Some("https://ada:hunter2@drops.example.com/drop?k=abc"));
        away.answers = |_| panic!("another machine is never knocked on");
        let mut page = QueuePage::looked(away);
        let text = drawn(&mut page, 100, 20);
        assert!(text.contains("drops go to drops.example.com"), "{text}");
        assert!(text.contains("The queue is not on this machine"), "{text}");
        for secret in ["hunter2", "ada", "abc", "https://"] {
            assert!(!text.contains(secret), "{secret} is on the screen\n{text}");
        }

        // A server answers, but keeps its folder somewhere this screen does not look.
        let (_third, mut moved) = super::super::seen::testing::source();
        moved.answers = |_| true;
        let mut page = QueuePage::looked(moved);
        let text = drawn(&mut page, 100, 20);
        let words = text.split_whitespace().collect::<Vec<_>>().join(" ");
        assert!(words.contains("● the server answers on 127.0.0.1:8787"), "{text}");
        assert!(words.contains("stockpot drop queue --data-dir DIR lists it."), "{text}");
    }

    #[test]
    fn what_a_sender_wrote_reaches_the_screen_as_plain_text() {
        let (_dir, source) = source();
        let evil = entry("aaaa", 1, Some("Mal\u{1b}[31mlory"), "one\u{1b}[2J\u{7}\ntwo\u{9b}31m");
        serve(&source, &[evil], &[]);
        let mut page = QueuePage::looked(source);
        let Act::Push(mut letter) = press(&mut page, KeyCode::Enter) else { panic!("it opens") };
        for text in [drawn(&mut page, 100, 14), drawn(letter.as_mut(), 100, 14)] {
            assert!(text.contains("Mal[31mlory"), "{text}");
            assert!(!text.chars().any(|c| c.is_control() && c != '\n'), "{text:?}");
        }
        let text = copy_of(press(&mut page, KeyCode::Char('y')));
        assert_eq!(text, "one[2J\ntwo31m");
    }

    #[test]
    fn keys_pass_rows_click_and_it_draws_at_any_size() {
        let snapshot = Snapshot::default();
        let cx = tabs::test_cx(&snapshot);
        let (_dir, source) = stocked();
        let mut before = QueuePage::new(source.clone());
        let mut page = QueuePage::looked(source.clone());
        let seen = look(&source);
        let mut letter = Letter::new(seen.drops[0].clone(), false, NOW);
        for code in
            [KeyCode::Left, KeyCode::Right, KeyCode::Char('h'), KeyCode::Char('r'), KeyCode::Esc]
        {
            assert!(matches!(press(&mut page, code), Act::Pass), "{code:?}");
            assert!(matches!(press(&mut before, code), Act::Pass), "{code:?}");
        }
        assert!(matches!(press(&mut before, KeyCode::Enter), Act::Pass));
        for (width, height) in [(1, 1), (20, 3), (34, 4), (50, 6), (70, 12), (132, 40), (220, 60)] {
            drawn(&mut before, width, height);
            drawn(&mut page, width, height);
            drawn(&mut letter, width, height);
        }
        // In a pane too short for every row, the cursor stays in sight.
        press(&mut page, KeyCode::End);
        let text = drawn(&mut page, 80, 4);
        assert!(text.contains("▌● Ada"), "{text}");

        press(&mut page, KeyCode::Home);
        drawn(&mut page, 100, 16);
        let second = page.list.y + 1;
        assert!(matches!(page.click(10, second, &cx), Act::Redraw));
        assert_eq!(page.rows.at, 1);
        assert!(matches!(page.click(10, second, &cx), Act::Push(_)));
        assert!(matches!(page.click(10, 0, &cx), Act::None));
        assert!(matches!(page.click(10, page.list.y + 3, &cx), Act::None));
    }
}
