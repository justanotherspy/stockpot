/**
 * The pot: how full it is says how much of the day's time is used, the flame
 * under it is CI, and steam rises while agents work. Drawn as a picture where
 * pictures can be shown and in characters where they cannot. Pure.
 */

import type { FieldAgent, StockpotLook, Verdict } from '../types'
import { afoot } from './look.ts'
import { duration, isOverdue, spent, verdict } from './words.ts'

/** What a drawing of the pot needs to know, as plain data. */
export type Pot = {
  label: string
  /** 0 to 1. */
  fill: number
  isOver: boolean
  fire: Verdict
  /** How many agents are at work, here and in the cloud. */
  steam: number
  /** A light for every agent out in the cloud, three at most. */
  lights: ('running' | 'needs-you' | 'done')[]
}

export function potOf(look: StockpotLook, agents: FieldAgent[]): Pot {
  const out = afoot(agents)
  return {
    label: duration(look.minutes),
    fill: spent(look) ?? 0,
    isOver: isOverdue(look),
    fire: look.ci.verdict,
    steam: Math.min(3, look.agentsRunning + out.filter(agent => agent.status === 'running').length),
    lights: out.slice(0, 3).map(agent => agent.status as Pot['lights'][number]),
  }
}

/** The pot in words, for whoever cannot see it. */
export const potWords = (look: StockpotLook): string =>
  `A stockpot. ${duration(look.minutes)} used today${look.target === undefined ? '' : ` of ${duration(look.target)}`}. CI: ${verdict(look.ci)}. ${look.agentsRunning ? 'Agents are working.' : 'No agent is working.'}`

// ------------------------------------------------------------- in characters

/** Columns and rows of the pot in characters. */
export const POT = { columns: 11, rows: 4, inside: 7 } as const

const STEAM = [
  ['   )   ', '  ( )  ', ' ( ) ( '],
  ['   (   ', '  ) (  ', ' ) ( ) '],
] as const
const FLAMES = ['^^^^^^^', '^~^^~^^'] as const

/** One moment of the pot's moving parts. */
export function potFrame(pot: Pot, tick: number): { steam: string; flame: string } {
  const steam = pot.steam > 0 ? STEAM[tick % 2]![Math.min(3, pot.steam) - 1]! : ' '.repeat(POT.inside)
  const isLit = pot.fire !== 'unknown'
  return { steam, flame: isLit ? FLAMES[pot.fire === 'passing' ? 0 : tick % 2]! : '───────' }
}

/** Whether anything in the drawing moves. A pot at rest costs nothing. */
export const isMoving = (pot: Pot): boolean => pot.steam > 0 || pot.fire === 'running' || pot.fire === 'failing'

export const FIRE: Record<Verdict, 'success' | 'error' | 'warning' | 'inactive'> = { passing: 'success', failing: 'error', running: 'warning', unknown: 'inactive' }

export const LIGHT: Record<Pot['lights'][number], 'claude' | 'warning' | 'success'> = { running: 'claude', 'needs-you': 'warning', done: 'success' }

// --------------------------------------------------------------- as a picture

const FLAME: Record<Verdict, [outer: string, inner: string]> = {
  passing: ['#3f9d6b', '#9fe0b8'],
  failing: ['#d6402f', '#ffb199'],
  running: ['#e8952c', '#ffe0a3'],
  unknown: ['#8a8a8a', '#8a8a8a'],
}
const LAMP = { running: '#4c8dd6', 'needs-you': '#e8952c', done: '#3f9d6b' }

const safe = (text: string) => text.replace(/[&<>"']/g, one => `&#${one.charCodeAt(0)};`)

/** The pot as an SVG, 160 by 132. It moves by itself unless it is asked to keep still. */
export function potSvg(pot: Pot, { isStill = false } = {}): string {
  const top = 50
  const depth = 46
  const level = Math.round((top + depth - Math.max(0.04, Math.min(1, pot.fill)) * depth) * 10) / 10
  const [soup, shine] = pot.isOver ? ['#c43d2b', '#e2705f'] : ['#d98a3d', '#f0b56e']
  const move = (attribute: string, values: string, dur: number, begin = 0) =>
    isStill ? '' : `<animate attributeName="${attribute}" values="${values}" dur="${dur}s" begin="${begin}s" repeatCount="indefinite"/>`

  const steam = [58, 80, 102]
    .slice(0, pot.steam)
    .map((x, at) => {
      const wisp = (sway: number) => `M${x} 34c${-sway} -6 ${sway} -10 0 -16s${sway} -8 0 -14`
      return `<path d="${wisp(6)}" fill="none" stroke="#9aa3ad" stroke-width="3.5" stroke-linecap="round" opacity=".55">${move('d', [6, -6, 6].map(wisp).join(';'), 2.6, at * 0.5)}${move('opacity', '.15;.65;.15', 2.6, at * 0.5)}</path>`
    })
    .join('')

  const [outer, inner] = FLAME[pot.fire]
  const tongue = (x: number, high: number, wide: number) => `M${x - wide} 126q0 ${-high / 2} ${wide} ${-high}q${wide} ${high / 2} ${wide} ${high}z`
  const flames =
    pot.fire === 'unknown'
      ? ''
      : [48, 64, 80, 96, 112]
          .map((x, at) => {
            const high = at % 2 ? 19 : 14
            return (
              `<path d="${tongue(x, high, 7)}" fill="${outer}">${move('d', [high, high + 5, high - 3, high].map(h => tongue(x, h, 7)).join(';'), 0.9, at * 0.17)}</path>` +
              `<path d="${tongue(x, high / 2, 3.5)}" fill="${inner}"/>`
            )
          })
          .join('')

  const bubbles = pot.steam
    ? [52, 74, 97, 110]
        .map((x, at) => `<circle cx="${x}" cy="${level + 2}" r="${2 + (at % 2)}" fill="${shine}">${move('r', '0;3.2;0', 1.7, at * 0.4)}</circle>`)
        .join('')
    : ''
  const lights = pot.lights.map((light, at) => `<circle cx="${149 - at * 11}" cy="9" r="4" fill="${LAMP[light]}">${light === 'done' ? '' : move('opacity', '1;.35;1', light === 'needs-you' ? 0.9 : 2)}</circle>`).join('')

  return (
    `<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 160 132" width="160" height="132">` +
    `<defs><clipPath id="in"><path d="M35 50h90v38a12 12 0 0 1-12 12H47a12 12 0 0 1-12-12z"/></clipPath></defs>` +
    steam +
    `<path d="M29 58H18a5 5 0 0 0 0 14h11M131 58h11a5 5 0 0 1 0 14h-11" fill="none" stroke="#6f7780" stroke-width="5" stroke-linecap="round"/>` +
    `<g clip-path="url(#in)"><path d="M35 50h90v52H35z" fill="#3b4148"/><path d="M35 ${level}h90v60H35z" fill="${soup}"/><path d="M35 ${level}h90v3H35z" fill="${shine}"/>${bubbles}</g>` +
    `<path d="M33 48h94v40a14 14 0 0 1-14 14H47a14 14 0 0 1-14-14z" fill="none" stroke="#8b949e" stroke-width="4"/>` +
    `<path d="M27 47h106" stroke="#a9b2bb" stroke-width="6" stroke-linecap="round"/>` +
    `<text x="80" y="83" text-anchor="middle" font-family="ui-sans-serif,system-ui,sans-serif" font-size="21" font-weight="700" fill="#fff" stroke="#2a2e33" stroke-width="3" paint-order="stroke">${safe(pot.label)}</text>` +
    flames +
    `<path d="M36 129h88" stroke="#6f7780" stroke-width="4" stroke-linecap="round"/>` +
    lights +
    `</svg>`
  )
}
