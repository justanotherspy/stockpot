# The screen

`stockpot` in a terminal opens one screen. This page says how it is built
and what a new page has to keep to. The code is in
`crates/stockpot/src/ui/`.

## What it is

```
 1 Home  2 Software  3 Hardware  4 Backups  5 Station  6 Claude  7 Repos  8 Time  9 Drops
 Software › Updates                                                    ⠋ looking  stockpot
 ┌──────────────────────────────────────────────────────────────────────────────────────┐
 │ the page                                                                             │
 └──────────────────────────────────────────────────────────────────────────────────────┘
 ↑↓ move  space choose  a run the plan                             ? keys  : commands  q quit
```

- Row 0 is the tab bar. A tab may carry a badge: how many things there
  want attention.
- Row 1 is the path: the pages open in this tab, joined by `›`.
- The rest is one pane. There are no side panels and no splits to move
  between: one page has the keys at a time.
- The last row holds the keys of the page, or a passing message.

A tab is a stack of pages. Its first page is always there; what is opened
from it lies on top, and `esc` closes the top one. A first page with more
than one part (`Sections`) shows its parts as a row of names, and `←` `→`
move between them.

A command never leaves the screen. It runs in a terminal inside the pane
(`term.rs`, a pty), so a password, a passphrase or a yes is asked for and
typed right there. One command runs at a time. `ctrl-o` hides it while it
runs and shows it again, `ctrl-x` stops it after a yes.

## The rule: a plan first

Nothing on the machine changes because a page was opened or a key was
pressed by mistake.

1. A page that can change something shows a **plan**: the list of what
   would happen, each line with what it costs or risks. Making the plan
   reads and never writes.
2. `a` asks. The question (`Ask`) lists the same steps once more and
   names the risk. What cannot be undone has to be confirmed by typing a
   word.
3. Only a yes starts the command (`Run`), and the command is the same one
   a person could type: `stockpot <tool> ... --apply`.

The command line keeps the same rule. A command that changes something
prints its plan and stops. `--apply` runs it. `--plan` is accepted
everywhere as the name of the default.

## The files

| file | owns |
|---|---|
| `mod.rs` | the terminal: raw mode, the loop, signals, the clipboard, the browser |
| `shell.rs` | the tab bar, the path, the keys every page shares, the sheets, the running command |
| `view.rs` | `View`, the trait every page implements, and `Act`, what a page may ask for |
| `sheet.rs` | what lies over a page for a moment: a yes or no, a choice, a line of text, the palette, the help |
| `term.rs` | a command in a pty, drawn into the pane |
| `kit/` | what pages are made of: lists, plans, a pager, an input, background work, styles |
| `tabs/mod.rs` | the nine tabs, their names and the words that lead to them |
| `tabs/<id>.rs` | one tab's pages. A tab with many has `tabs/<id>/` beside it |
| `tabs/menu.rs` | the list of a tab's commands, the last part of every tab |
| `catalog.rs` | every command a person can run, with its flags, for the palette and the command pages |
| `command.rs` | the form for one catalog command: its flags, the command line, run |
| `kept.rs` | the little the screen remembers between runs (`~/.local/state/stockpot`) |
| `art.rs` | the pictures and the confetti |

## Keys

The shell takes these before any page sees them, so a page must not use
them: the digits `1` to `9`, `tab` and `shift-tab`, `?`, `:` (and
`ctrl-k`, `ctrl-p`), `q`, and every `ctrl-` key.

The page gets everything else. What it answers `Act::Pass` to falls back
to the shell: `esc` and `backspace` close the top page, `r` looks again,
`t` changes the colours, `[` and `]` change tab.

Pages use the same keys for the same things:

| key | does |
|---|---|
| `↑` `↓` `j` `k` `g` `G` `pgup` `pgdn` | move |
| `enter` | open, or go there |
| `space` | choose or toggle the line |
| `*` | choose all or none |
| `←` `→` `h` `l` | the part before or after (in `Sections`) |
| `p` | make the plan again |
| `a` | apply: ask, then run |
| `/` | find |
| `y` | copy |
| `r` | look again |

A page that is taking text says so (`typing()` is true) and then gets
every key but `ctrl-c`.

## Writing a page

Implement `View` (`view.rs`). `tabs/station.rs` is the worked example of
a list that loads in the background, and `tabs/home.rs` of a page made
from the shared snapshot.

- **Never block.** `draw` and `key` return at once. Anything that reads a
  file tree, runs a program or asks the network goes in a `kit::task::Task`:
  `start` or `refresh` it from `shown`, `poll` it from `tick`, and draw
  `kit::draw::waiting` until it has an answer.
- **Never change anything.** A page returns an `Act`. To change the
  machine it returns `Act::Ask`, and on `Reply::Yes` with its tag,
  `Act::Run`. `kit::plan::PlanList` does the list, the choosing and the
  question.
- **A small change runs quietly.** A command that takes a moment and
  asks nothing (`Run { quiet: true, .. }`) stays out of sight: the page
  stays where it is and a message says how it went. It is shown after all
  when it fails. It still comes after an `Ask`.
- **Tags** on `Ask`, `Pick`, `Prompt` and `Run` are unique in the screen
  and begin with the page's name: `software.updates.apply`. A reply goes
  to every page in the tab, so a page ignores tags it does not know.
- **Draw at any size.** The pane can be 20 by 5. Use `kit::text::clip`
  and `kit::rows::Rows::window`, never index into a line or a list, and
  let what does not fit go. The tests in `tabs/mod.rs` draw every first
  page at five sizes.
- **Colours come from the theme** through `kit::draw` (`plain`, `strong`,
  `muted`, `faint`, `accent`, `toned`). No colour is written in a page.
- **Text from outside is not trusted.** What a command printed, a title
  from GitHub, a file name: pass it through `kit::text::plain` before it
  is drawn, so it cannot carry escape codes.
- **Say what is empty.** A list with nothing in it says why
  (`kit::draw::empty`), and says what to do about it when there is
  something to do.
- **Offer it in the palette.** `commands()` names what the page can do,
  for a person who searches before they look.
- **Tell the tab bar.** The first page's `badge` is the tab's.

A first page is built in `tabs/<id>.rs` by `page()`. Keep the tab's
`Menu` of commands as the last part, so every command stays reachable.

## Adding a command

A command a person can run has an entry in `catalog.rs`: its tab, its
words, a line about it, its flags as fields, and a question when it
changes something. `tests/ui.rs` holds the catalog against the real
`--help` of every command, both ways, so a flag that is renamed or a
command that is forgotten fails a test.

## Testing

- Unit tests draw into `ratatui`'s `TestBackend` and read the cells back.
  `tabs::test_cx` makes a `Cx`.
- `just check` is the gate: formatting, clippy with warnings as errors,
  the tests, the doctests and `just nothing-personal`. A sample in a test
  is made up (`/home/cook`, `cook@example.com`), never copied from a real
  machine.
- To see it: `cargo run -- ui --offline`. In a script, tmux gives it a
  terminal: `tmux new-session -d -x 120 -y 36 'stockpot ui --offline'`,
  then `tmux send-keys` and `tmux capture-pane -p`.
