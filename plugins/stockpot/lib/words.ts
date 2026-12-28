/** Numbers and names as a person reads them. Pure. */

import type { StockpotCi, StockpotLook } from '../types'

/** Minutes the way the binary prints them: `45m`, `1h 05m`. */
export function duration(minutes: number): string {
  const whole = Math.max(0, Math.floor(minutes))
  const hours = Math.floor(whole / 60)
  const rest = whole % 60
  return hours > 0 ? `${hours}h ${String(rest).padStart(2, '0')}m` : `${rest}m`
}

export const money = (cents: number): string => `$${(cents / 100).toFixed(2)}`

export const count = (n: number, one: string, many = `${one}s`): string => `${n} ${n === 1 ? one : many}`

export function clip(text: string, most: number): string {
  const all = [...text]
  return all.length <= most ? text : `${all.slice(0, Math.max(0, most - 1)).join('')}…`
}

/** One plain line: what CI printed may hold colour codes and worse. */
export function plain(text: string): string {
  return text
    .replace(/\u001b\[[0-9;:?]*[ -/]*[@-~]/g, '')
    .replace(/[\p{Cc}\p{Cf}\u2028\u2029]+/gu, ' ')
    .replace(/ {2,}/g, ' ')
    .trim()
}

/** `owner/repo#12` as `#12`. */
export const number = (ci: StockpotCi): string => ci.target?.replace(/^.*#/, '#') ?? ''

/** What is red, by job and by the first step that failed in it. */
export function whatFailed(ci: StockpotCi, most = 3): string {
  const names = ci.failed.map(job => (job.steps[0] && job.steps[0] !== job.name ? `${job.name} (${job.steps[0]})` : job.name))
  return names.length <= most ? names.join(', ') : `${names.slice(0, most).join(', ')} and ${names.length - most} more`
}

/** The verdict in a few words. */
export function verdict(ci: StockpotCi): string {
  switch (ci.verdict) {
    case 'passing':
      return 'passing'
    case 'failing':
      return `${Math.max(1, ci.failed.length)} failing`
    case 'running':
      return ci.running > 0 ? `${ci.running} running` : 'running'
    case 'unknown':
      return 'no pull request'
  }
}

/** Something that identifies this red, so that waving it away lasts until something else fails. */
export const redKey = (ci: StockpotCi): string | null =>
  ci.verdict === 'failing' ? `${ci.target ?? ''} ${ci.failed.map(job => job.name).sort().join(',')}` : null

/** How far into the day's budget, 0 to 1, or undefined without a budget. */
export const spent = (look: StockpotLook): number | undefined =>
  look.target !== undefined && look.target > 0 ? Math.min(1, look.minutes / look.target) : undefined

export const isOverdue = (look: StockpotLook): boolean => look.target !== undefined && look.minutes >= look.target

export function nextNudge(look: StockpotLook): string {
  if (look.isPaused) return 'Nudges are paused for today. Tracking goes on.'
  if (look.nextNudge !== undefined) return `Next nudge at ${duration(look.nextNudge)}, ${duration(look.nextNudge - look.minutes)} to go.`
  return look.target === undefined ? 'No nudges are set.' : 'That was the last nudge of the day. Time to stop.'
}

/** Whole columns for parts of a sum, which add up to `columns`. A part that is not zero gets at least one. */
export function shares(parts: number[], columns: number): number[] {
  const sum = parts.reduce((a, b) => a + b, 0)
  if (sum <= 0) return parts.map(() => 0)
  const sized = parts.map(part => (part <= 0 ? 0 : Math.max(1, Math.round((part / sum) * columns))))
  const widest = sized.indexOf(Math.max(...sized))
  sized[widest] = Math.max(1, sized[widest]! + columns - sized.reduce((a, b) => a + b, 0))
  return sized
}

/** What the firmware needs, for a laptop that has updates waiting. */
export function firmware({ firmware: waiting, urgent }: NonNullable<StockpotLook['laptop']>): string {
  return `${count(waiting, 'update')} waiting${urgent ? `, ${urgent} urgent` : ''}`
}

/** Everything as text, for where no panel can be drawn. */
export function describe(look: StockpotLook): string {
  const { ci, pins, laptop, mail, drops } = look
  const lines = [
    `Today: ${duration(look.minutes)}${look.target === undefined ? '' : ` of ${duration(look.target)}`} (only you ${duration(look.onlyYou)}, both ${duration(look.both)}, only agents ${duration(look.onlyAgents)})`,
    `CI: ${verdict(ci)}${ci.target ? ` on ${ci.target}` : ''}${ci.failed.length ? `: ${whatFailed(ci, 8)}` : ''}`,
    `Action pins: ${pins.unpinned ? `${pins.unpinned} of ${pins.total} not pinned` : `${pins.total} pinned`}`,
  ]
  if (look.toolchain.due.length) lines.push(`Toolchain: ${count(look.toolchain.due.length, 'tool')} to check for updates`)
  if (laptop?.firmware) lines.push(`Firmware: ${firmware(laptop)}`)
  if (laptop?.backup) lines.push(`Backup: ${laptop.backup}`)
  if (mail.unseen !== undefined) lines.push(`Imbox: ${mail.unseen} unseen`)
  if (drops.queued + drops.dead) lines.push(`Dead drops: ${drops.queued} queued, ${drops.dead} dead`)
  return lines.join('\n')
}
