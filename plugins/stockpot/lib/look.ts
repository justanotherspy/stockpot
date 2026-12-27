/** Reading what other programs say: the binary's JSON and Spymaster's missions. Pure. */

import type { FailedJob, FieldAgent, StockpotCi, StockpotLook, StockpotNudge, Verdict } from '../types'
import { plain } from './words.ts'

type Fields = Record<string, unknown>

const fields = (value: unknown): Fields => (typeof value === 'object' && value !== null && !Array.isArray(value) ? (value as Fields) : {})
const list = (value: unknown): unknown[] => (Array.isArray(value) ? value : [])
const amount = (value: unknown): number => (typeof value === 'number' && Number.isFinite(value) ? value : 0)
const maybeAmount = (value: unknown): number | undefined => (typeof value === 'number' && Number.isFinite(value) ? value : undefined)
const line = (value: unknown, most = 300): string | undefined => (typeof value === 'string' ? plain(value).slice(0, most) || undefined : undefined)

/** Drops the keys that hold nothing, so that values compare and store as written. */
const some = <T extends object>(value: T): T => Object.fromEntries(Object.entries(value).filter(([, one]) => one !== undefined)) as T

function json(text: string): unknown {
  try {
    return JSON.parse(text)
  } catch {
    return undefined
  }
}

/** Not there from a binary older than its `freeze` and `stove`. */
function toLaptop(raw: unknown): StockpotLook['laptop'] {
  if (raw === undefined) return undefined
  const laptop = fields(raw)
  const backup = fields(laptop.backup)
  const waiting = list(laptop.firmware).map(fields)
  const urgent = waiting.filter(one => one.urgency === 'High' || one.urgency === 'Critical').length
  return some({ firmware: waiting.length, urgent, isBackedUp: backup.recent === true, backup: line(backup.brief, 60) })
}

const VERDICTS: readonly string[] = ['passing', 'failing', 'running']

function toCi(raw: unknown): StockpotCi {
  const ci = fields(raw)
  const failed = list(ci.failed).slice(0, 50).map((one): FailedJob => {
    const job = fields(one)
    return some({ name: line(job.name) ?? 'a check', steps: list(job.steps).flatMap(step => line(step) ?? []), error: line(job.error) })
  })
  const url = line(ci.url)
  return some({
    verdict: VERDICTS.includes(String(ci.verdict)) ? (ci.verdict as Verdict) : 'unknown',
    target: line(ci.target),
    title: line(ci.title),
    url: url?.startsWith('https://') ? url : undefined,
    failed,
    running: amount(ci.running),
    note: line(ci.note),
  })
}

/** What `stockpot status --json` printed, or null when that was not it. */
export function readLook(stdout: string): StockpotLook | null {
  const all = fields(json(stdout))
  const time = fields(all.time)
  if (typeof time.minutes !== 'number') return null
  const pins = fields(all.pins)
  const toolchain = fields(all.toolchain)
  const mail = fields(all.mail)
  const drops = fields(all.drops)
  return some({
    minutes: amount(time.minutes),
    target: maybeAmount(time.target_minutes),
    nextNudge: maybeAmount(time.next_nudge_minutes),
    onlyYou: amount(time.only_you),
    both: amount(time.both),
    onlyAgents: amount(time.only_agents),
    agentsRunning: amount(time.agents_running),
    isPaused: time.nudges_paused === true,
    week: list(time.week).slice(-7).map(day => ({ date: line(fields(day).date) ?? '', minutes: amount(fields(day).minutes) })),
    ci: toCi(all.ci),
    pins: { total: amount(pins.total), unpinned: amount(pins.unpinned) },
    toolchain: some({ due: list(toolchain.due).flatMap(name => line(name) ?? []), missing: amount(toolchain.missing), note: line(toolchain.note) }),
    laptop: toLaptop(all.laptop),
    mail: some({ unseen: maybeAmount(mail.unseen), note: line(mail.note) }),
    drops: { queued: amount(drops.queued), dead: amount(drops.dead) },
  })
}

const sameJobs = (a: StockpotCi, b: StockpotCi) => a.target === b.target && a.failed.length === b.failed.length && a.failed.every((job, at) => job.name === b.failed[at]?.name)

/**
 * A look without the network, on top of the one before it. Such a look knows no
 * mail, and of CI only what the monitor last saw: not why a job failed, and
 * nothing at all until the monitor has found the pull request.
 */
export function onTopOf(before: StockpotLook | null, now: StockpotLook): StockpotLook {
  if (!before) return now
  const isSilent = now.ci.verdict === 'unknown' && before.ci.verdict !== 'unknown'
  const isSameRed = now.ci.verdict === 'failing' && before.ci.verdict === 'failing' && sameJobs(now.ci, before.ci)
  return { ...now, mail: before.mail, ci: isSilent || isSameRed ? before.ci : now.ci }
}

/** Whether a look without the network leaves something open that asking GitHub would settle. */
export function leavesOpen(before: StockpotLook | null, now: StockpotLook): boolean {
  if (now.ci.verdict === 'unknown') return before !== null && before.ci.verdict !== 'unknown'
  return now.ci.verdict === 'failing' && !onTopOf(before, now).ci.failed.some(job => job.steps.length > 0 || job.error !== undefined)
}

/** The nudge in what `garlic hook <event> --json` printed, if one is due. */
export function readNudge(stdout: string, at: number): StockpotNudge | null {
  const nudge = fields(fields(json(stdout)).nudge)
  const message = line(nudge.message, 600)
  return message === undefined ? null : { message, isFinal: nudge.kind === 'final', at }
}

const STANDINGS: readonly string[] = ['running', 'needs-you', 'done', 'stopped', 'capped', 'failed']

/**
 * Spymaster's missions, from its state as it stands. That belongs to another
 * plugin, which may change it: whatever does not look like a mission is left out.
 */
export function readAgents(state: unknown): FieldAgent[] {
  return list(fields(state).value).flatMap((one): FieldAgent[] => {
    const mission = fields(one)
    const id = line(mission.id)
    const codename = line(mission.codename, 60)
    if (!id || !codename || !STANDINGS.includes(String(mission.status))) return []
    return [
      some({
        id,
        codename,
        title: line(mission.title) ?? '',
        status: mission.status as FieldAgent['status'],
        spentCents: amount(mission.spentCents),
        capCents: maybeAmount(mission.capCents),
        startedAt: amount(mission.startedAt),
        endedAt: maybeAmount(mission.endedAt),
        isRead: mission.isRead === true ? true : undefined,
        isTraining: mission.isTraining === true ? true : undefined,
      }),
    ]
  })
}

/** The ones worth a word outside their own page: at work, waiting, or back and not looked at yet. */
export const afoot = (agents: FieldAgent[]): FieldAgent[] =>
  agents.filter(agent => agent.status === 'running' || agent.status === 'needs-you' || (agent.status === 'done' && !agent.isRead))
