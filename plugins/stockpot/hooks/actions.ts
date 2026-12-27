/** What the buttons and the command do. */

import type { StockpotPage, StockpotViews } from '../types'
import { EXTRAS } from '../lib/binary.ts'
import { errands, type Errand } from '../lib/errands.ts'
import { sousWords } from '../lib/sous.ts'
import { describe, redKey } from '../lib/words.ts'
import { editViews, readHasSpymaster, readIsDemo, readLookNow, readProblem, readSousNow, readViews, setBusy, setIsDemo, setNudge, setReport, setWaved, turnTo, type Engine } from './state.ts'
import { findSpymaster, INSTALL, look, lookForSous, relight, run, track, wishes } from './stove.ts'

export const PANE = 'stockpot'
export const GET_SPYMASTER = '/plugin install spymaster@justanotherspy'

/** Runs something that takes a while from a press, with a word for it on the panel. */
export function start($: Engine, doing: string, work: () => Promise<unknown>): void {
  const run = async () => {
    await setBusy($, doing)
    try {
      await work()
    } catch (error) {
      $.ui.toast(`Stockpot: ${error instanceof Error ? error.message : String(error)}`)
    }
    await setBusy($, null)
  }
  // It may outlive the session or a reload of the mod, and then has nobody to tell.
  void run().catch(() => {})
}

export function refresh($: Engine): void {
  start($, 'Asking GitHub', async () => {
    // Someone who has just got a newer binary presses this to see its sous.
    lookForSous()
    await relight($)
    await findSpymaster($)
    await look($, true)
  })
}

/** Opens the panel on a page. False where nothing can show one. */
export async function show($: Engine, page: StockpotPage): Promise<boolean> {
  await turnTo($, page)
  const { isPlaced } = await $.ui.open({ id: PANE, title: 'Stockpot', focus: true, closeOnEscape: true, rows: 22, columns: 62 })
  refresh($)
  return isPlaced
}

/** Opens the panel in its small form, which floats over the chat in the desktop app. */
export async function showCard($: Engine): Promise<{ isPlaced: boolean }> {
  return $.ui.open({ id: PANE, title: 'Stockpot', placement: 'widget' })
}

/** For the desktop app, when the person asked for the card. */
export async function placeCard($: Engine): Promise<void> {
  if (!(await readViews($)).card || !(await $.session.surfaces()).includes('desktop')) return
  if ((await $.ui.panes()).some(pane => pane.id === PANE)) return
  await showCard($)
}

export async function asText($: Engine): Promise<string> {
  const now = await readLookNow($)
  if (now) {
    const sous = await readSousNow($)
    return sous ? `${describe(now)}\n${sousWords(sous)}${sous.line ? ` "${sous.line}"` : ''}` : describe(now)
  }
  const why = await readProblem($)
  return why ? `${why}\nInstall it with: ${INSTALL}` : 'Nothing to show yet.'
}

const SOON_MS = 50

const SAMPLE = 'This is the sample day, so nothing was sent.'

/** Hands an errand to this session. */
export async function handToClaude($: Engine, errand: Errand): Promise<void> {
  if (await readIsDemo($)) return $.ui.toast(SAMPLE)
  if (errand.id === 'red') await setWaved($, redKey((await readLookNow($))!.ci))
  await $.ui.close({ id: PANE })
  soon($, () => void $.prompt.submit({ text: errand.forClaude, asUser: true }).catch(() => $.ui.toast('Stockpot could not hand that to Claude.')))
}

/** Opens Spymaster on a brief for an agent in the cloud. The person reads it there, sets the cap and sends it. */
export async function sendAgent($: Engine, task: string): Promise<void> {
  if (!((await readHasSpymaster($)) || (await findSpymaster($)))) return $.ui.toast(`Spymaster sends agents to the cloud. Get it with ${GET_SPYMASTER}`, { timeoutMs: 12_000 })
  if (await readIsDemo($)) return $.ui.toast(`${SAMPLE} /spymaster demo rehearses a mission for free.`)
  await spymaster($, `send ${task}`)
}

/** Runs one of Spymaster's own commands, as if the person had typed it. While this panel holds the keys, Spymaster's would open behind it. */
export async function spymaster($: Engine, args: string): Promise<void> {
  if ((await $.ui.panes()).some(pane => pane.id === PANE && pane.isFocused)) await $.ui.close({ id: PANE })
  soon($, () => void $.command.run({ command: 'spymaster', args }).catch(() => $.ui.toast('Spymaster did not answer. Try /spymaster.')))
}

/** Runs `act` once the hook that asks has ended: from inside `/stockpot`, Claude Code refuses to start another command. */
function soon($: Engine, act: () => void): void {
  $.clock.after(SOON_MS, act)
}

export async function findErrand($: Engine, id: Errand['id']): Promise<Errand | undefined> {
  const now = await readLookNow($)
  return now ? errands(now).find(errand => errand.id === id) : undefined
}

export async function togglePause($: Engine): Promise<string> {
  if (await readIsDemo($)) return SAMPLE
  const ran = await run($, EXTRAS.pause)
  await setNudge($, null)
  await look($)
  return ran?.stdout.trim() || 'Stockpot could not change that.'
}

export async function readOut($: Engine, title: string, span: '--week' | '--month'): Promise<string> {
  const ran = await run($, EXTRAS.report(span))
  const text = ran?.exitCode === 0 ? ran.stdout.trimEnd() : 'The binary could not make this report.'
  await setReport($, { title, text })
  return text
}

export async function reset($: Engine): Promise<void> {
  if (await readIsDemo($)) return $.ui.toast(SAMPLE)
  await run($, EXTRAS.reset)
  await setNudge($, null)
  await track($, 'tick')
  await look($)
  await turnTo($, 'today')
}

export async function setDemo($: Engine, to: boolean): Promise<void> {
  await setWaved($, null)
  await setIsDemo($, to)
}

// ------------------------------------------------------------------ the views

export const BANDS = ['line', 'tickets', 'gauges', 'alerts', 'off'] as const
export const CORNERS = ['sous', 'pot', 'meter', 'off'] as const

/** What the options say, as one string: a choice made in the panel holds until these change. */
const underOptions = () => JSON.stringify(wishes.views)
let options = underOptions()

/** Reads one stored choice, as far as it still makes sense. */
function toViews(raw: unknown, otherwise: StockpotViews): StockpotViews {
  const one = (typeof raw === 'object' && raw !== null ? raw : {}) as Partial<StockpotViews>
  return {
    band: BANDS.find(band => band === one.band) ?? otherwise.band,
    corner: CORNERS.find(corner => corner === one.corner) ?? otherwise.corner,
    card: typeof one.card === 'boolean' ? one.card : otherwise.card,
    rows: typeof one.rows === 'boolean' ? one.rows : otherwise.rows,
  }
}

/** Takes the views from the options, or from the panel when they were last changed there. */
export async function settleViews($: Engine): Promise<void> {
  options = underOptions()
  const kept = (await $.store.get('views')) as { views?: unknown; options?: unknown } | undefined
  const now = kept?.options === options ? toViews(kept.views, wishes.views) : wishes.views
  wishes.views = now
  await editViews($, () => now)
}

export async function changeViews($: Engine, change: Partial<StockpotViews>): Promise<void> {
  await editViews($, now => ({ ...now, ...change }))
  const views = await readViews($)
  wishes.views = views
  await $.store.set('views', { views, options })
}
