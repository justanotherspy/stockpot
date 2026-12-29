# Stockpot

Your day, your CI, your cloud agents and your sous on one stove, inside Claude Code.

This is the Claude Code side of [stockpot](https://github.com/justanotherspy/stockpot), the one binary that holds garlic, garnish, shuck, dead-drop, and a Pop!_OS, Ubuntu or macOS machine's updates (`restock`), backups (`freeze`) and firmware (`stove`). It is a mod, so it draws its own panel and its own status views. They need no `statusLine` setting, and they show in the desktop app as well as in the terminal.

![The panel beside a conversation, with the sample day: the pot, the time bar, the week, and the tickets band saying that CI is red](docs/panel.png)

## Try it

In Claude Code, add the marketplace and install the plugin:

```
/plugin marketplace add justanotherspy/claude-plugins
/plugin install stockpot@justanotherspy
```

Then look at a sample day. It needs no binary and changes nothing:

```
/stockpot demo
```

## If you had it before 0.2.0

The plugin used to live in the marketplace's own repository. It now lives here, beside the binary it draws, and the marketplace points at this folder. Tell Claude Code once:

```
claude plugin marketplace update justanotherspy
claude plugin update stockpot@justanotherspy
```

Then restart Claude Code. Your options stay as they were. The corner shows the sous now, unless your options name another, and `/stockpot corner pot` brings the pot back. Because that default changed, a view you had picked in the panel goes back to your options once: pick it again there.

## Use it for real

Put the binary on your `PATH`:

```
cargo install --locked --git https://github.com/justanotherspy/stockpot stockpot
```

That builds it from source, and stable Rust is enough. Once there is a release, `brew install --cask justanotherspy/tap/stockpot` brings a prebuilt binary for Linux. Then open `/stockpot` and press **Look again**, or start a new session. Outside Claude Code, `stockpot` in a terminal opens a screen of its own with a tab for every tool. For CI, the binary uses `GITHUB_TOKEN`, `GH_TOKEN` or your `gh` sign-in.

If you use the `garlic` or `shuck` plugins, turn them off: this one does their work, and with both you get two bands and two monitors. If you ran `stockpot setup` before, run it again, and it takes out the hooks that this plugin now brings.

## The views

Pick them on the panel's **Views** page, with a command, or in the plugin's options. A choice you make in the panel holds for later sessions, until you change the options.

| View | Where it shows | Command |
| --- | --- | --- |
| **Line**: everything in one row | Above the prompt, in every app | `/stockpot band line` |
| **Tickets**: a small card for each thing | Above the prompt, in every app | `/stockpot band tickets` |
| **Gauges**: bars for the day and who used it | Above the prompt, in every app | `/stockpot band gauges` |
| **Alerts only**: nothing, until CI is red or an agent needs you | Above the prompt, in every app | `/stockpot band alerts` |
| **Sous**: this machine's own companion, which takes the day and CI as the pot does | Beside the prompt, in the desktop app and the fullscreen terminal | `/stockpot corner sous` |
| **Pot**: fills up with your day, the fire is CI, steam means agents are at work | Beside the prompt, in the desktop app and the fullscreen terminal | `/stockpot corner pot` |
| **Meter**: the same in two short lines | Beside the prompt, in the desktop app and the fullscreen terminal | `/stockpot corner meter` |
| **Floating card**: the panel, folded small, over the chat | The desktop app | `/stockpot card` |
| **Row** under the status line you already have | The terminal | `/stockpot rows on` |

`off` turns a band or the corner off.

### The sous

The sous is the corner's default. It is the same one `stockpot sous` shows in a terminal: the mod asks `stockpot sous show --json` for it, tells it how the day and CI stand, and draws what comes back. It blinks now and then, looks worried when a check fails or the day's hours are done, sleeps in the middle of the night, and holds still when the window is not in front or your system asks for less motion. A click on it opens the panel's Kitchen page.

A binary from before the sous has no such command. The mod asks once, and the pot keeps the corner until **Look again** or a new session.

### Beside a status line

Whatever stands beside the prompt makes the footer narrower: this plugin's corner, `/buddy`, or both. A status line command is not told. The mod is, so it writes the footer's real width, in cells, to `GARNISH_FOOTER_COLUMNS` in the session's environment each time it changes, and takes the variable away again when it is unloaded. garnish reads it at its next run, so the rows end where the footer ends. A width under 10 is not passed on.

## The panel

`/stockpot` opens it. It has five pages:

- **Today**: the time so far against your target, how it splits between you and your agents, the last seven days, and what else is waiting.
- **CI**: the failing checks of this branch's pull request, with the step and the error, and a button that hands them to Claude.
- **Agents**: your missions in the cloud, and jobs worth sending an agent on.
- **Kitchen**: the sous, and the commands for the rest of the machine: updates, disk space, backups, firmware, `stockpot pantry` for your Claude Code setup, `stockpot skim` for your repositories.
- **Views**: the table above, as buttons.

The panel reads. The commands on the Kitchen page print a plan and change nothing, and each has a **Copy** button, for your own terminal. Adding `--apply` there runs the plan. The panel never does, and neither does Claude unless you ask. Two buttons change something, and both are yours to press: pausing today's nudges, and setting today back to zero, which asks first.

![The CI page: two failed checks with their errors, and buttons to have Claude or an agent do the work](docs/ci.png)

| Command | |
| --- | --- |
| `/stockpot` | Open the panel |
| `/stockpot ci`, `agents`, `kitchen`, `views` | Open it on that page |
| `/stockpot fix` | Have Claude fix the red CI |
| `/stockpot send [task]` | Write a brief for an agent in the cloud |
| `/stockpot pause` | No more break nudges today |
| `/stockpot week`, `month` | Time reports |
| `/stockpot reset` | Set today back to zero, after asking |
| `/stockpot status` | Everything as text |

## With Spymaster

With [Spymaster](https://github.com/justanotherspy/claude-plugins/tree/main/plugins/spymaster) installed, the two work together:

- When CI goes red, **Send an agent** opens Spymaster with the failure as the brief. You read it, set the spending cap and send it there. Stockpot never sends anything by itself.
- Your missions show on the Agents page and in the views, and the pot steams while one is at work. One that needs you says so.
- **Rehearse a mission** runs Spymaster's free demo.

Without Spymaster everything else works, and the Agents page says how to get it.

## What Claude gets

- **A monitor** that tells Claude about new CI failures and reviews on your pull request, with the log of the step that failed.
- **An MCP server**, `stockpot mcp`, which only reads.
- **A skill**, `kitchen`, so that Claude asks `stockpot` for a failing log before it asks the GitHub API, shows you a command's plan before anything changes, and never adds `--apply` unasked.

Break nudges are for you. They show above the prompt and never reach Claude.

## Time is counted once

The mod hands each event of a session to the binary itself (`stockpot garlic hook <event> --json`), which is how a nudge reaches you and not Claude.

Some Claude Code sessions load a plugin's hook commands and not its mod. For those the plugin also brings five plain hooks. They all run one script, `scripts/hook.sh`, which hands the event to `stockpot hook <event>`.

So that no session does both, the mod writes `STOCKPOT_MOD=1` to the session's environment when it starts, and again above every one of those hooks. The script reads it and steps aside. Where no mod runs, nothing sets it, and the script does the counting. If an event should reach the binary twice all the same, garlic counts a span of time once however often it is told.

## What it runs, and where it looks

The mod runs `stockpot` and nothing else. It relies on four commands, which are named in one file, `lib/binary.ts`:

| Command | For |
| --- | --- |
| `stockpot status --json` | The look: time, CI, pins, the machine |
| `stockpot garlic hook <event> --json` | One event of the session |
| `stockpot shuck monitor stream` | The monitor (`scripts/monitor.sh`) |
| `stockpot mcp` | The MCP server (`.mcp.json`) |

Anything else it asks for it can do without: an older binary costs a drawing or a button, never the session.

It reads local numbers every 15 seconds and asks GitHub about CI every 5 minutes, or when you press the button. The monitor looks at GitHub more often while a run is going. Your time stays in `~/.garlic`, where garlic keeps it. A session with nobody at the keyboard, such as `claude -p`, gets no views and no timer.

It has been used by eye in a terminal on Linux. The desktop app, VS Code and the mobile app are covered by the tests in `tests/`, not by eye yet.

## Work on it

From the top of the stockpot repository:

```
just plugin-check
```

That runs `claude plugin validate --strict plugins/stockpot`, `claude plugin test plugins/stockpot`, `shellcheck` over the plugin's scripts, and `tests/wiring.sh`, which holds the files a test cannot read (the manifest, `.mcp.json`, the scripts, the hooks, the skill) to `lib/binary.ts` and to one another. It needs Claude Code 2.1.347 or later, `shellcheck` and `jq`, says which of them is missing, and gives `claude` a temporary config directory, so your own is not touched. It is not part of `just check`.

To use the plugin from a checkout:

```
claude --plugin-dir plugins/stockpot
```

The hooks are in `hooks/`, plain functions in `lib/`, and `types/index.d.ts` is the contract for what the mod keeps.
