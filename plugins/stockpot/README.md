# Stockpot

Your day, your CI and your cloud agents on one stove, inside Claude Code.

This is the Claude Code side of [stockpot](https://github.com/justanotherspy/stockpot), the one binary that holds garlic, garnish, shuck, dead-drop, and a Pop!_OS laptop's updates (`restock`), backups (`freeze`) and firmware (`stove`). It is a mod, so it draws its own panel and its own status views. They need no `statusLine` setting, and they show in the desktop app as well as in the terminal.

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

## Use it for real

Put the binary on your `PATH`:

```
cargo install --locked --git https://github.com/justanotherspy/stockpot stockpot
```

Then open `/stockpot` and press **Look again**, or start a new session. Outside Claude Code, `stockpot` in a terminal opens a screen of its own with a tab for every tool. For CI, the binary uses `GITHUB_TOKEN`, `GH_TOKEN` or your `gh` sign-in.

If you use the `garlic` or `shuck` plugins, turn them off: this one does their work, and with both you get two bands and two monitors. If you ran `stockpot setup` before, run it again, and it takes out the hooks that this plugin now brings.

## The views

Pick them on the panel's **Views** page, with a command, or in the plugin's options. A choice you make in the panel holds for later sessions, until you change the options.

| View | Where it shows | Command |
| --- | --- | --- |
| **Line**: everything in one row | Above the prompt, in every app | `/stockpot band line` |
| **Tickets**: a small card for each thing | Above the prompt, in every app | `/stockpot band tickets` |
| **Gauges**: bars for the day and who used it | Above the prompt, in every app | `/stockpot band gauges` |
| **Alerts only**: nothing, until CI is red or an agent needs you | Above the prompt, in every app | `/stockpot band alerts` |
| **Pot**: fills up with your day, the fire is CI, steam means agents are at work | Beside the prompt, in the desktop app and the fullscreen terminal | `/stockpot corner pot` |
| **Meter**: the same in two short lines | Beside the prompt, in the desktop app and the fullscreen terminal | `/stockpot corner meter` |
| **Floating card**: the panel, folded small, over the chat | The desktop app | `/stockpot card` |
| **Row** under the status line you already have | The terminal | `/stockpot rows on` |

`off` turns a band or the corner off.

## The panel

`/stockpot` opens it. It has four pages:

- **Today**: the time so far against your target, how it splits between you and your agents, the last seven days, and what else is waiting.
- **CI**: the failing checks of this branch's pull request, with the step and the error, and a button that hands them to Claude.
- **Agents**: your missions in the cloud, and jobs worth sending an agent on.
- **Views**: the table above, as buttons.

![The CI page: two failed checks with their errors, and buttons to have Claude or an agent do the work](docs/ci.png)

| Command | |
| --- | --- |
| `/stockpot` | Open the panel |
| `/stockpot ci`, `agents`, `views` | Open it on that page |
| `/stockpot fix` | Have Claude fix the red CI |
| `/stockpot send [task]` | Write a brief for an agent in the cloud |
| `/stockpot pause` | No more break nudges today |
| `/stockpot week`, `month` | Time reports |
| `/stockpot reset` | Set today back to zero, after asking |
| `/stockpot status` | Everything as text |

## With Spymaster

With [Spymaster](../spymaster) installed, the two work together:

- When CI goes red, **Send an agent** opens Spymaster with the failure as the brief. You read it, set the spending cap and send it there. Stockpot never sends anything by itself.
- Your missions show on the Agents page and in the views, and the pot steams while one is at work. One that needs you says so.
- **Rehearse a mission** runs Spymaster's free demo.

Without Spymaster everything else works, and the Agents page says how to get it.

## What Claude gets

- **A monitor** that tells Claude about new CI failures and reviews on your pull request, with the log of the step that failed.
- **An MCP server**, `stockpot mcp`, which only reads.
- **A skill**, so that Claude asks `stockpot` for a failing log before it asks the GitHub API.

Break nudges are for you. They show above the prompt and never reach Claude.

## What it runs, and where it looks

The mod runs `stockpot` and nothing else. It reads local numbers every 15 seconds and asks GitHub about CI every 5 minutes, or when you press the button. The monitor looks at GitHub more often while a run is going. Your time stays in `~/.garlic`, where garlic keeps it. A session with nobody at the keyboard, such as `claude -p`, tracks nothing.

It has been used by eye in a terminal on Linux. The desktop app, VS Code and the mobile app are covered by the tests in `tests/`, not by eye yet.

## Work on it

```
claude --plugin-dir plugins/stockpot
claude plugin test plugins/stockpot
claude plugin validate --strict plugins/stockpot
```

The hooks are in `hooks/`, plain functions in `lib/`, and `types/index.d.ts` is the contract for what the mod keeps.
