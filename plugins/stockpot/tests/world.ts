/** What stands for the engine and the `stockpot` binary beneath the mod. */

import type { On, UiPane } from 'claude-code'
import { mock } from 'claude-code/testing'

export const NOW = Date.parse('2026-01-01T09:00:00Z')

export const PANE = {
  plugin: 'stockpot',
  component: 'Pane',
  requestId: 'stockpot',
  props: { title: 'Stockpot', isFocused: true, bodyColumns: 62, placement: 'dock', scroll: { offset: 0, bodyRows: 40 }, view: {} },
} as const

export const BAND = {
  plugin: 'stockpot',
  component: 'AbovePrompt',
  props: { hasSurvey: false, isCollapsed: false, isWorking: false, maxRows: 10, bodyColumns: 110, scroll: { offset: 0, bodyRows: 9 }, view: {} },
} as const

export const CORNER = {
  plugin: 'stockpot',
  component: 'BesidePrompt',
  props: { maxColumns: 40, floatRows: 10, floatColumns: 100, isWorking: false, view: {} },
} as const

/** What `stockpot status --json` prints, with what a test wants different. */
export const status = (more: { time?: object; ci?: object; [key: string]: unknown } = {}) => {
  const { time, ci, ...rest } = more
  return {
    time: {
      minutes: 95.6, target_minutes: 240, next_nudge_minutes: 120, only_you: 30, both: 25.6, only_agents: 40, agents_running: 1, nudges_paused: false,
      week: [{ date: '2025-12-31', minutes: 200 }, { date: '2026-01-01', minutes: 95.6 }],
      ...time,
    },
    ci: { verdict: 'passing', target: 'acme/bakery#7', title: 'Order ahead', url: 'https://github.com/acme/bakery/pull/7', failed: [], running: 0, ...ci },
    pins: { total: 4, unpinned: 0 },
    toolchain: { due: [], missing: 0 },
    mail: {},
    drops: { queued: 0, dead: 0 },
    ...rest,
  }
}

/** The status line's site, as the terminal asks for it. */
export const STATUS = {
  plugin: 'stockpot',
  component: 'StatusLine',
  props: { text: 'main 2h 10m', isManaged: false, isWorking: false, maxRows: 5, columns: 103 },
} as const

const drawn = (eyes: string) => ['    ___    ', `  .(${eyes}).  `, '  |  ~  |  ', "  `-----'  "]

/** What `stockpot sous show --json` prints, as far as the mod reads it, with what a test wants different. */
export const sous = (more: object = {}) => ({
  name: 'Biscuit',
  species: 'kettle',
  kind: 'a common kettle',
  colour: 'basil',
  mood: 'steady',
  why: 'nothing needs you',
  line: 'All quiet on the stove.',
  frames: { idle: drawn('o o'), blink: drawn('- -'), happy: drawn('^ ^'), worried: drawn('o O'), asleep: drawn('- -'), snore: drawn('-o-') },
  ...more,
})

export const RED = {
  verdict: 'failing',
  failed: [{ name: 'test', steps: ['Run the tests'], error: 'expected 3 croissants, found 2' }],
}

export type World = {
  clock: ReturnType<typeof mock.clock>
  store: Map<string, unknown>
  /** What the binary was asked, without its own name, and whether the module had said by then that it counts. */
  ran: { argv: string; stdin: string | undefined; counted: boolean }[]
  /** There is a binary. */
  hasBinary: boolean
  /** Its sous, or null for a binary from before there was one. */
  sous: object | null
  /** The environment the module left for what starts after it. */
  env: Map<string, string>
  /** Every time it set or took away a variable there. */
  envSets: { name: string; value: string | undefined }[]
  /** The engine refuses to change the environment. */
  refusesEnv: boolean
  /** What was put on the clipboard. */
  copied: string[]
  near: object
  far: object
  nudge: object | null
  /** What Spymaster holds, as its state has it. */
  missions: unknown
  hasSpymaster: boolean
  opened: { id: string; placement?: string }[]
  isPlaced: boolean
  surfaces: string[]
  toasts: string[]
  prompts: string[]
  commands: string[]
  /** Whether the panel holds the keys. */
  isFocused: boolean
  closed: string[]
  /** The state that went with the conversation, until it is written again. */
  forgotten: Set<string>
}

export function world(on: On, more: Partial<World> = {}): World {
  const clock = mock.clock(on, { now: NOW })
  const it: World = {
    clock, store: new Map(), ran: [], hasBinary: true, sous: sous(), env: new Map(), envSets: [], refusesEnv: false, copied: [],
    near: status(), far: status(), nudge: null, missions: undefined, hasSpymaster: false,
    opened: [], isPlaced: true, surfaces: ['terminal'], toasts: [], prompts: [], commands: [], isFocused: false, closed: [], forgotten: new Set(), ...more,
  }
  on('session.start', (_, e) => ({ cwd: e.cwd }))
  on('session.end', (_, e) => ({ sessionId: e.sessionId }))
  on('session.attach', (_, e) => ({ clientId: e.clientId }))
  on('session.id', () => ({ value: 'window-1' }))
  on('session.cwd', () => ({ value: '/work/bakery' }))
  on('session.surfaces', () => ({ value: it.surfaces as never }))
  on('command.register', (_, e) => ({ value: { command: e.name } }))
  on('command.list', () => ({ value: (it.hasSpymaster ? [{ name: 'spymaster' }] : []) as never }))
  on('command.run', { command: 'spymaster' }, (_, e) => (it.commands.push(e.args ?? ''), {}))
  on('ui.open', (_, e) => {
    it.opened.push({ id: e.id, ...(typeof e.placement === 'string' ? { placement: e.placement } : {}) })
    return { value: it.isPlaced ? { isPlaced: true } : { isPlaced: false, reason: 'no-surface' } }
  })
  on('ui.close', (_, e) => (it.closed.push(e.id), { value: undefined }))
  on('ui.panes', () => ({ value: it.opened.map((one): UiPane => ({ id: one.id, title: '', isShown: true, isFocused: it.isFocused, isPlaced: true })) }))
  on('ui.toast', (_, e) => (it.toasts.push(e.text), { value: undefined }))
  on('ui.copy', (_, e) => (it.copied.push(e.text), { value: { isCopied: true } }))
  on('env.set', (_, e) => {
    it.envSets.push({ name: e.name, value: e.value })
    if (it.refusesEnv) return { value: { deny: 'not in this session' } }
    if (e.value === undefined) it.env.delete(e.name)
    else it.env.set(e.name, e.value)
    return { value: {} }
  })
  on('prompt.submit', (_, e) => (it.prompts.push(e.text), { text: e.text }))
  // What sits beneath the module on each classic event: the plugin's own hook commands, which answer nothing.
  on('classic.SessionStart', () => ({}))
  on('classic.UserPromptSubmit', () => ({}))
  on('classic.Stop', () => ({}))
  on('classic.SessionEnd', () => ({}))
  on('classic.PostToolUse', () => ({}))
  on('store.get', (_, e) => ({ value: it.store.get(e.key), version: 0 }))
  on('store.set', (_, e) => (it.store.set(e.key, JSON.parse(JSON.stringify(e.value))), { value: { isSet: true, version: 1 } }))
  on('state.get', async (_, e, next) => (String(e.plugin) === 'spymaster' ? { value: { value: it.missions, version: 1 } as never } : it.forgotten.has(String(e.key)) ? { value: { value: undefined, version: 2 } as never } : next(e)))
  on('state.set', async (_, e, next) => (it.forgotten.delete(String(e.key)), next(e)))
  on('process.run', (_, e) => {
    const [program, ...argv] = e.argv
    if (program !== 'stockpot') throw new Error(`Nothing else should run: ${e.argv.join(' ')}`)
    it.ran.push({ argv: argv.join(' '), stdin: e.init?.stdin as string | undefined, counted: it.env.get('STOCKPOT_MOD') === '1' })
    if (!it.hasBinary) throw new Error('spawn stockpot ENOENT')
    if (argv[0] === 'sous' && it.sous === null) return { value: { exitCode: 2, stdout: '', stderr: "error: unrecognized subcommand 'sous'" } as never }
    const printed =
      argv[0] === 'status' ? JSON.stringify(argv.includes('--offline') ? it.near : it.far)
      : argv[0] === 'sous' ? JSON.stringify(it.sous)
      : argv[1] === 'hook' ? JSON.stringify({ event: argv[2], version: '0.4.0', nudge: it.nudge })
      : argv[1] === 'ignore' ? 'Nudges are paused for today.'
      : argv[1] === 'status' ? 'Mon 2h 00m\nTue 1h 00m'
      : ''
    return { value: { exitCode: 0, stdout: printed, stderr: '' } as never }
  })
  return it
}
