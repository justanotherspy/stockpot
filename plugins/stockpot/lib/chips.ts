/** The facts the status views show, each in a few words, the most telling first. Pure. */

import type { FieldAgent, StockpotLook } from '../types'
import { FIRE } from './pot.ts'
import { count, duration, isOverdue, spent, verdict } from './words.ts'
import { afoot } from './look.ts'

export type Tone = 'success' | 'error' | 'warning' | 'claude' | 'suggestion' | 'inactive'

export type Chip = { key: 'time' | 'ci' | 'agents' | 'pins' | 'tools' | 'firmware' | 'mail' | 'drops'; name: string; value: string; tone: Tone }

/** How the day's budget stands: calm, then a warning for its last quarter, then over. */
export const timeTone = (look: StockpotLook): Tone => (isOverdue(look) ? 'error' : (spent(look) ?? 0) >= 0.75 ? 'warning' : 'claude')

/** The agents in the cloud in a few words, the one that waits for a person first. */
export function agentChip(agents: FieldAgent[]): Chip | undefined {
  const out = afoot(agents)
  const waiting = out.filter(agent => agent.status === 'needs-you')
  const back = out.filter(agent => agent.status === 'done')
  const at = (value: string, tone: Tone): Chip => ({ key: 'agents', name: 'Agents', value, tone })
  if (waiting.length) return at(waiting.length === 1 ? `${waiting[0]!.codename} needs you` : `${waiting.length} need you`, 'warning')
  if (out.length > back.length) return at(`${out.length - back.length} out`, 'claude')
  if (back.length) return at(back.length === 1 ? `${back[0]!.codename} is back` : `${back.length} are back`, 'success')
  return undefined
}

export function chips(look: StockpotLook, agents: FieldAgent[]): Chip[] {
  const { ci, pins, toolchain, laptop, mail, drops } = look
  const all: (Chip | undefined | false)[] = [
    { key: 'time', name: 'Today', value: `${duration(look.minutes)}${look.target === undefined ? '' : ` / ${duration(look.target)}`}`, tone: timeTone(look) },
    { key: 'ci', name: 'CI', value: ci.verdict === 'unknown' ? 'no PR' : verdict(ci), tone: FIRE[ci.verdict] },
    agentChip(agents),
    pins.unpinned > 0 && { key: 'pins', name: 'Pins', value: `${pins.unpinned} loose`, tone: 'warning' },
    laptop !== undefined && laptop.urgent > 0 && { key: 'firmware', name: 'Firmware', value: `${laptop.urgent} urgent`, tone: 'warning' },
    toolchain.due.length > 0 && { key: 'tools', name: 'Tools', value: `${toolchain.due.length} to check`, tone: 'suggestion' },
    drops.dead > 0 && { key: 'drops', name: 'Drops', value: `${drops.dead} dead`, tone: 'error' },
    mail.unseen !== undefined && mail.unseen > 0 && { key: 'mail', name: 'Imbox', value: `${mail.unseen} unseen`, tone: 'suggestion' },
  ]
  return all.filter((one): one is Chip => Boolean(one))
}

/** As many of them, from the first, as fit side by side. */
export function fitting(all: Chip[], columns: number, between: number): Chip[] {
  let used = 0
  return all.filter(chip => {
    const wide = chip.name.length + 1 + chip.value.length + (used ? between : 0)
    if (used + wide > columns) return false
    used += wide
    return true
  })
}

const BLOCKS = ' ▁▂▃▄▅▆▇█'

/** One character for each day. A day with any time in it shows. */
export function spark(minutes: number[]): string {
  const most = Math.max(1, ...minutes)
  return minutes.map(one => (one <= 0 ? '·' : BLOCKS[Math.max(1, Math.round((one / most) * 8))]!)).join('')
}

/** The same as columns `rows` high, top row first, each `wide` characters. */
export function columnsOf(minutes: number[], rows: number, wide: number): string[] {
  const most = Math.max(1, ...minutes)
  const eighths = minutes.map(one => (one <= 0 ? 0 : Math.max(1, Math.round((one / most) * rows * 8))))
  return Array.from({ length: rows }, (_, at) => {
    const below = (rows - 1 - at) * 8
    return eighths.map(high => BLOCKS[Math.min(8, Math.max(0, high - below))]!.repeat(wide - 2).padEnd(wide)).join('')
  })
}

const DAYS = ['Sun', 'Mon', 'Tue', 'Wed', 'Thu', 'Fri', 'Sat']

/** `2026-12-25` as `Fri`. */
export const weekday = (date: string): string => DAYS[new Date(`${date}T12:00:00Z`).getUTCDay()] ?? ''

/** Minutes in four characters or fewer: `45m`, `2.8h`. */
export const brief = (minutes: number): string => (minutes <= 0 ? '0' : minutes < 60 ? `${Math.floor(minutes)}m` : `${(minutes / 60).toFixed(minutes >= 600 ? 0 : 1)}h`)

export const agentsHere = (look: StockpotLook): string => (look.agentsRunning ? `${count(look.agentsRunning, 'agent')} at work here` : 'No agent is at work here')
