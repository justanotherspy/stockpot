/** Bars and charts, drawn to fit where they are: characters in a terminal, thin shapes in an app. */

import type { FieldAgent, StockpotLook, StockpotSous } from '../types'
import { agentChip, brief, chips, columnsOf, fitting, spark, timeTone, weekday, type Chip, type Tone } from '../lib/chips.ts'
import { POT, potOf, potSvg, potWords } from '../lib/pot.ts'
import { SOUS, sousProps, stillFrame, TINT } from '../lib/sous.ts'
import { duration, isOverdue, shares, spent } from '../lib/words.ts'
import type { Engine } from './state.ts'

export type Ui = ReturnType<Engine['ui']['resolve']>
export type Shown = { ui: Ui; columns: number; isTerminal: boolean }

/** A bar of parts. What the parts leave of `of` stays empty. */
export function bar({ ui, isTerminal }: Shown, parts: { key: string; size: number; tone: Tone }[], columns: number, of?: number) {
  const { Box } = ui
  const sum = parts.reduce((all, part) => all + part.size, 0)
  const rest = Math.max(0, (of ?? sum) - sum)
  const wide = shares([...parts.map(part => part.size), rest], isTerminal ? columns : 100)
  return (
    <Box width={isTerminal ? columns : '100%'} height={isTerminal ? 1 : 0.3} backgroundColor={isTerminal ? 'userMessageBackground' : 'promptBorder'}>
      {parts.map((part, at) => wide[at]! > 0 && <Box key={part.key} width={isTerminal ? wide[at]! : `${wide[at]!}%`} height={isTerminal ? 1 : 0.3} backgroundColor={part.tone} />)}
    </Box>
  )
}

export const timeBar = (shown: Shown, look: StockpotLook, columns: number) =>
  bar(shown, [{ key: 'used', size: isOverdue(look) ? 1 : (spent(look) ?? 0), tone: timeTone(look) }], columns, 1)

export const SPLIT = [
  { key: 'onlyYou', name: 'only you', tone: 'suggestion' },
  { key: 'both', name: 'both', tone: 'claude' },
  { key: 'onlyAgents', name: 'only agents', tone: 'success' },
] as const

export const splitBar = (shown: Shown, look: StockpotLook, columns: number) => bar(shown, SPLIT.map(({ key, tone }) => ({ key, size: look[key], tone })), columns)

/** What the colours of the split mean, with the figures. */
export function splitKey({ ui }: Shown, look: StockpotLook) {
  const { Box, Text } = ui
  return (
    <Box columnGap={2} flexWrap="wrap">
      {SPLIT.map(({ key, name, tone }) => (
        <Box key={key} gap={1}>
          <Text color={tone}>■</Text>
          <Text dimColor>{name}</Text>
          <Text tabular>{duration(look[key])}</Text>
        </Box>
      ))}
    </Box>
  )
}

/** The last seven days as columns. */
export function weekChart({ ui, columns, isTerminal }: Shown, look: StockpotLook) {
  const { Box, Text } = ui
  const minutes = look.week.map(day => day.minutes)
  if (isTerminal) {
    const wide = Math.max(5, Math.min(8, Math.floor(columns / Math.max(1, minutes.length))))
    return (
      <Box flexDirection="column">
        {columnsOf(minutes, 3, wide).map(row => (
          <Text color="claude" wrap="truncate-end">{row}</Text>
        ))}
        <Text wrap="truncate-end">{minutes.map(one => brief(one).padEnd(wide)).join('')}</Text>
        <Text dimColor wrap="truncate-end">{look.week.map(day => weekday(day.date).padEnd(wide)).join('')}</Text>
      </Box>
    )
  }
  const most = Math.max(1, ...minutes)
  return (
    <Box gap={1} alignItems="flex-end">
      {look.week.map((day, at) => (
        <Box key={day.date || String(at)} flexDirection="column" flexGrow={1} alignItems="center">
          <Text size="caption" tabular>{brief(day.minutes)}</Text>
          <Box width="100%" height={Math.max(0.1, Math.round((day.minutes / most) * 30) / 10)} backgroundColor={at === look.week.length - 1 ? 'claude' : 'inactive'} />
          <Text size="caption" dimColor>{weekday(day.date)}</Text>
        </Box>
      ))}
    </Box>
  )
}

/** The pot, as a picture where there are pictures and as characters where a drawing can run. Null elsewhere. */
export function pot({ ui, isTerminal }: Shown, look: StockpotLook, agents: FieldAgent[], { key, width, isStill = false }: { key: string; width: number; isStill?: boolean }) {
  if (!isTerminal && 'Svg' in ui) {
    const { Svg } = ui
    return <Svg source={potSvg(potOf(look, agents), { isStill })} alt={potWords(look)} width={width} height={Math.round((width * 132) / 160)} />
  }
  if ('Client' in ui) {
    const { Client } = ui
    return <Client key={key} module="./pot.tsx" props={potOf(look, agents)} width={POT.columns} height={POT.rows} />
  }
  return null
}

/** The sous: moving where a drawing can run, and holding still elsewhere. */
export function sousPicture({ ui }: Shown, sous: StockpotSous, key: string) {
  const { Box, Text } = ui
  if ('Client' in ui) {
    const { Client } = ui
    return (
      <Box mono width={SOUS.columns} height={SOUS.rows}>
        <Client key={key} module="./sous.tsx" props={sousProps(sous)} width={SOUS.columns} height={SOUS.rows} />
      </Box>
    )
  }
  return (
    <Box mono flexDirection="column">
      {sous.frames[stillFrame(sous.mood)].map(row => (
        <Text color={TINT[sous.colour]}>{row}</Text>
      ))}
    </Box>
  )
}

// ------------------------------------------------------------ the status looks

/** One row, as a status line reads. */
export function lineLook({ ui, columns }: Shown, look: StockpotLook, agents: FieldAgent[]) {
  const { Box, Text } = ui
  return (
    <Box columnGap={2}>
      {fitting(chips(look, agents), columns, 2).map(chip => (
        <Box key={chip.key} gap={1}>
          <Text dimColor>{chip.name}</Text>
          <Text color={chip.tone} tabular wrap="truncate-end">{chip.value}</Text>
        </Box>
      ))}
    </Box>
  )
}

/** Order tickets on a rail: one for each fact, its name over its value. */
export function ticketsLook({ ui, columns, isTerminal }: Shown, look: StockpotLook, agents: FieldAgent[]) {
  const { Box, Text } = ui
  // A ticket is as wide as the longer of its two lines, with an edge and a gap.
  let room = columns
  const fits = chips(look, agents).filter((chip: Chip) => {
    room -= Math.max(chip.name.length, chip.value.length) + (isTerminal ? 4 : 5)
    return room >= -2
  })
  if (isTerminal) {
    return (
      <Box columnGap={2}>
        {fits.map(chip => (
          <Box key={chip.key} flexDirection="column">
            <Box>
              <Text color={chip.tone}>▎</Text>
              <Text dimColor>{chip.name}</Text>
            </Box>
            <Box>
              <Text color={chip.tone}>▎</Text>
              <Text bold tabular wrap="truncate-end">{chip.value}</Text>
            </Box>
          </Box>
        ))}
      </Box>
    )
  }
  return (
    <Box gap={1} flexWrap="wrap">
      {fits.map(chip => (
        <Box key={chip.key} flexDirection="column" borderStyle="round" borderColor={chip.tone} paddingX={1}>
          <Text size="caption" dimColor>{chip.name}</Text>
          <Text weight="bold" tabular>{chip.value}</Text>
        </Box>
      ))}
    </Box>
  )
}

/** Bars: the day against its budget, who spent it, and the week. */
export function gaugesLook(shown: Shown, look: StockpotLook, agents: FieldAgent[]) {
  const { ui, columns } = shown
  const { Box, Text } = ui
  const [time, ci] = chips(look, agents)
  const out = agentChip(agents)
  const isWide = columns >= 76
  const wide = Math.max(8, Math.min(24, Math.floor((columns - (isWide ? 52 : 30)) / (isWide ? 2 : 1))))
  const gauge = (key: string, name: string, drawn: ReturnType<typeof bar>, value: string, tone?: Tone) => (
    <Box key={key} gap={1} alignItems="center">
      <Text dimColor>{name}</Text>
      <Box width={wide}>{drawn}</Box>
      <Text tabular color={tone}>{value}</Text>
    </Box>
  )
  return (
    <Box columnGap={2} alignItems="center">
      {gauge('time', 'Today', timeBar(shown, look, wide), time!.value, time!.tone)}
      {isWide && gauge('split', 'You / agents', splitBar(shown, look, wide), '')}
      {columns >= 46 && (
        <Box gap={1}>
          <Text dimColor>CI</Text>
          <Text color={ci!.tone}>{ci!.value}</Text>
        </Box>
      )}
      {columns >= 100 && (
        <Box gap={1}>
          <Text dimColor>Week</Text>
          <Text mono color="claude">{spark(look.week.map(day => day.minutes))}</Text>
        </Box>
      )}
      {columns >= 120 && out && <Text color={out.tone}>{out.value}</Text>}
    </Box>
  )
}

export function bandLook(shown: Shown, band: 'line' | 'tickets' | 'gauges', look: StockpotLook, agents: FieldAgent[]) {
  return band === 'line' ? lineLook(shown, look, agents) : band === 'tickets' ? ticketsLook(shown, look, agents) : gaugesLook(shown, look, agents)
}
