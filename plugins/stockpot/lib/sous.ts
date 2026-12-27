/**
 * The sous: this machine's own companion, as `stockpot sous show --json` hands
 * it over. The binary decides who it is and how it feels; this reads that,
 * says what to ask, and knows which drawing goes with which moment. Pure.
 */

import type { SousColour, SousFrame, SousMood, StockpotLook, StockpotSous } from '../types'
import { plain } from './words.ts'

/** Columns and rows of a sous, always. The pot is the same size, so one may stand in for the other. */
export const SOUS = { columns: 11, rows: 4 } as const

export const FRAMES: readonly SousFrame[] = ['idle', 'blink', 'happy', 'worried', 'asleep', 'snore']
const MOODS: readonly SousMood[] = ['asleep', 'alarmed', 'spent', 'uneasy', 'glad', 'peckish', 'proud', 'fresh', 'steady']
const COLOURS: readonly SousColour[] = ['paprika', 'saffron', 'basil', 'mint', 'blueberry', 'plum', 'rhubarb', 'cream']

/** The most minutes and counts the binary is told: it wants whole numbers that fit. */
const MOST = 100_000

const whole = (value: number): number => (Number.isFinite(value) && value > 0 ? Math.min(MOST, Math.floor(value)) : 0)

/**
 * Whole days before today without work, counted back from yesterday. A week
 * with no work in it says nothing, as on the binary's own Home page.
 */
export function daysAway(week: StockpotLook['week']): number {
  const before = week.slice(0, -1)
  let idle = 0
  for (const day of before.reverse()) {
    if (day.minutes >= 1) break
    idle++
  }
  return idle === before.length ? 0 : idle
}

/**
 * What the sous is told about the day, as the flags of `sous show`. The hour
 * is left to the binary's own clock, and what the look does not know is left
 * out.
 */
export function sousFacts(look: StockpotLook | null): string[] {
  if (!look) return []
  const facts = ['--ci', look.ci.verdict, '--worked', String(whole(look.minutes))]
  if (look.target !== undefined && look.target > 0) facts.push('--target', String(whole(look.target)))
  if (look.laptop !== undefined) facts.push('--backup', look.laptop.isBackedUp ? 'recent' : 'stale')
  facts.push('--updates', String(whole(look.toolchain.due.length + (look.laptop?.firmware ?? 0))))
  facts.push('--away', String(daysAway(look.week)))
  return facts
}

type Fields = Record<string, unknown>
const fields = (value: unknown): Fields => (typeof value === 'object' && value !== null && !Array.isArray(value) ? (value as Fields) : {})
const words = (value: unknown, most: number): string => (typeof value === 'string' ? plain(value).slice(0, most) : '')

/**
 * One row of a drawing: what another program printed, made safe and exactly as
 * wide as the cell. Colour codes and control characters go, the spaces that
 * place the drawing stay.
 */
export function sousRow(value: unknown): string | null {
  if (typeof value !== 'string') return null
  const clean = value.replace(/\u001b\[[0-9;:?]*[ -/]*[@-~]/g, '').replace(/[\p{Cc}\p{Cf}\u2028\u2029]/gu, '')
  return [...clean].slice(0, SOUS.columns).join('').padEnd(SOUS.columns)
}

function sousFrame(value: unknown): string[] | null {
  if (!Array.isArray(value) || value.length !== SOUS.rows) return null
  const rows = value.map(sousRow)
  return rows.every((row): row is string => row !== null) ? rows : null
}

/** What `stockpot sous show --json` printed, or null when that was not a sous. */
export function readSous(stdout: string): StockpotSous | null {
  let all: Fields
  try {
    all = fields(JSON.parse(stdout))
  } catch {
    return null
  }
  const drawn = fields(all.frames)
  const idle = sousFrame(drawn.idle)
  const name = words(all.name, 40)
  if (!idle || !name) return null
  const frames = Object.fromEntries(FRAMES.map(frame => [frame, sousFrame(drawn[frame]) ?? idle])) as Record<SousFrame, string[]>
  return {
    name,
    kind: words(all.kind, 40),
    colour: COLOURS.find(colour => colour === all.colour) ?? 'cream',
    mood: MOODS.find(mood => mood === all.mood) ?? 'steady',
    why: words(all.why, 80),
    line: words(all.line, 200),
    frames,
  }
}

// ----------------------------------------------------------------- how it moves

/**
 * The drawings each mood goes through and how long it holds each, in
 * milliseconds: the binary's own table (`crates/sous/src/mood.rs`), which its
 * JSON does not carry. Every hold is a whole number of half seconds, so a
 * drawing that looks twice a second never misses a blink.
 */
const ROUNDS: Record<SousMood, readonly (readonly [SousFrame, number])[]> = {
  asleep: [['asleep', 2000], ['snore', 2000]],
  alarmed: [['worried', 3000], ['blink', 500]],
  spent: [['worried', 3000], ['blink', 500]],
  uneasy: [['worried', 3000], ['blink', 500]],
  glad: [['happy', 2500], ['blink', 500], ['happy', 1500], ['idle', 1000]],
  proud: [['happy', 2500], ['blink', 500], ['happy', 1500], ['idle', 1000]],
  peckish: [['idle', 4000], ['blink', 500]],
  fresh: [['idle', 4000], ['blink', 500]],
  steady: [['idle', 4000], ['blink', 500]],
}

/** How often a drawing has to look to show every frame. */
export const SOUS_LOOK_MS = 500

/** The drawing that says a mood when nothing moves. */
export const stillFrame = (mood: SousMood): SousFrame => ROUNDS[mood][0]![0]

/** The drawing for `ms` after some start. Any clock will do as long as it only goes forward. */
export function poseAt(mood: SousMood, ms: number): SousFrame {
  const round = ROUNDS[mood]
  const whole = round.reduce((sum, [, held]) => sum + held, 0)
  let left = Math.max(0, Math.floor(ms)) % whole
  for (const [frame, held] of round) {
    if (left < held) return frame
    left -= held
  }
  return stillFrame(mood)
}

/**
 * A colour for each of the sous's own. The binary's screen takes its theme's
 * hues; here they are middle tones that read on a dark and on a light ground.
 * Cream is the colour of the text around it.
 */
export const TINT: Record<SousColour, string | undefined> = {
  paprika: '#e0584f',
  saffron: '#e0913a',
  basil: '#5fb36a',
  mint: '#2fb5ad',
  blueberry: '#4f9be8',
  plum: '#a877dd',
  rhubarb: '#e06c9f',
  cream: undefined,
}

/** What a drawing of the sous needs to know, as plain data. */
export type SousProps = Pick<StockpotSous, 'colour' | 'mood' | 'frames'> & { label: string }

/** The sous in words, for whoever cannot see it, and for the panel. */
export const sousWords = (sous: StockpotSous): string => `${sous.name}${sous.kind ? `, ${sous.kind},` : ''} is ${sous.mood}${sous.why ? `: ${sous.why}` : ''}.`

export const sousProps = (sous: StockpotSous): SousProps => ({ colour: sous.colour, mood: sous.mood, frames: sous.frames, label: sousWords(sous) })

// ------------------------------------------------------------- the sample day

/** A sous for the sample day, which needs no binary. */
export function sampleSous(look: StockpotLook): StockpotSous {
  const failing = look.ci.verdict === 'failing'
  const eyes = (open: string) => [`    ,-.    `, `  .-'-'-.  `, ` (  ${open}  )>`, "  `-----'  "]
  return {
    name: 'Pip',
    kind: 'a common kettle',
    colour: 'saffron',
    mood: failing ? 'alarmed' : 'steady',
    why: failing ? 'a check has failed' : 'nothing needs you',
    line: failing ? 'Something boiled over in CI.' : 'All quiet on the stove.',
    frames: { idle: eyes('o.o'), blink: eyes('-.-'), happy: eyes('^.^'), worried: eyes('o~o'), asleep: eyes('-.-'), snore: eyes('-o-') },
  }
}
