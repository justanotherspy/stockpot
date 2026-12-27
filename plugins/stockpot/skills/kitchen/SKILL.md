---
name: kitchen
description: Use the stockpot CLI for failing CI logs, PR reviews, security alerts, SHA-pinning GitHub Actions, time spent in Claude Code today, and what the machine's toolchain, firmware and disk still need. Use before raw GitHub API calls when CI fails, and when the user asks how long they have been working.
---

# The stockpot CLI

One binary with several tools inside. The first word picks the tool.

| Question | Command |
| --- | --- |
| Where does everything stand? | `stockpot status` (`--json` for data) |
| Why is CI red? | `stockpot shuck logs` (the PR of this branch), or `stockpot shuck logs owner/repo 42` |
| What did reviewers say? | `stockpot shuck reviews` |
| Which workflow actions are not pinned? | `stockpot shuck pins` |
| What is the SHA pin for an action? | `stockpot shuck action actions/checkout` |
| Open security alerts? | `stockpot shuck security owner/repo` |
| How long today? | `stockpot garlic status` |
| What would the toolchain update do? | `stockpot restock --plan` |
| What takes up disk space? | `stockpot restock --clean --plan` |
| Which firmware updates wait? | `stockpot stove` |
| What would a backup hold? | `stockpot freeze --plan` |

- After a push, do not poll. The monitor reports the next CI failure on its own, with the failing step's log in it. A pull request this branch does not imply is added with `stockpot shuck monitor watch owner/repo 42`.
- These change the machine, so they are the user's to run, not yours: `stockpot restock` without `--plan` (installs software, may ask for sudo, and removes things with `--clean`), `stockpot freeze` and `stockpot thaw` without `--plan`, and `stockpot stove --apply`.
- `stockpot` on its own opens a full screen for the user. You want `stockpot status`.
- `stockpot garlic reset` throws away today's time. Run it only when asked.
- The user sees the same numbers in the panel, `/stockpot`. Only they can open it.
- A break nudge there is for the user. Do not bring it up or slow down because of it.
