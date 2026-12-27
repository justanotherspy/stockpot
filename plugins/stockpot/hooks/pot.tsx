/**
 * The pot in characters, as a drawing that moves by itself: it runs where it is
 * drawn, so steam and flame cost the session nothing. A click opens the panel.
 */

import type { ClientSurface } from 'claude-code'

import { FIRE, isMoving, LIGHT, POT, potFrame, type Pot } from '../lib/pot.ts'

/** What each drawing on screen was last given, for its timer to read. */
const latest = new WeakMap<object, Pot>()

export default function PotDrawing(pot: Pot, surface: ClientSurface<number>) {
  const { Box, Text } = surface.elements
  latest.set(surface, pot)
  if (surface.state === undefined) {
    let tick = 0
    surface.setState(0)
    surface.every(450, () => {
      const now = latest.get(surface)
      if (now && isMoving(now) && surface.isWindowFocused && !surface.isMotionReduced) surface.setState(++tick)
    })
    surface.onPointer(event => {
      if (event.type === 'up') surface.post({ open: true })
    })
  }
  const { steam, flame } = potFrame(pot, surface.isMotionReduced ? 0 : surface.state ?? 0)
  const label = pot.label.padStart(Math.ceil((POT.inside + pot.label.length) / 2)).padEnd(POT.inside).slice(0, POT.inside)
  const full = Math.round(Math.min(1, pot.fill) * POT.inside)
  return (
    <Box flexDirection="column" width={POT.columns} height={POT.rows}>
      <Box>
        <Text dimColor>{`  ${steam}`}</Text>
        {pot.lights.slice(0, 2).map(light => (
          <Text color={LIGHT[light]}>•</Text>
        ))}
      </Box>
      <Text dimColor>{' ╒═══════╕ '}</Text>
      <Box>
        <Text dimColor>═╡</Text>
        {full > 0 && (
          <Text bold color="#ffffff" backgroundColor={pot.isOver ? '#b03a2a' : '#a85f1f'}>
            {label.slice(0, full)}
          </Text>
        )}
        <Text bold>{label.slice(full)}</Text>
        <Text dimColor>╞═</Text>
      </Box>
      <Box>
        <Text dimColor>{' ╰'}</Text>
        <Text color={FIRE[pot.fire]}>{flame}</Text>
        <Text dimColor>{'╯ '}</Text>
      </Box>
    </Box>
  )
}
