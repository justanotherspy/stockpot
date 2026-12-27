/**
 * Every command of the `stockpot` binary this plugin runs, in one place. Pure.
 *
 * The plugin reaches users at the merge, before the next release of the binary,
 * so it has to work with the binary people already have. Four commands carry
 * it, and they may not change under it:
 *
 *     stockpot status --json                 the look: time, CI, pins, the machine
 *     stockpot garlic hook <event> --json    one event of the session, counted once
 *     stockpot shuck monitor stream          the monitor (scripts/monitor.sh)
 *     stockpot mcp                           the MCP server (.mcp.json)
 *
 * `tests/stockpot.test.tsx` holds this file to those words, and
 * `tests/wiring.sh` holds the files that cannot import it (the monitor's
 * script, `.mcp.json`, the hook script, the skill) to it. Everything under
 * `EXTRAS` is asked for and done without: an older binary that lacks one costs
 * a drawing or a button, never the session.
 */

export const BINARY = 'stockpot'

/** One event of the session, as garlic's hook names it. */
export type SessionEvent = 'session-start' | 'prompt' | 'stop' | 'session-end' | 'tick'

/** What the plugin relies on. Arguments only: the binary's name goes in front. */
export const RELIES_ON = {
  /** `--dir <cwd>` picks the tree, `--offline` leaves GitHub and the mail alone. */
  status: ['status', '--json'],
  hook: (event: SessionEvent): string[] => ['garlic', 'hook', event, '--json'],
  monitor: ['shuck', 'monitor', 'stream'],
  mcp: ['mcp'],
} as const

/** What it asks for and does without. */
export const EXTRAS = {
  /** Tells the monitor which tree the session is in, and to look again after a push. */
  follow: (event: 'watch' | 'post-tool-use'): string[] => ['hook', event],
  /** The companion beside the prompt. Reads only. A binary without a sous answers with an error, and the pot stands in. */
  sous: ['sous', 'show', '--json'],
  /** The person's own press: no more nudges today, or nudges again. */
  pause: ['garlic', 'ignore'],
  /** A report for the panel: `--week` or `--month`. */
  report: (span: '--week' | '--month'): string[] => ['garlic', 'status', span],
  /** The person's own press, after the panel asked: today back to zero. */
  reset: ['garlic', 'reset', '-y'],
} as const

/**
 * What a hook command of the plugin finds in its environment while the mod is
 * counting. `scripts/hook.sh` steps aside when it is set, so an event is handed
 * to the binary once. The mod has to spell the name itself where it sets it
 * (`$.env.set` takes a literal); a test holds the two and the script together.
 */
export const MOD_COUNTS = 'STOCKPOT_MOD'

/**
 * The footer's real width, for the status line (garnish reads it as
 * `GARNISH_FOOTER_COLUMNS`): a whole number of at least `FOOTER_LEAST` counts,
 * anything else is ignored there.
 */
export const FOOTER_COLUMNS = 'GARNISH_FOOTER_COLUMNS'
export const FOOTER_LEAST = 10

/** Commands the panel and the skill name for the person to run. Each prints its plan and changes nothing. */
export const PLANS = {
  update: 'stockpot restock --plan',
  disk: 'stockpot restock --clean --plan',
  backup: 'stockpot freeze --plan',
  restore: 'stockpot thaw --plan',
  firmware: 'stockpot stove --plan',
  pantry: 'stockpot pantry',
  skim: 'stockpot skim',
  sous: 'stockpot sous',
} as const

/** The flag that turns a plan into the change. The plugin never passes it. */
export const APPLY = '--apply'
