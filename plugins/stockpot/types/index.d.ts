/** What the stockpot mod keeps in `$.state`, and the shapes the rest of it shares. */

export type Verdict = 'passing' | 'failing' | 'running' | 'unknown'

export type FailedJob = { name: string; steps: string[]; error?: string }

export type StockpotCi = {
  verdict: Verdict
  /** `owner/repo#12`. */
  target?: string
  title?: string
  url?: string
  failed: FailedJob[]
  running: number
  /** Why the verdict is unknown, or what else there is to say. */
  note?: string
}

/** One look at everything `stockpot status --json` reports. Times are minutes. */
export type StockpotLook = {
  minutes: number
  target?: number
  nextNudge?: number
  onlyYou: number
  both: number
  onlyAgents: number
  agentsRunning: number
  isPaused: boolean
  /** The last seven days, oldest first, today last. */
  week: { date: string; minutes: number }[]
  ci: StockpotCi
  pins: { total: number; unpinned: number }
  toolchain: { due: string[]; missing: number; note?: string }
  /** Firmware updates that wait, and the last backup. Older binaries do not say. */
  laptop?: { firmware: number; urgent: number; isBackedUp: boolean; backup?: string }
  mail: { unseen?: number; note?: string }
  drops: { queued: number; dead: number }
}

export type StockpotNudge = { message: string; isFinal: boolean; at: number }

/** Where the status shows, and how. */
export type StockpotViews = {
  band: 'line' | 'tickets' | 'gauges' | 'alerts' | 'off'
  corner: 'sous' | 'pot' | 'meter' | 'off'
  card: boolean
  rows: boolean
}

export type StockpotPage = 'today' | 'ci' | 'agents' | 'kitchen' | 'views' | 'report' | 'reset'

/** The ways a sous is drawn, as `stockpot sous show --json` names them. */
export type SousFrame = 'idle' | 'blink' | 'happy' | 'worried' | 'asleep' | 'snore'

/** How a sous feels about the day. The binary decides; the mod only draws it. */
export type SousMood = 'asleep' | 'alarmed' | 'spent' | 'uneasy' | 'glad' | 'peckish' | 'proud' | 'fresh' | 'steady'

export type SousColour = 'paprika' | 'saffron' | 'basil' | 'mint' | 'blueberry' | 'plum' | 'rhubarb' | 'cream'

/** This machine's companion, as far as the mod draws it. */
export type StockpotSous = {
  name: string
  /** What it is, in a word or two: "a kettle". */
  kind: string
  colour: SousColour
  mood: SousMood
  /** Why it feels that way, in a few words. */
  why: string
  /** What it has to say for now. May be empty. */
  line: string
  /** Four rows of eleven columns for each way it is drawn. */
  frames: Record<SousFrame, string[]>
}

/** The part of a Spymaster mission that stockpot shows. Spymaster owns the rest. */
export type FieldAgent = {
  id: string
  codename: string
  title: string
  status: 'running' | 'needs-you' | 'done' | 'stopped' | 'capped' | 'failed'
  spentCents: number
  capCents?: number
  startedAt: number
  endedAt?: number
  isRead?: boolean
  isTraining?: boolean
}

declare module 'claude-code' {
  interface PluginState {
    stockpot: {
      look: Shaped<StockpotLook | null>
      /** The companion, when the binary has one. */
      sous: Shaped<StockpotSous | null>
      views: Shaped<StockpotViews | null>
      page: StockpotPage
      nudge: Shaped<StockpotNudge | null>
      /** A report the binary printed, for its page. */
      report: Shaped<{ title: string; text: string } | null>
      /** Why nothing is being tracked, when nothing is. */
      problem: string | null
      /** What is going on right now, in a few words. */
      busy: string | null
      /** The red CI the person has waved away, by what failed. */
      waved: string | null
      /** The sample data is on show. */
      isDemo: boolean
      /** Spymaster is there to send agents. */
      hasSpymaster: boolean
    }
  }
}
