/**
 * What the mod keeps for the session. The contract in `../types` says what each
 * value means. An atom may not leave its file, so every value is read and
 * edited here.
 */

import { atom, read, update, type EngineInterface } from 'claude-code'

import type { FieldAgent, StockpotLook, StockpotNudge, StockpotPage, StockpotSous, StockpotViews } from '../types'
import { readAgents } from '../lib/look.ts'
import { sampleAgents, sampleLook } from '../lib/samples.ts'
import { sampleSous } from '../lib/sous.ts'

export type Engine = EngineInterface

/** The views in force. /clear empties the session's state and no session.start comes after it, so they are held here as well. */
let kept: StockpotViews = { band: 'line', corner: 'sous', card: false, rows: false }
const TODAY: StockpotPage = 'today'

// A `shape` tag changes with the fields of its value: it turns away what an
// earlier version of the mod left behind in a session that is still open.
const look = atom({ plugin: 'stockpot', key: 'look' } as const, null, { shape: 'look-1' })
const sous = atom({ plugin: 'stockpot', key: 'sous' } as const, null, { shape: 'sous-1' })
const views = atom({ plugin: 'stockpot', key: 'views' } as const, null, { shape: 'views-1' })
const page = atom({ plugin: 'stockpot', key: 'page' } as const, TODAY)
const nudge = atom({ plugin: 'stockpot', key: 'nudge' } as const, null, { shape: 'nudge-1' })
const report = atom({ plugin: 'stockpot', key: 'report' } as const, null, { shape: 'report-1' })
const problem = atom({ plugin: 'stockpot', key: 'problem' } as const, null)
const busy = atom({ plugin: 'stockpot', key: 'busy' } as const, null)
const waved = atom({ plugin: 'stockpot', key: 'waved' } as const, null)
const isDemo = atom({ plugin: 'stockpot', key: 'isDemo' } as const, false)
const hasSpymaster = atom({ plugin: 'stockpot', key: 'hasSpymaster' } as const, false)

export async function readTaken($: Engine): Promise<StockpotLook | null> {
  return read($, look)
}
export async function editTaken($: Engine, edit: (now: StockpotLook | null) => StockpotLook | null): Promise<void> {
  await update($, look, edit)
}

export async function readSousTaken($: Engine): Promise<StockpotSous | null> {
  return read($, sous)
}
export async function setSous($: Engine, to: StockpotSous | null): Promise<void> {
  await update($, sous, () => to)
}

export async function readViews($: Engine): Promise<StockpotViews> {
  return (await read($, views)) ?? kept
}
export async function editViews($: Engine, edit: (now: StockpotViews) => StockpotViews): Promise<void> {
  await update($, views, now => (kept = edit(now ?? kept)))
}

export async function readPage($: Engine): Promise<StockpotPage> {
  return read($, page)
}
export async function turnTo($: Engine, to: StockpotPage): Promise<void> {
  await update($, page, () => to)
}

export async function readNudgeNow($: Engine): Promise<StockpotNudge | null> {
  return read($, nudge)
}
export async function setNudge($: Engine, to: StockpotNudge | null): Promise<void> {
  await update($, nudge, () => to)
}

export async function readReport($: Engine): Promise<{ title: string; text: string } | null> {
  return read($, report)
}
export async function setReport($: Engine, to: { title: string; text: string } | null): Promise<void> {
  await update($, report, () => to)
}

export async function readProblem($: Engine): Promise<string | null> {
  return read($, problem)
}
export async function setProblem($: Engine, to: string | null): Promise<void> {
  await update($, problem, () => to)
}

export async function readBusy($: Engine): Promise<string | null> {
  return read($, busy)
}
export async function setBusy($: Engine, to: string | null): Promise<void> {
  await update($, busy, () => to)
}

export async function readWaved($: Engine): Promise<string | null> {
  return read($, waved)
}
export async function setWaved($: Engine, to: string | null): Promise<void> {
  await update($, waved, () => to)
}

export async function readIsDemo($: Engine): Promise<boolean> {
  return read($, isDemo)
}
export async function setIsDemo($: Engine, to: boolean): Promise<void> {
  await update($, isDemo, () => to)
}

export async function readHasSpymaster($: Engine): Promise<boolean> {
  return read($, hasSpymaster)
}
export async function setHasSpymaster($: Engine, to: boolean): Promise<void> {
  await update($, hasSpymaster, () => to)
}

/** What is on show: the last look, or the sample day. */
export async function readLookNow($: Engine): Promise<StockpotLook | null> {
  return (await readIsDemo($)) ? sampleLook(await $.clock.now()) : readTaken($)
}

/** The companion on show: this machine's own, or the sample day's. Null when the binary has none. */
export async function readSousNow($: Engine): Promise<StockpotSous | null> {
  return (await readIsDemo($)) ? sampleSous(sampleLook(await $.clock.now())) : readSousTaken($)
}

/**
 * The agents Spymaster has out. Its state is read as it stands and drawn again
 * when it changes; without Spymaster there is none.
 */
export async function readField($: Engine): Promise<FieldAgent[]> {
  if (await readIsDemo($)) return sampleAgents(await $.clock.now())
  // Spymaster's contract is not ours to declare, so its address goes in untyped.
  try {
    const { value } = await $.state.get({ plugin: 'spymaster', key: 'missions' } as never)
    return readAgents(value)
  } catch {
    // The engine refuses to read a plugin that is not loaded.
    return []
  }
}
