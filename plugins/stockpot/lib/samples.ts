/** Made-up data for `/stockpot demo`: a day worth looking at, without the binary. */

import type { FieldAgent, StockpotLook } from '../types'

const DAY = 86_400_000
const WEEK = [195, 262, 48, 0, 171, 228]

export function sampleLook(now: number): StockpotLook {
  return {
    minutes: 167,
    target: 240,
    nextNudge: 180,
    onlyYou: 52,
    both: 41,
    onlyAgents: 74,
    agentsRunning: 2,
    isPaused: false,
    week: [...WEEK, 167].map((minutes, at) => ({ date: new Date(now - (WEEK.length - at) * DAY).toISOString().slice(0, 10), minutes })),
    ci: {
      verdict: 'failing',
      target: 'acme/bakery#42',
      title: 'Let customers order ahead',
      url: 'https://github.com/acme/bakery/pull/42',
      failed: [
        { name: 'test (linux)', steps: ['Run the tests'], error: 'assertion failed: expected 3 croissants, found 2 (tests/basket.rs:88)' },
        { name: 'lint', steps: ['Clippy'], error: 'error: unused variable: `glaze`' },
      ],
      running: 1,
    },
    pins: { total: 11, unpinned: 3 },
    toolchain: { due: ['rust', 'node', 'uv'], missing: 0 },
    laptop: { firmware: 2, urgent: 1, isBackedUp: true, backup: '2 days ago' },
    mail: { unseen: 4 },
    drops: { queued: 1, dead: 0 },
  }
}

export function sampleAgents(now: number): FieldAgent[] {
  return [
    { id: 'sample-1', codename: 'NIGHT HERON', title: 'Port the price list to the new API', status: 'running', spentCents: 84, capCents: 500, startedAt: now - 11 * 60_000 },
    { id: 'sample-2', codename: 'PAPER LANTERN', title: 'Write the missing tests for the basket', status: 'needs-you', spentCents: 41, capCents: 300, startedAt: now - 6 * 60_000 },
    { id: 'sample-3', codename: 'QUIET HARBOR', title: 'Find out why the images load twice', status: 'done', spentCents: 126, capCents: 500, startedAt: now - 52 * 60_000, endedAt: now - 31 * 60_000 },
  ]
}
