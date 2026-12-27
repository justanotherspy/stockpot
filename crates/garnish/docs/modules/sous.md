# `sous`

The machine's sous: its face, and a line when the session is strained.

The sous is stockpot's companion, one to a machine: its species comes from a hash of the machine's id, and its name, colour, eyes and manner are what `stockpot sous` keeps. Here it shows its face and reacts to what the payload says: a rate limit (five-hour or seven-day) at 90% or more, the context window at 80% or more, or a session three hours long weigh on it, in that order; otherwise it is asleep before 06:00 and in the mood of the hour after. Every line it can say is written out in the `sous` crate, 44 cells at most; a sous whose manner is `quiet` says nothing. The tick starts no program for it and reads two small files at most once: the machine's id (`SOUS_SEED` stands in for it, and is the only way to have a sous here on macOS, where the id would take a program to ask for) and `sous.json` in stockpot's configuration directory. The id and its hash are never shown or kept. `stockpot line` shows the same sous at the end of the row it adds, with this table's `say`, `show_name` and `own_color`: `enabled = false` here takes it out of that row too, and a config that places the module shows it once, where it is placed. The samples below are of a sample sous, not this machine's.

**Sources:** `/etc/machine-id (or SOUS_SEED; hashed, never kept)`, `~/.config/stockpot/sous.json`, `context_window.used_percentage`, `cost.total_duration_ms`, `rate_limits.five_hour.used_percentage`, `rate_limits.seven_day.used_percentage`

**Refresh:** every tick, nothing cached

## Presets

| preset | render |
|---|---|
| `minimal` | `<o~o>` |
| `default` | `<o~o> Not much room left in the pan.` |
| `full` | `<o~o> Roux Not much room left in the pan.` |

## Icon sets (default preset)

| icons | render |
|---|---|
| `nerd` | `<o~o> Not much room left in the pan.` |
| `unicode` | `<o~o> Not much room left in the pan.` |
| `emoji` | `<o~o> Not much room left in the pan.` |
| `ascii` | `<o~o> Not much room left in the pan.` |

## Options

`[modules.sous]`

| key | type | minimal | default | full | description |
|---|---|---|---|---|---|
| `enabled` | bool | `true` | `true` | `true` | Render this module. |
| `preset` | `minimal` \| `default` \| `full` | — | — | — | Which preset the options below default to. |
| `refresh` | `0` | `0` | `0` | `0` | This module renders from the payload every tick; any value but 0 is reported. |
| `hide` | list of `empty` | `[]` | `[]` | `[]` | States that hide the module: `empty` is what `hide_when_empty` hides, and the two combine. |
| `label` | string ≤ 4096 chars | `""` | `""` | `""` | Dim text before the value. |
| `prefix` | string ≤ 4096 chars | `""` | `""` | `""` | Text before the module. |
| `suffix` | string ≤ 4096 chars | `""` | `""` | `""` | Text after the module. |
| `hide_when_empty` | bool | `true` | `true` | `true` | Hide the module when it has nothing to show (else a dim `–`, `-` in the ascii set). |
| `max_width` | integer ≤ 1024 | `0` | `0` | `0` | Cut the whole module (label, prefix and suffix included) to this many cells with `…`, before alignment and before the line is cut; 0 = unlimited. |
| `say` | `never` \| `strained` \| `always` | `"never"` | `"strained"` | `"always"` | When its line follows the face: `never`; `strained`, only while a rate limit, the context window or the session's length weighs on it; or `always`, the mood's line the rest of the time. |
| `show_name` | bool | `false` | `false` | `true` | Show its name after the face. |
| `own_color` | bool | `true` | `true` | `true` | Draw the face in the colour chosen with `stockpot sous`, as one of the terminal's 16 colours (`cream` is the `face` colour). Off, the face is the `face` colour. |

## Colors

`[modules.sous.colors]` — a theme role or a literal color (`red`, `208`, `#ff8800`).

| key | default | description |
|---|---|---|
| `face` | `accent` | The face, with `own_color` off or for a `cream` sous. |
| `name` | `text` | Its name. |
| `line` | `muted` | The line of a mood. |
| `strained` | `warn` | The line while the session is strained. |
