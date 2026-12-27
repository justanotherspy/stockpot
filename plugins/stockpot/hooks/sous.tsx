/**
 * The sous in characters, as a drawing that moves by itself: it runs where it
 * is drawn, so a blink costs the session nothing. It looks twice a second and
 * draws again only when the pose changes. A click opens the panel.
 */

import type { ClientSurface } from 'claude-code'

import { poseAt, SOUS, SOUS_LOOK_MS, stillFrame, TINT, type SousProps } from '../lib/sous.ts'

/** What each drawing on screen was last given, for its timer to read. */
const latest = new WeakMap<object, SousProps>()

export default function SousDrawing(sous: SousProps, surface: ClientSurface<number>) {
  const { Box, Text } = surface.elements
  latest.set(surface, sous)
  if (surface.state === undefined) {
    let looks = 0
    let drawn = 0
    surface.setState(0)
    surface.every(SOUS_LOOK_MS, () => {
      looks++
      const now = latest.get(surface)
      if (!now || !surface.isWindowFocused || surface.isMotionReduced) return
      // Most looks find the same pose: nothing is drawn for those.
      if (poseAt(now.mood, looks * SOUS_LOOK_MS) === poseAt(now.mood, drawn * SOUS_LOOK_MS)) return
      drawn = looks
      surface.setState(looks)
    })
    surface.onPointer(event => {
      if (event.type === 'up') surface.post({ open: true })
    })
  }
  const pose = surface.isMotionReduced ? stillFrame(sous.mood) : poseAt(sous.mood, (surface.state ?? 0) * SOUS_LOOK_MS)
  const rows = sous.frames[pose] ?? sous.frames.idle
  return (
    <Box flexDirection="column" width={SOUS.columns} height={SOUS.rows}>
      {rows.slice(0, SOUS.rows).map(row => (
        <Text color={TINT[sous.colour]}>{row}</Text>
      ))}
    </Box>
  )
}
