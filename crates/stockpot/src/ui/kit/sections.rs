//! A tab with more than one page: a strip of their names under the tab bar,
//! and the left and right keys to go between them.

use ratatui::{
    Frame,
    crossterm::event::{KeyCode, KeyEvent, KeyModifiers},
    layout::Rect,
    style::{Modifier, Style},
    text::{Line, Span},
    widgets::Paragraph,
};

use super::draw::{faint, top};
use crate::{
    theme,
    ui::view::{Act, Cx, Hint, Reply, Tone, View, hint},
};

/// Pages side by side, one in sight.
pub struct Sections {
    title: String,
    parts: Vec<Box<dyn View>>,
    at: usize,
    /// Where each name was drawn, for the mouse: from, to, which.
    names: Vec<(u16, u16, usize)>,
    strip: u16,
    body: Rect,
}

impl Sections {
    /// A tab of these pages, the first in sight.
    pub fn new(title: impl Into<String>, parts: Vec<Box<dyn View>>) -> Self {
        Self { title: title.into(), parts, at: 0, names: Vec::new(), strip: 0, body: Rect::ZERO }
    }

    fn now(&mut self) -> Option<&mut Box<dyn View>> {
        self.parts.get_mut(self.at)
    }

    fn go(&mut self, at: usize, cx: &Cx<'_>) -> Act {
        if at == self.at || at >= self.parts.len() {
            return Act::None;
        }
        self.at = at;
        match self.now().map(|part| part.shown(cx)) {
            Some(Act::None) | None => Act::Redraw,
            Some(act) => Act::Many(vec![Act::Redraw, act]),
        }
    }
}

impl View for Sections {
    fn title(&self) -> String {
        match self.parts.get(self.at) {
            Some(part) if self.parts.len() > 1 => format!("{} › {}", self.title, part.title()),
            _ => self.title.clone(),
        }
    }

    fn hints(&self, cx: &Cx<'_>) -> Vec<Hint> {
        let mut hints = self.parts.get(self.at).map(|part| part.hints(cx)).unwrap_or_default();
        if self.parts.len() > 1 && !self.typing() {
            hints.push(hint("←→", "section"));
        }
        hints
    }

    fn draw(&mut self, f: &mut Frame<'_>, area: Rect, cx: &Cx<'_>) {
        let (strip, body) = if self.parts.len() > 1 { top(area, 2) } else { (Rect::ZERO, area) };
        self.strip = strip.y;
        self.body = body;
        self.names.clear();
        if strip.height > 0 {
            let mut spans = vec![Span::raw(" ")];
            let mut x = strip.x.saturating_add(1);
            for (at, part) in self.parts.iter().enumerate() {
                let name = part.title();
                let badge = part.badge(cx);
                let style = if at == self.at {
                    Style::new().fg(theme::back()).bg(theme::accent()).add_modifier(Modifier::BOLD)
                } else {
                    Style::new().fg(theme::muted())
                };
                let label = format!(" {name} ");
                let width = u16::try_from(super::text::cells(&label)).unwrap_or(u16::MAX);
                self.names.push((x, x.saturating_add(width), at));
                x = x.saturating_add(width);
                spans.push(Span::styled(label, style));
                if let Some((text, tone)) = badge {
                    let text = format!("{text} ");
                    x = x.saturating_add(u16::try_from(super::text::cells(&text)).unwrap_or(0));
                    spans.push(Span::styled(text, Style::new().fg(super::draw::tone(tone))));
                }
                spans.push(Span::raw(" "));
                x = x.saturating_add(1);
            }
            let rule = faint("─".repeat(usize::from(strip.width)));
            f.render_widget(Paragraph::new(vec![Line::from(spans), Line::from(rule)]), strip);
        }
        if let Some(part) = self.now() {
            part.draw(f, body, cx);
        }
    }

    fn key(&mut self, key: KeyEvent, cx: &Cx<'_>) -> Act {
        let typing = self.typing();
        let act = self.now().map_or(Act::Pass, |part| part.key(key, cx));
        if !matches!(act, Act::Pass) || typing || key.modifiers.contains(KeyModifiers::CONTROL) {
            return act;
        }
        let count = self.parts.len().max(1);
        match key.code {
            KeyCode::Left | KeyCode::Char('h') => self.go((self.at + count - 1) % count, cx),
            KeyCode::Right | KeyCode::Char('l') => self.go((self.at + 1) % count, cx),
            _ => Act::Pass,
        }
    }

    fn tick(&mut self, cx: &Cx<'_>) -> Act {
        // Every page, so that one out of sight still takes in what it asked for.
        let acts: Vec<Act> = self
            .parts
            .iter_mut()
            .map(|part| part.tick(cx))
            .filter(|act| !matches!(act, Act::None | Act::Pass))
            .collect();
        if acts.is_empty() { Act::None } else { Act::Many(acts) }
    }

    fn reply(&mut self, reply: &Reply, cx: &Cx<'_>) -> Act {
        let acts: Vec<Act> = self
            .parts
            .iter_mut()
            .map(|part| part.reply(reply, cx))
            .filter(|act| !matches!(act, Act::None | Act::Pass))
            .collect();
        if acts.is_empty() { Act::None } else { Act::Many(acts) }
    }

    fn shown(&mut self, cx: &Cx<'_>) -> Act {
        self.now().map_or(Act::None, |part| part.shown(cx))
    }

    fn typing(&self) -> bool {
        self.parts.get(self.at).is_some_and(|part| part.typing())
    }

    fn paste(&mut self, text: &str) {
        if let Some(part) = self.now() {
            part.paste(text);
        }
    }

    fn wheel(&mut self, down: bool) {
        if let Some(part) = self.now() {
            part.wheel(down);
        }
    }

    fn click(&mut self, x: u16, y: u16, cx: &Cx<'_>) -> Act {
        if y == self.strip && self.parts.len() > 1 {
            let hit = self.names.iter().find(|(from, to, _)| (*from..*to).contains(&x));
            let hit = hit.map(|&(_, _, at)| at);
            return hit.map_or(Act::None, |at| self.go(at, cx));
        }
        self.now().map_or(Act::None, |part| part.click(x, y, cx))
    }

    fn busy(&self) -> bool {
        self.parts.iter().any(|part| part.busy())
    }

    fn badge(&self, cx: &Cx<'_>) -> Option<(String, Tone)> {
        let rank = |tone: Tone| match tone {
            Tone::Bad => 3,
            Tone::Warn => 2,
            Tone::Good => 1,
            Tone::Plain => 0,
        };
        self.parts.iter().filter_map(|part| part.badge(cx)).max_by_key(|(_, tone)| rank(*tone))
    }

    fn commands(&self) -> Vec<(String, String)> {
        self.parts.iter().flat_map(|part| part.commands()).collect()
    }

    fn command(&mut self, index: usize, cx: &Cx<'_>) -> Act {
        let mut before = 0;
        for at in 0..self.parts.len() {
            let Some(part) = self.parts.get_mut(at) else { break };
            let count = part.commands().len();
            if index < before + count {
                let act = part.command(index - before, cx);
                let moved = self.go(at, cx);
                return Act::Many(vec![moved, act]);
            }
            before += count;
        }
        Act::None
    }
}
