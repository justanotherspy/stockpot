/**
 * Keeps the look current. The `stockpot` binary does the accounting and the
 * watching; this hands it the session's events and asks it how things stand.
 */

import type { Timer } from 'claude-code'

import type { StockpotLook, StockpotViews } from '../types'
import { BINARY, EXTRAS, RELIES_ON, type SessionEvent } from '../lib/binary.ts'
import { leavesOpen, onTopOf, readLook, readNudge } from '../lib/look.ts'
import { readSous, sousFacts } from '../lib/sous.ts'
import { number, redKey } from '../lib/words.ts'
import { editTaken, readHasSpymaster, readSousTaken, readTaken, setHasSpymaster, setNudge, setProblem, setSous, type Engine } from './state.ts'

export const INSTALL = 'cargo install --locked --git https://github.com/justanotherspy/stockpot stockpot'
export const MISSING = 'The stockpot binary is not on your PATH, so nothing is tracked.'

/** A look without the network takes a few milliseconds, so it can be taken often. */
const GO_ON_MS = 500
const LOOK_MS = 15_000
/** How many of those go by before the time is booked again and a nudge may come. */
const LOOKS_A_TICK = 4
const ASK_EVERY_MS = 5 * 60_000
const ASK_AGAIN_MS = 45_000
/** The sous is asked again this often while nothing else changed: its mood follows the hour and the minutes too. */
const SOUS_EVERY_MS = 60_000

/** From the options: what the person wants shown and told. */
export const wishes: { nudges: boolean; views: StockpotViews } = {
  nudges: true,
  views: { band: 'line', corner: 'sous', card: false, rows: false },
}

// The module's own memory starts over on a reload, which is the moment to look
// for the binary again.
let isOff = false
let timer: Timer | undefined
let looks = 0
let askedAt = 0
let taking: Promise<void> | undefined
/** The binary here answered that it has no sous. It is not asked again until someone looks for it. */
let hasNoSous = false
let sousAsked = ''
let sousAt = 0

type Ran = { exitCode: number; stdout: string; stderr: string }

/** Runs the binary. Null when there is none, and undefined when it could not finish. */
export async function run($: Engine, argv: readonly string[], { stdin, timeoutMs = 5_000 }: { stdin?: string; timeoutMs?: number } = {}): Promise<Ran | null | undefined> {
  try {
    const { exitCode, stdout, stderr } = await $.process.run([BINARY, ...argv], { timeoutMs, ...(stdin === undefined ? {} : { stdin }) })
    return { exitCode: exitCode ?? 1, stdout, stderr }
  } catch (error) {
    // A child that runs too long is stopped and rejects too. Anything else means it never started.
    return /time(d)? ?-?out|timeoutMs|abort/i.test(String(error)) ? undefined : null
  }
}

/** Stops for this session and says why, once a day at most. */
async function turnOff($: Engine): Promise<void> {
  isOff = true
  timer?.cancel()
  timer = undefined
  await setProblem($, MISSING)
  const today = new Date(await $.clock.now()).toISOString().slice(0, 10)
  if ((await $.store.get('toldOn')) === today) return
  await $.store.set('toldOn', today)
  $.ui.toast(`${MISSING} /stockpot says how to get it, and /stockpot demo shows what it does.`, { timeoutMs: 12_000 })
}

/** Hands the binary one event of the session. Never throws: no session may be worse off for this mod. */
export async function track($: Engine, event: SessionEvent): Promise<void> {
  if (isOff) return
  try {
    const stdin = JSON.stringify({ session_id: await $.session.id(), cwd: await $.session.cwd() })
    const ran = await run($, RELIES_ON.hook(event), { stdin })
    if (ran === null) return await turnOff($)
    const nudge = ran?.exitCode === 0 ? readNudge(ran.stdout, await $.clock.now()) : null
    if (nudge && wishes.nudges) await setNudge($, nudge)
  } catch {
    // The last good look stands.
  }
}

/** Tells the monitor which tree the session is in, and that a push may have happened. */
export async function follow($: Engine, event: 'watch' | 'post-tool-use', payload: unknown): Promise<void> {
  if (isOff) return
  await run($, EXTRAS.follow(event), { stdin: JSON.stringify(payload) }).catch(() => {})
}

/** Looks for a sous again: someone may have just got a binary that has one. */
export function lookForSous(): void {
  hasNoSous = false
  sousAsked = ''
}

/**
 * Asks the binary how its sous takes the day. The command only reads. A binary
 * without a sous answers with an error once, and the pot stands in from then on.
 */
async function meetSous($: Engine): Promise<void> {
  if (isOff || hasNoSous) return
  const facts = sousFacts(await readTaken($))
  if (!facts.length) return
  // The minutes move all day long. What else it is told decides whether to ask at once.
  const asked = facts.filter((_, at) => facts[at - 1] !== '--worked').join(' ')
  const at = await $.clock.now()
  if (asked === sousAsked && at - sousAt < SOUS_EVERY_MS) return
  sousAsked = asked
  sousAt = at
  const ran = await run($, [...EXTRAS.sous, ...facts])
  if (ran === null) return turnOff($)
  // Too slow this once: the last one stands.
  if (ran === undefined) return
  const now = ran.exitCode === 0 ? readSous(ran.stdout) : null
  if (!now) hasNoSous = true
  // Every write draws the readers again, so one that changes nothing is left out.
  if (JSON.stringify(await readSousTaken($)) !== JSON.stringify(now)) await setSous($, now)
}

const drawn = (look: StockpotLook | null) =>
  look && JSON.stringify({ ...look, ...Object.fromEntries((['minutes', 'onlyYou', 'both', 'onlyAgents'] as const).map(key => [key, Math.floor(look[key])])), week: look.week.map(day => Math.floor(day.minutes)) })

/** Keeps a look, and says so when CI has come round. */
async function keep($: Engine, now: StockpotLook): Promise<void> {
  const before = await readTaken($)
  // Every write draws the readers again, so one that changes nothing is left out.
  if (drawn(before) !== drawn(now)) await editTaken($, () => now)
  if (!before || before.ci.target !== now.ci.target) return
  const wasBusy = before.ci.verdict === 'failing' || before.ci.verdict === 'running'
  if (wasBusy && now.ci.verdict === 'passing') $.ui.toast(`CI is green${number(now.ci) ? ` on ${number(now.ci)}` : ''}.`)
  else if (redKey(now.ci) && !redKey(before.ci) && wishes.views.band === 'off') $.ui.toast(`CI is red${number(now.ci) ? ` on ${number(now.ci)}` : ''}. /stockpot ci shows why.`)
}

async function take($: Engine, asks: boolean): Promise<void> {
  const cwd = await $.session.cwd()
  const status = (more: string[], timeoutMs: number) => run($, [...RELIES_ON.status, '--dir', cwd, ...more], { timeoutMs })
  const at = await $.clock.now()
  const quick = await status(['--offline'], 5_000)
  if (quick === null) return turnOff($)
  const near = quick && readLook(quick.stdout)
  const before = await readTaken($)
  if (near) await keep($, onTopOf(before, near))
  const isDue = asks || at - askedAt >= ASK_EVERY_MS || (near && at - askedAt >= ASK_AGAIN_MS && leavesOpen(before, near))
  if (!isDue) return
  askedAt = at
  const full = await status([], 40_000)
  const far = full && readLook(full.stdout)
  if (far) await keep($, far)
}

/** Takes a look. `asks` goes to GitHub as well, whatever the last time was. */
export async function look($: Engine, asks = false): Promise<void> {
  if (isOff) return
  if (taking) {
    await taking
    if (!asks) return
  }
  taking = take($, asks)
    .then(() => meetSous($))
    .catch(() => {})
    .finally(() => {
      taking = undefined
    })
  await taking
}

/** Whether Spymaster can be called on: its command is there. */
export async function findSpymaster($: Engine): Promise<boolean> {
  const has = await $.command.list().then(commands => commands.some(command => command.name === 'spymaster'), () => false)
  if (has !== (await readHasSpymaster($))) await setHasSpymaster($, has)
  return has
}

export async function light($: Engine): Promise<void> {
  await track($, 'session-start')
  if (isOff) return
  await setProblem($, null)
  timer?.cancel()
  looks = 0
  lookForSous()
  timer = $.clock.every(LOOK_MS, () => {
    void (async () => {
      if (++looks % LOOKS_A_TICK === 0) await track($, 'tick')
      await findSpymaster($)
      await look($)
    })()
  })
  void follow($, 'watch', { session_id: await $.session.id(), cwd: await $.session.cwd() }).then(() => look($))
}

/** Looks for the binary once more, for someone who has just installed it. */
export async function relight($: Engine): Promise<void> {
  if (!isOff) return
  isOff = false
  await light($)
}

/** After /clear or /resume: the state went with the old conversation, so everything is found again. */
export async function goOn($: Engine): Promise<void> {
  await track($, 'session-end')
  $.clock.after(GO_ON_MS, () => void findSpymaster($).then(() => look($)))
}

export async function putOut($: Engine): Promise<void> {
  timer?.cancel()
  timer = undefined
  await track($, 'session-end')
}
