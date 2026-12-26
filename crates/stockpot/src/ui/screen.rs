//! How it looks. Drawing also notes what is where, for the mouse.

use devup::PlanState;
use garnish::setup::fuzzy;
use ratatui::{
    Frame,
    layout::{Constraint, Layout, Rect},
    style::{Color, Modifier, Style, Stylize as _},
    text::{Line, Span},
    widgets::{
        Block, BorderType, Clear, Padding, Paragraph, Scrollbar, ScrollbarOrientation,
        ScrollbarState,
    },
};

use super::{
    app::{App, Edit, Focus, Gallery, Hit, Next, Popup, Tone, Value},
    art,
    catalog::{ENTRIES, Entry, Field, How, Kind},
    facts,
    job::{Job, State},
    tools::{DROPS, GITHUB, HOME, LAPTOP, LINE, SETUP, TIME, TOOLS},
};
use crate::{
    board::{self, muted, strong},
    theme,
};

const SPINNER: [&str; 10] = ["⠋", "⠙", "⠹", "⠸", "⠼", "⠴", "⠦", "⠧", "⠇", "⠏"];
const LABEL: usize = 18;

pub fn draw(f: &mut Frame<'_>, app: &mut App) {
    app.hits.clear();
    let area = f.area();
    theme::enter(match app.popup {
        Some(Popup::Welcome { page }) => page % TOOLS.len(),
        _ => app.tab,
    });
    f.buffer_mut().set_style(area, Style::new().fg(theme::text()).bg(theme::back()));
    let [tabs, body, foot] =
        Layout::vertical([Constraint::Length(2), Constraint::Min(1), Constraint::Length(1)])
            .areas(area);
    draw_tabs(f, tabs, app);
    if app.tab == HOME {
        draw_home(f, body, app);
    } else if body.width >= 74 {
        let [menu, _, page] =
            Layout::horizontal([Constraint::Length(23), Constraint::Length(1), Constraint::Min(1)])
                .areas(body);
        draw_menu(f, menu, app);
        draw_page(f, page, app);
    } else if app.focus == Focus::Menu {
        // One pane at a time when there is no room for two.
        draw_menu(f, body, app);
    } else {
        draw_page(f, body, app);
    }
    draw_foot(f, foot, app);
    if app.popup.is_some() {
        // Everything behind it steps back.
        app.hits.clear();
        f.buffer_mut().set_style(
            area,
            Style::new().fg(theme::faint()).bg(theme::back()).remove_modifier(Modifier::all()),
        );
        draw_popup(f, area, app);
    }
    if let Some(since) = app.party {
        art::confetti(f.buffer_mut(), area, since.elapsed());
    }
}

/// The colour of a selected row's bar, breathing.
fn pulse(app: &App) -> Color {
    let wave = (app.clock().as_secs_f32() * 4.0).sin().mul_add(0.25, 0.25);
    theme::mix(theme::accent(), theme::text(), wave)
}

/// Text that runs from one colour into another.
fn blend(text: &str, from: Color, to: Color, whole: usize) -> Vec<Span<'static>> {
    let whole = whole.max(1) as f32;
    let one =
        |(at, c): (usize, char)| tinted(c.to_string(), theme::mix(from, to, at as f32 / whole));
    text.chars().enumerate().map(one).collect()
}

/// The top right of a card, for its creature, when there is room for one.
fn nook(inner: Rect) -> Option<Rect> {
    let fits = inner.width >= 68 && inner.height >= art::HEIGHT;
    fits.then(|| Rect {
        x: inner.right() - art::WIDTH,
        y: inner.y,
        width: art::WIDTH,
        height: art::HEIGHT,
    })
}

fn spinner(app: &App) -> &'static str {
    let at = app.born.elapsed().as_millis() / 80;
    usize::try_from(at).ok().and_then(|at| SPINNER.get(at % SPINNER.len())).copied().unwrap_or("·")
}

fn accent(text: impl Into<String>) -> Span<'static> {
    Span::styled(text.into(), Style::new().fg(theme::accent()).add_modifier(Modifier::BOLD))
}

/// Bold in a card's title, which would otherwise take the border's colour.
fn bright(text: impl Into<String>) -> Span<'static> {
    strong(text).fg(theme::text())
}

fn tinted(text: impl Into<String>, colour: Color) -> Span<'static> {
    Span::styled(text.into(), Style::new().fg(colour))
}

fn cells(n: usize) -> u16 {
    u16::try_from(n).unwrap_or(u16::MAX)
}

/// `area` from row `top` on, at most `height` high.
fn slice(area: Rect, top: usize, height: usize) -> Rect {
    let top = cells(top).min(area.height);
    Rect { y: area.y + top, height: cells(height).min(area.height - top), ..area }
}

/// A box, lit when the keys go to it.
fn card(title: Line<'static>, lit: bool) -> Block<'static> {
    Block::bordered()
        .border_type(BorderType::Rounded)
        .border_style(Style::new().fg(if lit { theme::accent() } else { theme::faint() }))
        .title(title)
        .padding(Padding::horizontal(1))
}

fn titled(text: &str) -> Line<'static> {
    Line::from(tinted(format!(" {text} "), theme::accent()))
}

/// A button.
fn button(text: &str, on: bool) -> Span<'static> {
    let style = if on {
        Style::new().fg(theme::back()).bg(theme::accent()).add_modifier(Modifier::BOLD)
    } else {
        Style::new().fg(theme::muted()).bg(theme::picked())
    };
    Span::styled(format!("  {text}  "), style)
}

/// Text cut to `width` cells, with a sign that it was.
fn cut(text: &str, width: usize) -> String {
    if Span::raw(text).width() <= width {
        return text.to_owned();
    }
    let mut kept = String::new();
    for c in text.chars() {
        if Span::raw(format!("{kept}{c}…")).width() > width {
            break;
        }
        kept.push(c);
    }
    if width == 0 { kept } else { kept + "…" }
}

/// Text broken at spaces into lines of `width` cells.
fn broken(text: &str, width: usize) -> Vec<String> {
    let mut lines: Vec<String> = Vec::new();
    for word in text.split_whitespace() {
        match lines.last_mut() {
            Some(line) if Span::raw(format!("{line} {word}")).width() <= width => {
                line.push(' ');
                line.push_str(word);
            }
            _ => lines.push(word.to_owned()),
        }
    }
    lines
}

fn draw_tabs(f: &mut Frame<'_>, area: Rect, app: &mut App) {
    let wide = area.width >= 96;
    let busy: Vec<usize> = app
        .jobs
        .iter()
        .filter(|(_, job)| job.state == State::Running)
        .filter_map(|(at, _)| ENTRIES.get(*at).map(|entry| entry.section))
        .collect();
    let alerts: Vec<usize> = app
        .suggestions()
        .iter()
        .filter(|next| next.mark == Tone::Bad)
        .filter_map(|next| ENTRIES.get(next.entry?).map(|entry| entry.section))
        .collect();
    let mut spans = vec![Span::raw(" ")];
    if area.width >= 60 {
        let time = app.clock().as_secs_f32();
        for (at, c) in "stockpot".chars().enumerate() {
            let colour = theme::band((at as f32).mul_add(0.3, -time));
            spans.push(tinted(c.to_string(), colour).bold());
        }
        spans.push(Span::raw("  "));
    }
    let mut x = area.x + cells(spans.iter().map(Span::width).sum());
    for (at, tool) in TOOLS.iter().enumerate() {
        let on = at == app.tab;
        let mark = if busy.contains(&at) {
            tinted(spinner(app), theme::wait())
        } else if alerts.contains(&at) {
            tinted("●", theme::bad())
        } else {
            Span::raw(" ")
        };
        let hue = theme::hue(at);
        let name = if wide || on { format!("{} ", tool.name) } else { String::new() };
        let label = if on {
            let pill = Style::new().fg(theme::back()).bg(hue).add_modifier(Modifier::BOLD);
            [Span::styled(format!(" {} ", at + 1), pill), Span::styled(name, pill)]
        } else {
            [tinted(format!(" {} ", at + 1), hue), muted(name)]
        };
        let width = cells(label.iter().map(Span::width).sum());
        app.hits.push((Rect { x, y: area.y, width, height: 1 }, Hit::Tab(at)));
        x = x.saturating_add(width + 1);
        spans.extend(label);
        spans.push(mark);
    }
    let room = usize::from(area.width).saturating_sub(spans.iter().map(Span::width).sum::<usize>());
    let home = std::env::var_os("HOME").map(std::path::PathBuf::from).unwrap_or_default();
    let dir = app
        .dir
        .strip_prefix(&home)
        .ok()
        .filter(|_| !home.as_os_str().is_empty())
        .map_or_else(|| app.dir.display().to_string(), |rest| format!("~/{}", rest.display()));
    if room > 12 {
        // The end of a path says more than its start.
        let skip = dir.chars().count().saturating_sub(room - 3);
        let mut dir: String = dir.chars().skip(skip).collect();
        if skip > 0 {
            dir = format!("…{}", dir.chars().skip(1).collect::<String>());
        }
        let gap = room.saturating_sub(Span::raw(dir.as_str()).width() + 1);
        spans.push(Span::raw(" ".repeat(gap)));
        spans.push(muted(dir));
    }
    f.render_widget(Line::from(spans), slice(area, 0, 1));
    // Every tab's colour, drifting along.
    let time = app.clock().as_secs_f32();
    let across = f32::from(area.width.max(1)) / 5.0;
    let rule = (0..area.width).map(|x| {
        let colour = theme::band(f32::from(x) / across - time * 0.5);
        tinted("─", theme::mix(theme::back(), colour, 0.7))
    });
    f.render_widget(Line::from_iter(rule), slice(area, 1, 1));
}

fn draw_home(f: &mut Frame<'_>, area: Rect, app: &mut App) {
    let Some((snapshot, _)) = app.snapshot.clone() else {
        let text = Line::from(vec![
            tinted(format!("{} ", spinner(app)), theme::accent()),
            muted("looking at your laptop, your branch and your day"),
        ]);
        let middle = slice(area, usize::from(area.height) / 2, 1);
        f.render_widget(Paragraph::new(text).centered(), middle);
        return;
    };
    let nexts = app.nexts();
    let mut height = nexts.len().max(1) + 2;
    if area.height >= 30 && area.width >= 90 {
        height = height.max(usize::from(art::HEIGHT) + 2);
    }
    let top = slice(area, 0, height);
    let block = card(titled("next up"), true);
    let inner = block.inner(top);
    f.render_widget(block, top);
    let mut inner = inner;
    if let Some(nook) = nook(inner) {
        art::draw(f.buffer_mut(), nook, HOME, app.clock());
        inner.width -= art::WIDTH + 2;
    }
    if nexts.is_empty() {
        let text =
            vec![tinted("✓ ", theme::good()), Span::raw("All good. Nothing needs you right now.")];
        f.render_widget(Line::from(text), inner);
    }
    draw_nexts(f, inner, app, &nexts, true);
    let rest = slice(area, height, usize::from(area.height));
    if rest.height > 6 {
        board::panels(f, rest, &snapshot);
    }
}

/// Things to do, one a line, the selected one lit.
fn draw_nexts(f: &mut Frame<'_>, area: Rect, app: &mut App, nexts: &[Next], lit: bool) {
    let label = nexts.iter().map(|next| Span::raw(&next.text).width()).max().unwrap_or(0) + 2;
    for (at, next) in nexts.iter().enumerate().take(usize::from(area.height)) {
        let on = lit && at == app.next;
        let mark = match next.mark {
            Tone::Good => tinted("✓ ", theme::good()),
            Tone::Bad => tinted("● ", theme::bad()),
            Tone::Plain => tinted("○ ", theme::wait()),
        };
        let text = format!("{:<label$}", next.text);
        let hint = match (on, next.entry) {
            (true, Some(_)) => " ↵ go ",
            _ => "",
        };
        let room = usize::from(area.width).saturating_sub(4 + label + hint.chars().count());
        let mut line = Line::from(vec![
            if on { tinted("▌ ", pulse(app)) } else { Span::raw("  ") },
            mark,
            if on { strong(text) } else { Span::raw(text) },
            muted(cut(&next.note, room)),
        ]);
        if on {
            let gap = usize::from(area.width).saturating_sub(line.width() + hint.chars().count());
            line.push_span(Span::raw(" ".repeat(gap)));
            line.push_span(accent(hint));
            line = line.style(Style::new().bg(theme::picked()).fg(theme::text()));
        }
        let row = slice(area, at, 1);
        f.render_widget(line, row);
        app.hits.push((row, Hit::Next(at)));
    }
}

fn draw_menu(f: &mut Frame<'_>, area: Rect, app: &mut App) {
    app.hits.push((area, Hit::Menu));
    let commands: Vec<(usize, &Entry)> = app.commands().collect();
    let (row, height) = (app.row(), usize::from(area.height).max(1));
    // The tab's own page, a gap, then its commands.
    let place = |row: usize| if row == 0 { 0 } else { row + 1 };
    app.menu_top = app.menu_top.min(place(row)).max((place(row) + 1).saturating_sub(height));
    let lit = app.focus == Focus::Menu;
    for at in 0..=commands.len() {
        let Some(y) = place(at).checked_sub(app.menu_top).filter(|y| *y < height) else { continue };
        let (name, mark) = match at.checked_sub(1).and_then(|at| commands.get(at)) {
            None => ("Overview", Span::raw("")),
            Some((at, entry)) => {
                let mark = match app.jobs.get(at).map(|job| (job.state, job.stopped)) {
                    Some((State::Running, _)) => tinted(spinner(app), theme::wait()),
                    Some((State::Ended(_), true)) => muted("■"),
                    Some((State::Ended(Some(0)), _)) => tinted("✓", theme::good()),
                    Some((State::Ended(_), _)) => tinted("✗", theme::bad()),
                    None if entry.how == How::Terminal => tinted("↗", theme::faint()),
                    None => Span::raw(""),
                };
                (entry.name, mark)
            }
        };
        let on = at == row;
        let bar = match (on, lit) {
            (true, true) => tinted("▌", pulse(app)),
            (true, false) => tinted("▌", theme::muted()),
            _ => Span::raw(" "),
        };
        let room = usize::from(area.width).saturating_sub(4);
        let text = format!(" {:<room$}", cut(name, room));
        let text = if on { strong(text) } else { Span::raw(text) };
        let mut line = Line::from(vec![bar, text, mark]);
        if on {
            line.push_span(" ");
            line = line.style(Style::new().bg(theme::picked()).fg(theme::text()));
        }
        let rect = slice(area, y, 1);
        f.render_widget(line, rect);
        app.hits.push((rect, Hit::Row(at)));
    }
}

fn draw_page(f: &mut Frame<'_>, area: Rect, app: &mut App) {
    match app.entry() {
        Some((at, entry)) => draw_command(f, area, app, at, entry),
        None => draw_tool(f, area, app),
    }
}

/// A tab's own page: what the tool is, where to start, and how things are.
fn draw_tool(f: &mut Frame<'_>, area: Rect, app: &mut App) {
    let Some(tool) = TOOLS.get(app.tab) else { return };
    let nexts = app.nexts();
    let art = area.width >= 76 && area.height >= 28;
    let aside = if art { usize::from(art::WIDTH) + 2 } else { 0 };
    let about = broken(tool.about, usize::from(area.width.saturating_sub(4)).min(92) - aside);
    let waiting = app.tab == SETUP && nexts.is_empty();
    let rows = if waiting { 1 } else { nexts.len() };
    let mut height = about.len() + rows + 3;
    if art {
        height = height.max(usize::from(art::HEIGHT) + 2);
    }
    let top = slice(area, 0, height);
    let title = Line::from(vec![
        accent(format!(" {} ", tool.name)),
        muted(format!("{} ", tool.commands.replace("  ", " · "))),
    ]);
    let block = card(title, app.focus == Focus::Form);
    let inner = block.inner(top);
    f.render_widget(block, top);
    let mut inner = inner;
    if let Some(nook) = nook(inner).filter(|_| art) {
        art::draw(f.buffer_mut(), nook, app.tab, app.clock());
        inner.width -= art::WIDTH + 2;
    }
    f.render_widget(
        Paragraph::new(about.iter().map(|l| Line::from(l.as_str())).collect::<Vec<_>>()),
        inner,
    );
    let list = slice(inner, about.len() + 1, rows);
    if waiting {
        let line = vec![tinted(format!("{} ", spinner(app)), theme::accent()), muted("checking")];
        f.render_widget(Line::from(line), list);
    }
    let lit = app.focus == Focus::Form;
    draw_nexts(f, list, app, &nexts, lit);

    let rest = slice(area, height, usize::from(area.height));
    if rest.height < 4 {
        return;
    }
    match app.tab {
        LAPTOP => draw_laptop(f, rest, app),
        LINE => draw_lines(f, rest, app),
        SETUP => draw_keys(f, rest),
        tab => {
            let Some((snapshot, _)) = &app.snapshot else {
                let line =
                    vec![tinted(format!(" {} ", spinner(app)), theme::accent()), muted("looking")];
                f.render_widget(Line::from(line), rest);
                return;
            };
            match tab {
                GITHUB => board::draw_ci(f, rest, snapshot),
                TIME => {
                    let [today, week] =
                        Layout::vertical([Constraint::Length(9), Constraint::Min(0)]).areas(rest);
                    board::draw_time(f, today, snapshot);
                    if week.height > 4 {
                        board::draw_week(f, week, snapshot);
                    }
                }
                DROPS => {
                    let count = |n: usize, text: &str, colour| {
                        Line::from(vec![
                            Span::styled(
                                format!("{n:>4} "),
                                Style::new().fg(colour).add_modifier(Modifier::BOLD),
                            ),
                            muted(text.to_owned()),
                        ])
                    };
                    let (queued, dead) = (snapshot.drops.queued, snapshot.drops.dead);
                    let lines = vec![
                        count(
                            queued,
                            "waiting to be posted",
                            if queued > 0 { theme::wait() } else { theme::good() },
                        ),
                        count(
                            dead,
                            "given up on",
                            if dead > 0 { theme::bad() } else { theme::good() },
                        ),
                    ];
                    let queue = Paragraph::new(lines).block(board::panel("this machine's queue"));
                    f.render_widget(queue, slice(rest, 0, 4));
                }
                _ => {}
            }
        }
    }
}

fn draw_laptop(f: &mut Frame<'_>, area: Rect, app: &App) {
    // The modules as words, coloured by how they stand.
    let width = usize::from(area.width.saturating_sub(4));
    let mut lines = Vec::new();
    let mut line = Line::default();
    let plan = app.plan.as_ref().and_then(|plan| plan.as_deref().ok()).unwrap_or_default();
    for item in plan {
        let (mark, colour) = match item.state {
            PlanState::Due => ("○ ", theme::wait()),
            PlanState::Fresh => ("✓ ", theme::good()),
            PlanState::Missing => ("· ", theme::faint()),
        };
        let name = if item.state == PlanState::Missing {
            tinted(format!("{:<15}", item.name), theme::faint())
        } else {
            Span::raw(format!("{:<15}", item.name))
        };
        if line.width() + 2 + name.width() > width && line.width() > 0 {
            lines.push(std::mem::take(&mut line));
        }
        line.push_span(tinted(mark, colour));
        line.push_span(name);
    }
    if line.width() > 0 {
        lines.push(line);
    }
    let count = |state| plan.iter().filter(|item| item.state == state).count();
    let title = if plan.is_empty() {
        let why = match &app.plan {
            None => "looking",
            Some(Ok(_)) => "the manifest has no modules",
            Some(Err(why)) => why,
        };
        lines.extend(broken(why, width).into_iter().map(|line| Line::from(muted(line))));
        titled("updates")
    } else {
        Line::from(vec![
            tinted(" updates ", theme::accent()),
            muted(format!(
                "{} due · {} fresh · {} not installed ",
                count(PlanState::Due),
                count(PlanState::Fresh),
                count(PlanState::Missing)
            )),
        ])
    };
    let height = lines.len() + 2;
    f.render_widget(Paragraph::new(lines).block(card(title, false)), slice(area, 0, height));

    let rest = slice(area, height, usize::from(area.height));
    if rest.height < 3 {
        return;
    }
    let (lines, title) = match &app.space {
        None if app.sizing => {
            let line =
                vec![tinted(format!("{} ", spinner(app)), theme::accent()), muted("measuring")];
            (vec![Line::from(line)], titled("disk space you could free"))
        }
        None => (vec![Line::from(muted("nothing to measure"))], titled("disk space")),
        Some(space) if space.is_empty() => {
            (vec![Line::from(muted("nothing worth cleaning"))], titled("disk space"))
        }
        Some(space) => {
            let total: u64 = space.iter().map(|item| item.bytes).sum();
            let most = space.iter().map(|item| item.bytes).max().unwrap_or(1);
            let mut space: Vec<_> = space.iter().collect();
            space.sort_by_key(|item| std::cmp::Reverse(item.bytes));
            let full = width.saturating_sub(24).min(60);
            let lines = space
                .iter()
                .map(|item| {
                    let share =
                        u128::from(item.bytes) * (full as u128 * 8) / u128::from(most.max(1));
                    let share = usize::try_from(share).unwrap_or(0) as f32 * app.grown();
                    let bar = meter(share as usize);
                    let room = full.saturating_sub(bar.chars().count());
                    let mut line = Line::from(Span::raw(format!("{:<13}", item.name)));
                    line.extend(blend(&bar, theme::accent(), theme::hue(app.tab + 3), full));
                    line.push_span(" ".repeat(room));
                    line.push_span(format!(" {:>8}", devup::human(item.bytes)));
                    line
                })
                .collect();
            let title = vec![
                tinted(" disk space you could free ", theme::accent()),
                bright(format!("{} ", devup::human(total))),
            ];
            (lines, Line::from(title))
        }
    };
    let height = lines.len() + 2;
    f.render_widget(Paragraph::new(lines).block(card(title, false)), slice(rest, 0, height));

    let rest = slice(rest, height, usize::from(rest.height));
    if let (Some((s, _)), true) = (&app.snapshot, rest.height >= 4) {
        let mark = |good: bool| {
            if good { tinted("✓ ", theme::good()) } else { tinted("○ ", theme::wait()) }
        };
        let lines = vec![
            Line::from(vec![
                mark(s.laptop.backup.recent),
                Span::raw(format!("{:<11}", "backup")),
                muted(s.laptop.backup.brief.clone()),
            ]),
            Line::from(vec![
                mark(s.laptop.firmware.is_empty()),
                Span::raw(format!("{:<11}", "firmware")),
                muted(s.laptop.firmware_line()),
            ]),
        ];
        let safety = Paragraph::new(lines).block(card(titled("safety net"), false));
        f.render_widget(safety, slice(rest, 0, 4));
    }
}

/// A bar of so many eighths of a cell.
fn meter(eighths: usize) -> String {
    const PARTS: [&str; 8] = ["", "▏", "▎", "▍", "▌", "▋", "▊", "▉"];
    let part = PARTS.get(eighths % 8).copied().unwrap_or("");
    let bar = "█".repeat(eighths / 8) + part;
    if bar.is_empty() { "▏".to_owned() } else { bar }
}

fn draw_lines(f: &mut Frame<'_>, area: Rect, app: &mut App) {
    let columns = usize::from(area.width);
    let key = (app.clock().as_millis() / 100, area.width, area.height, app.preset);
    if app.gallery.as_ref().is_none_or(|gallery| gallery.key != key || app.changed) {
        let yours = app.line.as_ref().map(|config| facts::status_line(config, columns));
        let yours = yours.unwrap_or_default();
        // As much of the gallery as fits, from the chosen one on.
        let mut room = usize::from(area.height).saturating_sub(yours.len().max(1) + 2);
        let mut presets = Vec::new();
        for at in app.preset..app.preset + facts::presets() {
            let Some(preset) = facts::preset(at, columns) else { break };
            let Some(left) = room.checked_sub(preset.lines.len() + 2) else { break };
            room = left;
            presets.push(preset);
        }
        app.gallery = Some(Gallery { key, yours, presets });
    }
    let Some(gallery) = &app.gallery else { return };
    let mut top = gallery.yours.len().max(1) + 2;
    let block = card(titled("yours, with an example session"), false);
    f.render_widget(Paragraph::new(gallery.yours.clone()).block(block), slice(area, 0, top));
    for preset in &gallery.presets {
        let mut title =
            vec![tinted(" gallery ", theme::hue(preset.at)), bright(format!("{} ", preset.name))];
        title.push(muted(if preset.at == app.preset {
            format!("{} of {} · n next · p previous ", preset.at + 1, facts::presets())
        } else {
            format!("{} ", cut(preset.summary, columns.saturating_sub(preset.name.len() + 16)))
        }));
        let height = preset.lines.len() + 2;
        let block = card(Line::from(title), false);
        f.render_widget(
            Paragraph::new(preset.lines.clone()).block(block),
            slice(area, top, height),
        );
        top += height;
    }
}

const KEYS: [(&str, &str); 13] = [
    ("1-7  [ ]", "switch tabs"),
    ("↑ ↓", "choose"),
    ("Enter", "run it"),
    ("Tab", "between the menu, the options and the output"),
    ("Space", "change an option"),
    ("/", "find any command, or search the output you are in"),
    ("y", "copy the output"),
    ("x", "stop a running command"),
    ("Esc", "back"),
    ("t", "next theme"),
    ("a", "animations on or off"),
    ("w", "show the welcome again"),
    ("q", "quit"),
];

fn keys() -> Vec<Line<'static>> {
    KEYS.iter()
        .map(|(key, what)| Line::from(vec![accent(format!("{key:<11}")), Span::raw(*what)]))
        .collect()
}

fn draw_keys(f: &mut Frame<'_>, area: Rect) {
    let block = card(titled("keys, and the mouse works too"), false);
    f.render_widget(Paragraph::new(keys()).block(block), slice(area, 0, KEYS.len() + 2));
}

/// A command: what it does, its options, its command line, its output.
fn draw_command(f: &mut Frame<'_>, area: Rect, app: &mut App, at: usize, entry: &'static Entry) {
    let width = usize::from(area.width.saturating_sub(2));
    let about = broken(entry.about, width);
    let mut lines = vec![Line::from(vec![Span::raw(" "), strong(entry.name)])];
    lines.extend(about.iter().map(|line| Line::from(vec![Span::raw(" "), muted(line.clone())])));
    let mut top = lines.len();
    f.render_widget(Paragraph::new(lines), slice(area, 0, top));

    let fields = entry.fields.len();
    if fields > 0 {
        // The output keeps at least half when there is little room.
        let most = (usize::from(area.height) / 2).saturating_sub(top).max(4);
        let height = (fields + 3).min(most);
        draw_form(f, slice(area, top, height), app, entry);
        top += height;
    } else {
        top += 1;
    }

    let Some(form) = app.forms.get(at) else { return };
    let row = slice(area, top, 1);
    let running = app.jobs.get(&at).is_some_and(|job| job.state == State::Running);
    let action = if running { button("x stop", false) } else { button("↵ run", true) };
    let room = width.saturating_sub(action.width() + 3);
    let line = cut(&format!("stockpot {}", quoted(&form.args(entry))), room);
    let gap = room.saturating_sub(Span::raw(line.as_str()).width());
    let run = Rect {
        x: row.right().saturating_sub(cells(action.width()) + 1),
        width: cells(action.width()),
        ..row
    };
    app.hits.push((run, Hit::Run));
    let line = vec![accent(" ❯ "), Span::raw(line), Span::raw(" ".repeat(gap)), action];
    f.render_widget(Line::from(line), row);
    draw_output(f, slice(area, top + 1, usize::from(area.height)), app, at, entry);
}

fn draw_form(f: &mut Frame<'_>, area: Rect, app: &mut App, entry: &Entry) {
    let lit = app.focus == Focus::Form;
    let block = card(titled("options"), lit);
    let inner = block.inner(area);
    f.render_widget(block, area);
    let Some(form) = app.form().cloned() else { return };
    // The last line explains the selected option.
    let height = usize::from(inner.height.saturating_sub(1)).max(1);
    let top = (form.at + 1).saturating_sub(height);
    let width = usize::from(inner.width).saturating_sub(LABEL + 2);
    let shown = entry.fields.iter().zip(&form.values).enumerate().skip(top).take(height);
    for (at, (field, value)) in shown {
        let on = lit && at == form.at;
        let mut line = Line::from(vec![
            if on { accent("▌ ") } else { Span::raw("  ") },
            if on {
                strong(format!("{:<LABEL$}", field.label))
            } else {
                muted(format!("{:<LABEL$}", field.label))
            },
        ]);
        line.extend(shown_value(field, value, on, width));
        let row = slice(inner, at - top, 1);
        if on {
            line = line.style(Style::new().bg(theme::picked()).fg(theme::text()));
        }
        f.render_widget(line, row);
        app.hits.push((row, Hit::Field(at)));
    }
    if let (Some(field), true) = (entry.fields.get(form.at), inner.height > 1) {
        let how = match field.kind {
            _ if !lit => "",
            Kind::Switch(_) => "Space turns it on or off: ",
            Kind::Choice(..) => "Space goes to the next one: ",
            Kind::Many(..) => "Space opens the list: ",
            Kind::Text(_) | Kind::Words | Kind::Message => "Type it here: ",
        };
        let text =
            if lit { format!("  {how}{}", field.help) } else { "  Tab to change these".into() };
        let row = slice(inner, height, 1);
        f.render_widget(Line::from(muted(cut(&text, usize::from(inner.width)))), row);
    }
}

fn shown_value(field: &Field, value: &Value, on: bool, width: usize) -> Vec<Span<'static>> {
    match (value, field.kind) {
        (Value::On(true), _) => {
            vec![tinted("━━", theme::good()), tinted("● ", theme::good()), Span::raw("on")]
        }
        (Value::On(false), _) => {
            vec![tinted("○", theme::muted()), tinted("━━ ", theme::faint()), muted("off")]
        }
        (Value::At(at), Kind::Choice(_, options)) => {
            let all: usize = options.iter().map(|option| option.len() + 2).sum();
            let one = |(n, option): (usize, &&str)| {
                if n == *at {
                    Span::styled(
                        format!(" {option} "),
                        Style::new().fg(theme::back()).bg(if on {
                            theme::accent()
                        } else {
                            theme::muted()
                        }),
                    )
                } else {
                    muted(format!(" {option} "))
                }
            };
            let all = all <= width;
            options.iter().enumerate().filter(|(n, _)| all || n == at).map(one).collect()
        }
        (Value::Picked(names), _) if names.is_empty() => {
            vec![muted("all of them, unless you pick")]
        }
        (Value::Picked(names), _) => vec![Span::raw(cut(&names.join(", "), width))],
        (Value::Text(edit), _) if on => typed(edit, width),
        (Value::Text(edit), _) if edit.text.is_empty() => {
            vec![if field.required { tinted("needed", theme::wait()) } else { muted("·") }]
        }
        (Value::Text(edit), _) => vec![Span::raw(cut(&edit.text, width))],
        _ => Vec::new(),
    }
}

/// A line being typed, its cursor always in sight.
fn typed(edit: &Edit, width: usize) -> Vec<Span<'static>> {
    let skip = (edit.cursor + 1).saturating_sub(width.max(1));
    let mut chars = edit.text.chars().skip(skip).take(width);
    let before: String = chars.by_ref().take(edit.cursor - skip).collect();
    let under = chars.next().unwrap_or(' ');
    vec![
        Span::raw(before),
        Span::styled(under.to_string(), Style::new().fg(theme::back()).bg(theme::accent())),
        Span::raw(chars.collect::<String>()),
    ]
}

fn took(job: &Job) -> String {
    let took = job.took();
    match took.as_secs() {
        0 if job.state != State::Running => format!("{} ms", took.as_millis()),
        s @ 0..60 => format!("{s}s"),
        s => format!("{}m {:02}s", s / 60, s % 60),
    }
}

fn draw_output(f: &mut Frame<'_>, area: Rect, app: &mut App, at: usize, entry: &Entry) {
    if area.height < 3 {
        return;
    }
    app.hits.push((area, Hit::Output));
    let lit = app.focus == Focus::Output;
    let spin = spinner(app);
    let (needle, finding) = (app.find.text.to_lowercase(), app.finding);
    let find = app.find.clone();
    let Some(job) = app.jobs.get_mut(&at) else {
        let block = card(titled("output"), false);
        let inner = block.inner(area);
        app.output = Rect { width: inner.width.saturating_sub(1), ..inner };
        f.render_widget(block, area);
        let text = match entry.how {
            How::Show => "Enter runs it, and what it says shows up here.",
            How::Terminal => "Enter runs it in the full terminal, then brings you back.",
        };
        let middle = slice(inner, usize::from(inner.height / 2), 1);
        f.render_widget(Paragraph::new(Line::from(muted(text))).centered(), middle);
        return;
    };
    let mut title = vec![tinted(" output ", theme::accent())];
    let time = took(job);
    title.extend(match (job.state, job.stopped) {
        (State::Running, false) => {
            [tinted(format!("{spin} running "), theme::wait()), muted(format!("{time} "))]
        }
        (State::Running, true) => {
            [tinted(format!("{spin} stopping "), theme::wait()), muted(format!("{time} "))]
        }
        (State::Ended(_), true) => [muted("■ stopped "), muted(format!("after {time} "))],
        (State::Ended(Some(0)), _) => {
            [tinted("✓ done ", theme::good()), muted(format!("in {time} "))]
        }
        (State::Ended(code), _) => {
            let code = code.map_or("by a signal".to_owned(), |code| format!("exit code {code}"));
            [tinted(format!("✗ {code} "), theme::bad()), muted(format!("after {time} "))]
        }
    });
    let block = card(Line::from(title), lit);
    let mut inner = block.inner(area);
    f.render_widget(block, area);
    inner.width = inner.width.saturating_sub(1);
    if finding || !needle.is_empty() {
        inner.height = inner.height.saturating_sub(1);
        let row = Rect { y: inner.bottom(), height: 1, ..inner };
        let mut line = vec![accent("/ ")];
        if finding {
            line.extend(typed(&find, usize::from(row.width).saturating_sub(2)));
        } else {
            line.extend([Span::raw(find.text), muted("   n next  N previous")]);
        }
        f.render_widget(Line::from(line), row);
    }
    let height = usize::from(inner.height);
    let (top, follow) = (job.top, job.follow);
    let rows = job.rows(usize::from(inner.width).max(1));
    let count = rows.len();
    let last = count.saturating_sub(height);
    let top = if follow { last } else { top.min(last) };
    let mut shown: Vec<Line<'static>> =
        rows.iter().skip(top).take(height).map(|row| lit_up(row, &needle)).collect();
    // A tool's white means "text", whichever way round the theme is.
    for span in shown.iter_mut().flat_map(|line| &mut line.spans) {
        if matches!(span.style.fg, Some(Color::White | Color::Gray)) && span.style.bg.is_none() {
            span.style.fg = Some(theme::text());
        }
    }
    if count == 0 && job.state != State::Running {
        f.render_widget(Line::from(muted("It said nothing.")), inner);
    }
    f.render_widget(Paragraph::new(shown), inner);
    job.top = top;
    app.output = inner;
    if last > 0 {
        let mut state = ScrollbarState::new(last).position(top);
        let bar = Scrollbar::new(ScrollbarOrientation::VerticalRight)
            .begin_symbol(None)
            .end_symbol(None)
            .track_symbol(Some("│"))
            .track_style(Style::new().fg(theme::faint()))
            .thumb_symbol("┃")
            .thumb_style(Style::new().fg(if lit { theme::accent() } else { theme::muted() }));
        let track = Rect { y: area.y + 1, height: area.height.saturating_sub(2), ..area };
        f.render_stateful_widget(bar, track, &mut state);
    }
}

/// A row with every match marked.
fn lit_up(row: &Line<'static>, needle: &str) -> Line<'static> {
    let lower = |c: char| c.to_lowercase().next().unwrap_or(c);
    let needle: Vec<char> = needle.chars().map(lower).collect();
    if needle.is_empty() {
        return row.clone();
    }
    let mut chars: Vec<(char, Style)> =
        row.spans.iter().flat_map(|span| span.content.chars().map(|c| (c, span.style))).collect();
    let plain: Vec<char> = chars.iter().map(|(c, _)| lower(*c)).collect();
    let starts: Vec<usize> = plain
        .windows(needle.len())
        .enumerate()
        .filter(|(_, window)| *window == needle.as_slice())
        .map(|(at, _)| at)
        .collect();
    if starts.is_empty() {
        return row.clone();
    }
    for start in starts {
        for (_, style) in chars.iter_mut().skip(start).take(needle.len()) {
            *style = Style::new().fg(theme::back()).bg(theme::wait());
        }
    }
    let mut spans: Vec<Span<'static>> = Vec::new();
    for (c, style) in chars {
        match spans.last_mut() {
            Some(span) if span.style == style => span.content.to_mut().push(c),
            _ => spans.push(Span::styled(c.to_string(), style)),
        }
    }
    Line::from(spans)
}

fn draw_foot(f: &mut Frame<'_>, area: Rect, app: &App) {
    let running =
        app.at().and_then(|at| app.jobs.get(&at)).is_some_and(|job| job.state == State::Running);
    let mut keys: Vec<(&str, &str)> = match (app.focus, app.at()) {
        (Focus::Menu, None) => vec![("↑↓", "choose"), ("↵", "start here")],
        (Focus::Menu, Some(_)) => vec![("↑↓", "choose"), ("↵", "run"), ("Tab", "options")],
        (Focus::Form, None) => vec![("↑↓", "choose"), ("↵", "do it")],
        (Focus::Form, Some(_)) => {
            vec![("↑↓", "choose"), ("Space", "change"), ("↵", "run"), ("Esc", "back")]
        }
        (Focus::Output, _) => {
            vec![("↑↓", "scroll"), ("/", "search"), ("y", "copy"), ("Esc", "back")]
        }
    };
    if running {
        keys.insert(0, ("x", "stop"));
    }
    if app.focus != Focus::Output {
        keys.push(("/", "find"));
    }
    keys.extend([("1-7", "tabs"), ("t", "theme"), ("?", "keys"), ("q", "quit")]);
    let mut spans = vec![Span::raw(" ")];
    let toast = app.toast.as_ref().map(|(text, tone, _)| {
        let (mark, colour) = match tone {
            Tone::Good => ("✓ ", theme::good()),
            Tone::Bad => ("✗ ", theme::bad()),
            Tone::Plain => ("", theme::wait()),
        };
        tinted(format!("{mark}{text} "), colour)
    });
    let width = usize::from(area.width);
    let kept = toast.as_ref().map_or(0, |toast| toast.width() + 2);
    let mut used = 1;
    for (key, what) in keys {
        let pair = [
            Span::styled(format!(" {key} "), Style::new().fg(theme::text()).bg(theme::picked())),
            muted(format!(" {what}  ")),
        ];
        let more: usize = pair.iter().map(Span::width).sum();
        if used + more + kept > width {
            break;
        }
        used += more;
        spans.extend(pair);
    }
    if let Some(toast) = toast {
        spans.push(Span::raw(" ".repeat(width.saturating_sub(used + toast.width()))));
        spans.push(toast);
    }
    f.render_widget(Line::from(spans), area);
}

/// Clears a box in the middle and draws its frame. Returns what is inside.
fn popup(f: &mut Frame<'_>, area: Rect, title: &str, width: usize, height: usize) -> Rect {
    let width = cells(width).min(area.width.saturating_sub(2));
    let height = cells(height).min(area.height);
    let rect = Rect {
        x: area.x + (area.width - width) / 2,
        y: area.y + (area.height - height) / 3,
        width,
        height,
    };
    f.render_widget(Clear, rect);
    f.buffer_mut().set_style(rect, Style::new().fg(theme::text()).bg(theme::back()));
    let block = card(titled(title), true).padding(Padding::horizontal(2));
    let inner = block.inner(rect);
    f.render_widget(block, rect);
    inner
}

fn draw_popup(f: &mut Frame<'_>, area: Rect, app: &mut App) {
    let found = app.found();
    let mut hits = Vec::new();
    match &app.popup {
        None => {}
        Some(Popup::Help) => {
            let inner = popup(f, area, "keys", 66, KEYS.len() + 4);
            let mut lines = keys();
            lines.extend([Line::default(), Line::from(muted("Shift and drag selects text."))]);
            f.render_widget(Paragraph::new(lines), inner);
        }
        Some(Popup::Welcome { page }) => draw_welcome(f, area, app, *page),
        Some(Popup::Confirm { title, question, yes, on_yes, .. }) => {
            let lines = broken(question, 56);
            let inner = popup(f, area, title, 64, lines.len() + 6);
            let height = lines.len();
            let lines: Vec<Line<'_>> = lines.into_iter().map(Line::from).collect();
            f.render_widget(Paragraph::new(lines), slice(inner, 1, height));
            let (no, yes) = (button("n  cancel", !on_yes), button(&format!("y  {yes}"), *on_yes));
            let row = slice(inner, height + 2, 1);
            let (a, b) = (cells(no.width()), cells(yes.width()));
            hits.push((Rect { width: a, ..row }, Hit::Answer(false)));
            hits.push((Rect { x: row.x + a + 2, width: b, ..row }, Hit::Answer(true)));
            f.render_widget(Line::from(vec![no, Span::raw("  "), yes]), row);
        }
        Some(Popup::Pick { names, chosen, at }) => {
            let height = names.len().min(usize::from(area.height).saturating_sub(6)).max(1);
            let inner = popup(f, area, "pick any", 46, height + 4);
            let top = (at + 1).saturating_sub(height);
            for (n, (name, on)) in names.iter().zip(chosen).enumerate().skip(top).take(height) {
                let row = slice(inner, n - top, 1);
                let mark = if *on {
                    tinted("● ", theme::good())
                } else {
                    tinted("○ ", theme::muted())
                };
                let room = usize::from(inner.width).saturating_sub(4);
                let mut line = Line::from(vec![
                    if n == *at { accent("▌ ") } else { Span::raw("  ") },
                    mark,
                    Span::raw(format!("{name:<room$}")),
                ]);
                if n == *at {
                    line = line.style(Style::new().bg(theme::picked()).fg(theme::text()));
                }
                f.render_widget(line, row);
                hits.push((row, Hit::Pick(n)));
            }
            let hint = Line::from(muted("Space ticks · a all · ↵ keep · Esc cancel"));
            f.render_widget(hint, slice(inner, height + 1, 1));
        }
        Some(Popup::Palette { query, at }) => {
            let most = usize::from(area.height).saturating_sub(5).clamp(1, 12);
            let inner = popup(f, area, "find a command", 72, most + 4);
            let width = usize::from(inner.width);
            let mut line = vec![accent("❯ ")];
            line.extend(typed(query, width.saturating_sub(2)));
            f.render_widget(Line::from(line), slice(inner, 0, 1));
            if found.is_empty() {
                let line = Line::from(muted("nothing goes by that name"));
                f.render_widget(line, slice(inner, 2, 1));
            }
            let top = (at + 1).saturating_sub(most);
            for (n, &to) in found.iter().enumerate().skip(top).take(most) {
                let (name, tab, about) = match to
                    .checked_sub(TOOLS.len())
                    .and_then(|e| ENTRIES.get(e))
                {
                    Some(e) => (e.name, TOOLS.get(e.section).map_or("", |tool| tool.name), e.about),
                    None => {
                        TOOLS.get(to).map_or(("", "", ""), |tool| (tool.name, "tab", tool.brief))
                    }
                };
                let on = n == *at;
                let row = slice(inner, n - top + 2, 1);
                let mut line = Line::from(vec![if on { accent("▌ ") } else { Span::raw("  ") }]);
                line.extend(matched(name, &query.text));
                let gap = 20_usize.saturating_sub(name.len());
                line.push_span(Span::raw(" ".repeat(gap)));
                line.push_span(tinted(
                    format!("{tab:<13}"),
                    if on { theme::wait() } else { theme::faint() },
                ));
                line.push_span(muted(cut(about, width.saturating_sub(35))));
                if on {
                    let gap = width.saturating_sub(line.width());
                    line.push_span(Span::raw(" ".repeat(gap)));
                    line = line.style(Style::new().bg(theme::picked()).fg(theme::text()));
                }
                f.render_widget(line, row);
                hits.push((row, Hit::Found(n)));
            }
        }
    }
    app.hits.extend(hits);
}

/// A name with the letters that were typed lit.
fn matched(name: &str, query: &str) -> Vec<Span<'static>> {
    let query = query.trim().to_lowercase();
    let lower = name.to_lowercase();
    let at =
        lower.find(&query).filter(|_| !query.is_empty() && fuzzy::score(&query, name).is_some());
    match at.and_then(|at| {
        let (before, rest) = name.split_at_checked(at)?;
        let (hit, after) = rest.split_at_checked(query.len())?;
        Some([Span::raw(before.to_owned()), accent(hit), Span::raw(after.to_owned())])
    }) {
        Some(spans) => spans.into(),
        None => vec![Span::raw(name.to_owned())],
    }
}

/// The first visit: hello, a page for each tool, then how to go on.
fn draw_welcome(f: &mut Frame<'_>, area: Rect, app: &App, page: usize) {
    let inner = popup(f, area, "welcome", 80, 22);
    let art = nook(inner).filter(|_| inner.height >= 18);
    let whole = usize::from(inner.width);
    let width = whole - if art.is_some() { usize::from(art::WIDTH) + 1 } else { 0 };
    let mut lines: Vec<Line<'static>> = Vec::new();
    let para = |text: &str| -> Vec<Line<'static>> {
        broken(text, width).into_iter().map(Line::from).collect()
    };
    match TOOLS.get(page) {
        Some(_) if page == HOME => {
            let (_, high) = art::TITLE;
            if art.is_some() {
                lines.resize(usize::from(art::HEIGHT + high) + 2, Line::default());
            } else {
                lines.push(Line::default());
                lines.push(Line::from(accent("stockpot")).centered());
            }
            lines.push(Line::from("All your tools in one pot, one tab for each.").centered());
            lines.push(Line::default());
            let how = "Six short pages say what they do. It takes a minute.";
            lines.push(Line::from(muted(how)).centered());
        }
        Some(tool) => {
            lines.push(Line::default());
            lines.push(Line::from(vec![accent(format!("{page}  ")), strong(tool.name)]));
            lines.push(Line::from(muted(tool.brief)));
            lines.push(Line::default());
            lines.extend(para(tool.about));
            if !tool.start.is_empty() {
                lines.push(Line::default());
                lines.push(Line::from(muted("Good first things to try")));
                for (text, _) in tool.start {
                    lines.push(Line::from(vec![tinted("  → ", theme::accent()), Span::raw(*text)]));
                }
            }
            let tab = format!(
                "It is tab {}, and you type it as: {}",
                page + 1,
                tool.commands.replace("  ", ", ")
            );
            lines.extend([Line::default(), Line::from(muted(cut(&tab, width)))]);
        }
        None => {
            let left = app.steps.iter().flatten().filter(|step| !step.ready && step.fix.is_some());
            let left: Vec<&str> = left.map(|step| step.name).collect();
            lines.push(Line::default());
            lines.push(Line::from(strong("Ready to go")));
            lines.push(Line::default());
            if left.is_empty() {
                lines.extend(para(
                    "Everything is set up. Home shows what needs you, and Enter does it.",
                ));
            } else {
                lines.extend(para(&format!(
                    "A few things are not set up yet: {}. The Setup tab comes next, and Enter on a \
                     line does that step. Nothing changes until you say yes.",
                    left.join(", ")
                )));
            }
            lines.push(Line::default());
            for (key, what) in
                [("↑ ↓ Enter", "choose and run"), ("/", "find any command"), ("?", "all the keys")]
            {
                lines.push(Line::from(vec![accent(format!("  {key:<11}")), Span::raw(what)]));
            }
        }
    }
    let foot = usize::from(inner.height).saturating_sub(1);
    f.render_widget(Paragraph::new(lines), slice(inner, 0, foot.saturating_sub(1)));
    if let Some(mut art) = art {
        if page == HOME {
            art.x = inner.x + (inner.width - art::WIDTH) / 2;
            let (wide, high) = art::TITLE;
            let title = Rect {
                x: inner.x + inner.width.saturating_sub(wide) / 2,
                y: art.bottom() + 1,
                width: wide.min(inner.width),
                height: high,
            };
            art::title(f.buffer_mut(), title, app.clock());
        }
        art.y += u16::from(page != HOME);
        art::draw(f.buffer_mut(), art, page % TOOLS.len(), app.clock());
    }
    let dots = (0..=TOOLS.len()).map(|at| {
        if at == page { tinted("● ", theme::hue(at)) } else { tinted("○ ", theme::faint()) }
    });
    let mut line: Vec<Span<'static>> = dots.collect();
    let go = if page == TOOLS.len() { "↵ start" } else { "↵ next" };
    let hint = muted("← back  Esc skip   ");
    let used: usize =
        line.iter().map(Span::width).sum::<usize>() + hint.width() + go.chars().count() + 4;
    line.push(Span::raw(" ".repeat(whole.saturating_sub(used))));
    line.extend([hint, button(go, true)]);
    f.render_widget(Line::from(line), slice(inner, foot, 1));
}

/// Arguments as they would be typed.
pub fn quoted(args: &[String]) -> String {
    let safe = |c: char| c.is_alphanumeric() || "-_=./:@,+%#~".contains(c);
    let quote = |arg: &String| {
        if !arg.is_empty() && arg.chars().all(safe) && !arg.starts_with(['#', '~']) {
            arg.clone()
        } else {
            format!("'{}'", arg.replace('\'', "'\\''"))
        }
    };
    args.iter().map(quote).collect::<Vec<_>>().join(" ")
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use ratatui::{Terminal, backend::TestBackend};

    use super::*;
    use crate::snapshot::Snapshot;

    fn app() -> App {
        App::new("/bin/true".into(), "/srv/code".into())
    }

    fn frame(app: &mut App, w: u16, h: u16) -> String {
        let mut terminal = Terminal::new(TestBackend::new(w, h)).unwrap();
        terminal.draw(|f| draw(f, app)).unwrap();
        let buffer = terminal.backend().buffer();
        let row = |y| (0..w).map(|x| buffer[(x, y)].symbol()).collect::<String>() + "\n";
        (0..h).map(row).collect()
    }

    fn full() -> App {
        let mut app = app();
        app.saw(Snapshot::default());
        app.space =
            Some(vec![devup::Space { name: "npm", what: "npm".into(), bytes: 6_600_000_000 }]);
        app.steps = Some(vec![facts::Step {
            ready: false,
            name: "Claude Code",
            detail: "not wired".into(),
            fix: Some(&["setup"]),
        }]);
        app
    }

    #[test]
    fn no_size_and_no_page_panics() {
        for (w, h) in [(1, 1), (8, 3), (20, 5), (40, 12), (73, 20), (80, 24), (120, 40), (250, 80)]
        {
            for mut app in [app(), full()] {
                for tab in 0..TOOLS.len() {
                    app.tab(tab);
                    for row in 0..=app.commands().count() {
                        app.go(row);
                        for focus in [Focus::Menu, Focus::Form, Focus::Output] {
                            app.focus = focus;
                            if let Some(at) = app.at() {
                                let mut job = Job::ended(Some(1), Duration::from_secs(61));
                                job.push("日本語 ".repeat(40).as_bytes());
                                app.jobs.insert(at, job);
                            }
                            frame(&mut app, w, h);
                        }
                    }
                }
                let pick = |n: usize| Popup::Pick {
                    names: vec!["name".into(); n],
                    chosen: vec![true; n],
                    at: n.saturating_sub(1),
                };
                let ask = Popup::Confirm {
                    title: "t".into(),
                    question: "really ".repeat(30),
                    yes: "yes",
                    run: None,
                    on_yes: true,
                };
                let query = Edit { text: "é日".into(), cursor: 2 };
                let mut popups = vec![
                    Popup::Help,
                    pick(0),
                    pick(40),
                    ask,
                    Popup::Palette { query, at: 0 },
                    Popup::Palette { query: Edit::default(), at: 30 },
                ];
                popups.extend((0..=TOOLS.len()).map(|page| Popup::Welcome { page }));
                for popup in popups {
                    app.popup = Some(popup);
                    frame(&mut app, w, h);
                }
            }
        }
    }

    #[test]
    fn every_tool_says_what_it_is_and_where_to_start() {
        let mut app = full();
        for (tab, tool) in TOOLS.iter().enumerate().skip(1) {
            app.tab(tab);
            let text = frame(&mut app, 120, 44);
            for want in broken(tool.about, 60).iter().take(1).chain([&tool.name.to_owned()]) {
                let words: Vec<&str> = want.split(' ').take(4).collect();
                assert!(text.contains(&words.join(" ")), "{want}\n{text}");
            }
            for (start, _) in tool.start {
                assert!(text.contains(start), "{start}\n{text}");
            }
            app.popup = Some(Popup::Welcome { page: tab });
            let text = frame(&mut app, 80, 24);
            for (start, _) in tool.start {
                assert!(text.contains(start), "{start} is cut off in the welcome\n{text}");
            }
            assert!(text.contains(&format!("It is tab {}", tab + 1)), "cut off\n{text}");
            app.popup = None;
        }
    }

    #[test]
    fn what_is_clicked_is_what_is_drawn() {
        let mut app = full();
        app.tab(LAPTOP);
        let text = frame(&mut app, 120, 40);
        let y = text.lines().position(|line| line.starts_with("  Clean up")).unwrap();
        let at = ratatui::layout::Position::new(4, cells(y));
        let hit = app.hits.iter().rev().find(|(area, _)| area.contains(at)).unwrap().1;
        let Hit::Row(row) = hit else { panic!("{hit:?}") };
        app.go(row);
        assert_eq!(app.entry().unwrap().1.name, "Clean up");
    }

    #[test]
    fn a_match_is_marked_and_the_text_stays() {
        let row = Line::from(vec![Span::raw("an Er"), tinted("ror, error", theme::accent())]);
        let marked = lit_up(&row, "error");
        assert_eq!(marked.to_string(), row.to_string());
        let hits: Vec<&str> = marked
            .spans
            .iter()
            .filter(|span| span.style.bg == Some(theme::wait()))
            .map(|span| span.content.as_ref())
            .collect();
        assert_eq!(hits, ["Error", "error"]);
    }

    #[test]
    fn a_command_line_can_be_pasted_into_a_shell() {
        let args = ["drop", "--", "it's on", "a=b", ""].map(String::from);
        assert_eq!(quoted(&args), r"drop -- 'it'\''s on' a=b ''");
    }
}
