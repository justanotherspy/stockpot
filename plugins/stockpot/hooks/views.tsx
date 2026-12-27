/** The views outside the panel: the band above the prompt, the corner beside it, and the row by the status line. */

import type { RenderInput, RenderNode } from 'claude-code'

import { errands, redLine } from '../lib/errands.ts'
import { agentChip } from '../lib/chips.ts'
import { FIRE, POT, potOf } from '../lib/pot.ts'
import { SOUS, sousProps } from '../lib/sous.ts'
import { clip, duration, redKey } from '../lib/words.ts'
import { handToClaude, sendAgent, show, spymaster, togglePause } from './actions.ts'
import { bandLook, lineLook, type Shown } from './parts.tsx'
import { readField, readHasSpymaster, readIsDemo, readLookNow, readNudgeNow, readSousNow, readViews, readWaved, setNudge, setWaved, type Engine } from './state.ts'

/** A nudge leaves by itself after this long. */
const NUDGE_SHOWN_MS = 15 * 60_000

/** The band, or null when there is nothing to say. */
export async function band($: Engine, e: RenderInput<'AbovePrompt'>) {
  const ui = $.ui.resolve(e)
  const { Box, Button, Text } = ui
  const look = await readLookNow($)
  if (!look) return null
  const { band: chosen } = await readViews($)
  if (chosen === 'off') {
    // A nudge comes whatever the views are: it has an option of its own.
    const only = await nudgeRow($, ui)
    return only
  }
  const agents = await readField($)
  const columns = Math.max(20, e.props.bodyColumns)
  const isTerminal = e.surface === 'terminal'
  const isDemo = await readIsDemo($)
  // Beside the name of the button, and the word that says this is made up.
  const shown: Shown = { ui, columns: columns - (isDemo ? 17 : 10), isTerminal }
  const rows: RenderNode[] = []
  const nudge = await nudgeRow($, ui)
  if (nudge) rows.push(nudge)

  const red = redKey(look.ci)
  const errand = errands(look).find(one => one.id === 'red')
  if (red && errand && red !== (await readWaved($))) {
    const hasSpymaster = await readHasSpymaster($)
    rows.push(
      <Box key="red" columnGap={1} flexWrap="wrap" justifyContent="space-between">
        <Text color="error" wrap="truncate-end">{clip(redLine(look), columns)}</Text>
        <Box columnGap={1}>
          <Button key="fix" label="Have Claude fix it" variant="primary" onPress={() => handToClaude($, errand)} />
          {hasSpymaster && <Button key="send" label="Send an agent" onPress={() => sendAgent($, errand.forAgent)} />}
          <Button key="why" label="Why" onPress={() => show($, 'ci')} />
          <Button key="wave" label="Dismiss" role="dismiss" onPress={() => setWaved($, red)} />
        </Box>
      </Box>,
    )
  }

  if (chosen === 'alerts') {
    const chip = agentChip(agents)
    if (chip?.tone === 'warning') {
      rows.push(
        <Box key="agents">
          <Button key="field" plain label={chip.value} onPress={() => spymaster($, '')}>
            <Text color={chip.tone}>{chip.value}</Text>
          </Button>
        </Box>,
      )
    }
  } else {
    rows.push(
      <Box key="status" columnGap={1} alignItems="center">
        <Button key="open" plain label="Stockpot" onPress={() => show($, 'today')} />
        {bandLook(shown, chosen, look, agents)}
        {isDemo && <Text dimColor>sample</Text>}
      </Box>,
    )
  }
  return rows.length ? <Box flexDirection="column">{rows}</Box> : null
}

async function nudgeRow($: Engine, ui: Shown['ui']) {
  const { Box, Button, Text } = ui
  const nudge = await readNudgeNow($)
  if (!nudge || (await $.clock.now()) - nudge.at > NUDGE_SHOWN_MS) return null
  return (
    <Box key="nudge" columnGap={1} flexWrap="wrap" justifyContent="space-between">
      <Text color={nudge.isFinal ? 'error' : 'warning'}>{nudge.message}</Text>
      <Box columnGap={1}>
        <Button
          key="pause"
          label="No more today"
          onPress={async () => {
            await togglePause($)
          }}
        />
        <Button key="nudge-open" label="Show my day" onPress={() => show($, 'today')} />
        <Button key="nudge-away" label="Dismiss" role="dismiss" onPress={() => setNudge($, null)} />
      </Box>
    </Box>
  )
}

/**
 * Set when a moving drawing could not be drawn here. The pot stands in for a
 * sous that broke, and the meter for a pot that did.
 */
export const corner = { isBroken: false, isSousBroken: false }

export const CORNER_POT = 'stockpot-corner'
export const CORNER_SOUS = 'stockpot-sous'

/**
 * The corner: the sous, the pot or the meter. Each stands in for the one
 * before it: the pot where the binary has no sous yet, the meter where no
 * drawing can run or eleven columns are not to spare.
 */
export async function beside($: Engine, e: RenderInput<'BesidePrompt'>) {
  const { corner: chosen } = await readViews($)
  const look = chosen === 'off' ? null : await readLookNow($)
  if (!look) return null
  const ui = $.ui.resolve(e)
  const { Box, Text } = ui
  if (chosen !== 'meter' && 'Client' in ui && e.props.maxColumns >= POT.columns) {
    const { Client } = ui
    const sous = chosen === 'sous' && !corner.isSousBroken ? await readSousNow($) : null
    if (sous) {
      return (
        <Box mono width={SOUS.columns} height={SOUS.rows}>
          <Client key={CORNER_SOUS} module="./sous.tsx" props={sousProps(sous)} width={SOUS.columns} height={SOUS.rows} />
        </Box>
      )
    }
    if (!corner.isBroken) {
      return (
        <Box mono width={POT.columns} height={POT.rows}>
          <Client key={CORNER_POT} module="./pot.tsx" props={potOf(look, await readField($))} width={POT.columns} height={POT.rows} />
        </Box>
      )
    }
  }
  const time = duration(look.minutes)
  if (e.props.maxColumns < time.length + 2) return null
  return (
    <Box gap={1}>
      <Text color={FIRE[look.ci.verdict]}>●</Text>
      <Text tabular dimColor>{time}</Text>
    </Box>
  )
}

/** A row for the terminal's status area. The person's own status line stays as it is, above it. */
export async function statusRow($: Engine, e: RenderInput<'StatusLine'>) {
  if (!(await readViews($)).rows) return null
  const look = await readLookNow($)
  if (!look) return null
  return lineLook({ ui: $.ui.resolve(e), columns: Math.max(20, e.props.columns), isTerminal: true }, look, await readField($))
}

