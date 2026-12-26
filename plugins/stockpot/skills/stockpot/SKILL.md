---
name: stockpot
description: Use the stockpot CLI for failing CI logs, PR reviews, security alerts, SHA-pinning GitHub Actions, time spent in Claude Code today, and what the machine's toolchain still needs. Use before raw GitHub API calls when CI fails, and when the user asks how long they have been working.
---

# stockpot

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
| Is there a recent backup? | `stockpot doctor` |
| Which firmware updates are waiting? | `stockpot stove` |
| What would the toolchain update do? | `stockpot restock --plan` (Pop!_OS only) |

- `stockpot` alone opens a screen for people when it has a terminal. Use
  `stockpot status`.
- After a push, do not poll. The monitor reports the next CI failure on its own,
  with the failing step's log in it. A pull request this branch does not imply is
  added with `stockpot shuck monitor watch owner/repo 42`.
- `stockpot restock` without `--plan` installs software and may ask for sudo. It is
  the user's to run, not yours.
- `stockpot freeze`, `stockpot thaw` and `stockpot stove --apply` are the user's to run:
  they need a passphrase, or change firmware. Never ask for the passphrase.
- `stockpot garlic reset` throws away today's time. Only when asked.
