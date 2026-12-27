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
  corner: 'pot' | 'meter' | 'off'
  card: boolean
  rows: boolean
}

export type StockpotPage = 'today' | 'ci' | 'agents' | 'views' | 'report' | 'reset'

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
