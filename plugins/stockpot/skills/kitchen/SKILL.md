---
name: kitchen
description: Use the stockpot CLI for failing CI logs, PR reviews, security alerts, SHA-pinning GitHub Actions, time spent in Claude Code today, what Claude Code is set up with (plugins, skills, hooks, MCP servers), the state of the user's repositories and pull requests, and what the machine's toolchain, firmware, backup and disk still need. Use before raw GitHub API calls when CI fails, when the user asks how long they have been working, and before changing any Claude Code setting by hand.
---

# The stockpot CLI

One binary with several tools inside. The first word picks the tool.

## Looking

These only read. Run them freely.

| Question | Command |
| --- | --- |
| Where does everything stand? | `stockpot status` (`--json` for data) |
| Why is CI red? | `stockpot shuck logs` (the PR of this branch), or `stockpot shuck logs owner/repo 42` |
| What did reviewers say? | `stockpot shuck reviews` |
| Which workflow actions are not pinned? | `stockpot shuck pins` |
| What is the SHA pin for an action? | `stockpot shuck action actions/checkout` |
| Open security alerts? | `stockpot shuck security owner/repo` |
| How long today? | `stockpot garlic status` (`--week`, `--month`) |
| What is Claude Code set up with? | `stockpot pantry` (then `plugins`, `skills`, `hooks`, `mcp`, `settings`, `doctor`) |
| Which repositories need the user? | `stockpot skim` (then `updates`, `prs`, `pr 42`, `secure`, `renovate`) |
| Is the wiring sound? | `stockpot doctor` |
| Who is the sous? | `stockpot sous` |

- After a push, do not poll. The monitor reports the next CI failure on its own, with the failing step's log in it. A pull request this branch does not imply is added with `stockpot shuck monitor watch owner/repo 42`.
- `stockpot` on its own opens a full screen for the user. You want `stockpot status`.
- `stockpot pantry` and `stockpot skim` need a recent stockpot. If the binary says it does not know the command, say so and carry on without it.

## Changing: the plan first

Every command that changes something prints its plan and stops. The plan says what would be done and changes nothing. `--apply` carries it out.

| What would happen if | The plan |
| --- | --- |
| the tools were updated? | `stockpot restock --plan` |
| the disk were cleaned up? | `stockpot restock --clean --plan` |
| a backup ran? | `stockpot freeze --plan` |
| a backup were restored? | `stockpot thaw --plan` (`stockpot thaw --list` shows what there is) |
| the firmware were updated? | `stockpot stove --plan` |
| a plugin, a hook, an MCP server or the status line changed? | `stockpot pantry enable name@marketplace`, and likewise `disable`, `install`, `update`, `uninstall`, `marketplace add`, `marketplace remove`, `mcp enable`, `mcp disable`, `mcp remove`, `hooks off`, `hooks on`, `hook remove`, `statusline set`, `statusline clear` |
| the ready updates were merged? | `stockpot skim updates --merge-ready` |
| a pull request were approved, merged or commented on? | `stockpot skim pr 42 --approve`, `--merge`, `--comment TEXT` |
| a repository's security settings were fixed? | `stockpot skim secure --fix` |

The rules, in this order:

1. Run the plan, read it, and show the user what it says.
2. Never run `--apply` unasked. The user says to carry out this plan, in so many words, or runs it themselves. A yes to one plan is a yes to that plan only: after anything changed, plan again.
3. Always write `--plan` on `restock`, `freeze`, `thaw` and `stove`. A newer stockpot plans by default, but an older one takes the bare command as the go-ahead, and you cannot tell which is installed.
4. `stockpot freeze` and `stockpot thaw` need a passphrase. Never ask for it, never put it on a command line, and never print it.
5. `stockpot restock --apply` installs software and may ask for sudo, `stockpot stove --apply` writes firmware, and the `skim` changes write to GitHub. These are the user's to run in their own terminal unless they hand them to you plainly.

Two commands change something without a plan, and are the user's too:

- `stockpot garlic reset` throws away today's time. Run it only when asked.
- `stockpot garlic ignore` stops the break nudges for today.

## The panel and the sous

- The user sees the same numbers in the panel, `/stockpot`. Only they can open it. Its Kitchen page names these plan commands and never runs one.
- A break nudge there is for the user. Do not bring it up or slow down because of it.
- The sous beside the prompt is the user's own companion, made for their machine. `stockpot sous` shows its card. Its name, hat and colour are the user's to choose (`stockpot sous name`, `wear`, `colour`), so change them only when asked.
