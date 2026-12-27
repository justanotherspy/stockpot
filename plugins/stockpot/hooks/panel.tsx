/** The panel: today, CI, the agents, and which views are on. Also the small card it folds into. */

import type { RenderInput } from 'claude-code'

import type { FieldAgent, StockpotLook, StockpotPage, StockpotViews } from '../types'
import { agentsHere, timeTone, type Tone } from '../lib/chips.ts'
import { errands } from '../lib/errands.ts'
import { FIRE } from '../lib/pot.ts'
import { count, duration, firmware, money, nextNudge, verdict } from '../lib/words.ts'
import { changeViews, GET_SPYMASTER, handToClaude, readOut, refresh, reset, sendAgent, setDemo, showCard, spymaster, start, togglePause } from './actions.ts'
import { bandLook, pot, splitBar, splitKey, timeBar, weekChart, type Shown } from './parts.tsx'
import { readBusy, readField, readHasSpymaster, readIsDemo, readLookNow, readPage, readProblem, readReport, readViews, turnTo, type Engine } from './state.ts'
import { INSTALL } from './stove.ts'

const TABS: { page: StockpotPage; label: string; hotkey: string }[] = [
  { page: 'today', label: 'Today', hotkey: 't' },
  { page: 'ci', label: 'CI', hotkey: 'c' },
  { page: 'agents', label: 'Agents', hotkey: 'a' },
  { page: 'views', label: 'Views', hotkey: 'v' },
]

/** The tab a page belongs under. */
const under = (page: StockpotPage): StockpotPage => (page === 'report' || page === 'reset' ? 'today' : page)

export async function panel($: Engine, e: RenderInput<'Pane'>) {
  const ui = $.ui.resolve(e)
  const { Box, Button, Progress, Text } = ui
  const isTerminal = e.surface === 'terminal'
  const shown: Shown = { ui, columns: Math.max(28, e.props.bodyColumns), isTerminal }
  const look = await readLookNow($)
  if (!look) return empty($, shown)
  const agents = await readField($)
  if (e.props.placement === 'widget') return card(shown, look, agents)
  const page = await readPage($)
  const busy = await readBusy($)
  const isDemo = await readIsDemo($)
  return (
    <Box flexDirection="column" gap={1}>
      <Box columnGap={1} flexWrap="wrap">
        {TABS.map(tab => (
          <Button key={`tab-${tab.page}`} hotkey={tab.hotkey} label={tab.label} variant={tab.page === under(page) ? 'primary' : 'secondary'} onPress={() => turnTo($, tab.page)} />
        ))}
      </Box>
      {isDemo && (
        <Box columnGap={1} flexWrap="wrap">
          <Text color="warning">This is a sample day.</Text>
          <Button key="demo-off" label="Back to mine" onPress={() => setDemo($, false)} />
        </Box>
      )}
      {await draw($, shown, page, look, agents)}
      {busy !== null && <Progress label={busy} color="claude" />}
    </Box>
  )
}

function draw($: Engine, shown: Shown, page: StockpotPage, look: StockpotLook, agents: FieldAgent[]) {
  switch (page) {
    case 'today':
      return today($, shown, look, agents)
    case 'ci':
      return ci($, shown, look)
    case 'agents':
      return field($, shown, look, agents)
    case 'views':
      return views($, shown, look, agents)
    case 'report':
      return report($, shown)
    case 'reset':
      return askReset($, shown, look)
  }
}

/** Before there is a look: the binary is missing, or has not answered yet. */
async function empty($: Engine, { ui }: Shown) {
  const { Box, Button, Code, Progress, Text } = ui
  const problem = await readProblem($)
  if (problem === null) return <Progress label="Putting the pot on" color="claude" />
  return (
    <Box flexDirection="column" gap={1}>
      <Text weight="bold" size="heading">The stove is cold</Text>
      <Text>{problem}</Text>
      <Code language="sh" source={INSTALL} />
      <Text dimColor>It is one program with no account and no server. Once it is there, look again.</Text>
      <Box columnGap={1} flexWrap="wrap">
        <Button key="again" label="Look again" variant="primary" onPress={() => refresh($)} />
        <Button key="demo" label="Show me a sample day" onPress={() => setDemo($, true)} />
        <Button key="copy" label="Copy the command" onPress={press => $.ui.copy({ text: INSTALL, surface: press.surface })} />
      </Box>
    </Box>
  )
}

// ----------------------------------------------------------------------- today

function today($: Engine, shown: Shown, look: StockpotLook, agents: FieldAgent[]) {
  const { ui, columns, isTerminal } = shown
  const { Box, Button, Text } = ui
  // Under a wide transcript the panel is broad and low: it goes in two halves there.
  const isBroad = isTerminal && columns >= 100
  const half = isBroad ? 58 : Math.min(62, columns)
  const picture = pot(shown, look, agents, { key: 'stockpot-pot', width: 150 })
  const beside = picture && columns >= 44
  const wide = isTerminal ? half - (beside ? 14 : 0) : columns
  const hero = (
    <Box columnGap={2} alignItems="center" flexDirection={beside ? 'row' : 'column'}>
      {picture}
      <Box flexDirection="column" flexGrow={1} width={isTerminal ? wide : undefined}>
        <Box gap={1} alignItems="center">
          <Text weight="bold" size="title" tabular color={timeTone(look)}>{duration(look.minutes)}</Text>
          {look.target !== undefined && <Text dimColor tabular>of {duration(look.target)}</Text>}
        </Box>
        {timeBar(shown, look, wide)}
        <Text dimColor>{nextNudge(look)}</Text>
      </Box>
    </Box>
  )
  const split = (
    <Box flexDirection="column">
      {splitBar(shown, look, half)}
      {splitKey(shown, look)}
    </Box>
  )
  const week = look.week.length > 0 && weekChart({ ...shown, columns: half }, look)
  const facts = (
    <Box flexDirection="column">
      {fact(shown, 'CI', `${verdict(look.ci)}${look.ci.target ? ` on ${look.ci.target}` : ''}`, FIRE[look.ci.verdict])}
      {fact(shown, 'Agents', agentsHere(look))}
      {look.pins.total > 0 && fact(shown, 'Pins', look.pins.unpinned ? `${look.pins.unpinned} of ${look.pins.total} actions not pinned` : `all ${look.pins.total} actions pinned`, look.pins.unpinned ? 'warning' : undefined)}
      {(look.toolchain.due.length > 0 || look.toolchain.missing > 0) && fact(shown, 'Tools', tools(look))}
      {look.laptop !== undefined && look.laptop.firmware > 0 && fact(shown, 'Firmware', `${firmware(look.laptop)} (stockpot stove)`, look.laptop.urgent ? 'warning' : undefined)}
      {look.laptop?.backup !== undefined && fact(shown, 'Backup', `${look.laptop.backup}${look.laptop.isBackedUp ? '' : ' (stockpot freeze)'}`)}
      {look.mail.unseen !== undefined && fact(shown, 'Imbox', `${look.mail.unseen} unseen`)}
      {look.drops.queued + look.drops.dead > 0 && fact(shown, 'Drops', `${look.drops.queued} queued, ${look.drops.dead} dead`, look.drops.dead ? 'error' : undefined)}
    </Box>
  )
  return (
    <Box flexDirection="column" gap={1}>
      {isBroad ? (
        <Box columnGap={4}>
          <Box flexDirection="column" gap={1} width={half}>
            {hero}
            {split}
          </Box>
          <Box flexDirection="column" gap={1} flexGrow={1}>
            {week}
            {facts}
          </Box>
        </Box>
      ) : (
        <Box flexDirection="column" gap={1}>
          {hero}
          {split}
          {week}
          {facts}
        </Box>
      )}

      <Box columnGap={1} flexWrap="wrap">
        <Button key="refresh" hotkey="r" label="Refresh" variant="primary" onPress={() => refresh($)} />
        {!look.isPaused && (
          <Button
            key="pause"
            hotkey="p"
            label="No more nudges today"
            onPress={async () => {
              await togglePause($)
            }}
          />
        )}
        <Button key="week" hotkey="w" label="Week" onPress={() => openReport($, 'This week', ['--week'])} />
        <Button key="month" hotkey="m" label="Month" onPress={() => openReport($, 'This month', ['--month'])} />
        <Button key="reset" label="Reset the day" onPress={() => turnTo($, 'reset')} />
      </Box>
    </Box>
  )
}

/** What the toolchain needs, by name while the names are few. */
function tools({ toolchain: { due, missing } }: StockpotLook): string {
  if (!due.length) return `${missing} not installed`
  return `${due.length <= 4 ? due.join(', ') : `${due.length} modules`} due (run stockpot restock)`
}

function fact({ ui }: Shown, name: string, value: string, tone?: Tone) {
  const { Box, Text } = ui
  return (
    <Box key={name} gap={1}>
      <Box width={8}>
        <Text dimColor>{name}</Text>
      </Box>
      <Text color={tone} wrap="truncate-end">{value}</Text>
    </Box>
  )
}

export async function openReport($: Engine, title: string, argv: string[]): Promise<void> {
  start($, 'Adding it up', async () => {
    await readOut($, title, argv)
    await turnTo($, 'report')
  })
}

async function report($: Engine, { ui }: Shown) {
  const { Box, Button, Text } = ui
  const now = await readReport($)
  return (
    <Box flexDirection="column" gap={1}>
      <Text weight="bold" size="heading">{now?.title ?? 'Report'}</Text>
      <Box mono flexDirection="column">
        {(now?.text ?? '').split('\n').map(line => (
          <Text wrap="truncate-end">{line || ' '}</Text>
        ))}
      </Box>
      <Box>
        <Button key="back" label="Back" variant="primary" autoFocus onPress={() => turnTo($, 'today')} />
      </Box>
    </Box>
  )
}

function askReset($: Engine, { ui }: Shown, look: StockpotLook) {
  const { Box, Button, Text } = ui
  return (
    <Box flexDirection="column" gap={1}>
      <Text>Set today back to zero? The {duration(look.minutes)} tracked so far are gone for good. Earlier days stay.</Text>
      <Box columnGap={1}>
        <Button key="keep" label="Keep it" variant="primary" autoFocus onPress={() => turnTo($, 'today')} />
        <Button key="reset-yes" label="Reset the day" onPress={() => start($, 'Resetting', () => reset($))} />
      </Box>
    </Box>
  )
}

// -------------------------------------------------------------------------- CI

async function ci($: Engine, shown: Shown, look: StockpotLook) {
  const { ui } = shown
  const { Box, Button, Link, Text } = ui
  const { ci: now, pins } = look
  const jobs = errands(look)
  const hasSpymaster = await readHasSpymaster($)
  return (
    <Box flexDirection="column" gap={1}>
      <Box flexDirection="column">
        <Box gap={1}>
          <Text color={FIRE[now.verdict]}>●</Text>
          <Text weight="bold" size="heading" color={FIRE[now.verdict]}>
            {now.verdict === 'unknown' ? 'No pull request to watch' : now.verdict === 'passing' ? 'All checks pass' : now.verdict === 'running' ? 'Checks are running' : `${count(Math.max(1, now.failed.length), 'check')} failed`}
          </Text>
        </Box>
        {now.title && <Text wrap="truncate-end">{now.title}</Text>}
        {now.url && now.target && <Link href={now.url}>{now.target}</Link>}
        {now.running > 0 && now.verdict !== 'running' && <Text dimColor>{count(now.running, 'check')} still running</Text>}
        {now.verdict === 'unknown' && <Text dimColor>{now.note ?? 'Push this branch and open a pull request, and it shows up here.'}</Text>}
      </Box>

      {now.failed.slice(0, 6).map((job, at) => (
        <Box key={`job-${at}`} flexDirection="column">
          <Text color="error" weight="semibold">✗ {job.name}</Text>
          {job.steps.length > 0 && <Text dimColor>  {job.steps.join(', ')}</Text>}
          {job.error && (
            <Box paddingLeft={2}>
              <Text mono wrap="wrap" maxLines={4}>{job.error}</Text>
            </Box>
          )}
        </Box>
      ))}
      {now.failed.length > 6 && <Text dimColor>and {now.failed.length - 6} more</Text>}

      {jobs.map(job => (
        <Box key={job.id} flexDirection="column">
          <Text>{job.title}</Text>
          <Box columnGap={1} flexWrap="wrap">
            <Button key={`claude-${job.id}`} label="Have Claude do it" variant={job === jobs[0] ? 'primary' : 'secondary'} onPress={() => handToClaude($, job)} />
            {hasSpymaster && <Button key={`agent-${job.id}`} label="Send an agent" onPress={() => sendAgent($, job.forAgent)} />}
          </Box>
        </Box>
      ))}
      {pins.total > 0 && pins.unpinned === 0 && <Text dimColor>All {pins.total} workflow actions are pinned to a commit.</Text>}
      <Box>
        <Button key="refresh" hotkey="r" label="Ask GitHub again" variant={jobs.length ? 'secondary' : 'primary'} onPress={() => refresh($)} />
      </Box>
    </Box>
  )
}

// ------------------------------------------------------------------ the agents

const STANDING: Record<FieldAgent['status'], [string, Tone]> = {
  running: ['at work', 'claude'],
  'needs-you': ['needs you', 'warning'],
  done: ['back', 'success'],
  stopped: ['stopped', 'inactive'],
  capped: ['out of money', 'warning'],
  failed: ['failed', 'error'],
}

async function field($: Engine, shown: Shown, look: StockpotLook, agents: FieldAgent[]) {
  const { ui, columns, isTerminal } = shown
  const { Box, Button, Text } = ui
  const hasSpymaster = await readHasSpymaster($)
  const now = await $.clock.now()
  const jobs = errands(look)
  const wide = Math.min(24, columns - 4)
  return (
    <Box flexDirection="column" gap={1}>
      <Text>{agentsHere(look)}.{agents.length ? ` ${count(agents.length, 'mission')} from Spymaster:` : ''}</Text>
      {agents.slice(0, 6).map(agent => {
        const [standing, tone] = STANDING[agent.status]
        const cost = agent.isTraining ? 'free' : `${money(agent.spentCents)}${agent.capCents === undefined ? '' : ` of ${money(agent.capCents)}`}`
        return (
          <Box key={agent.id} flexDirection="column">
            <Box gap={1}>
              <Text color={tone}>●</Text>
              <Text weight="bold">{agent.codename}</Text>
              <Text color={tone}>{standing}</Text>
              <Text dimColor tabular>
                {duration(((agent.endedAt ?? now) - agent.startedAt) / 60_000)} · {cost}
              </Text>
            </Box>
            <Text dimColor wrap="truncate-end">{isTerminal ? '  ' : ''}{agent.title}</Text>
            {agent.capCents !== undefined && !agent.isTraining && (
              <Box width={isTerminal ? wide : '50%'}>{timeBar(shown, { ...look, minutes: agent.spentCents, target: agent.capCents }, wide)}</Box>
            )}
          </Box>
        )
      })}

      {jobs.length > 0 && (
        <Box flexDirection="column">
          <Text weight="semibold">Worth sending one for</Text>
          {jobs.map(job => (
            <Box key={job.id} columnGap={1} flexWrap="wrap">
              <Text>{job.title}</Text>
              <Button key={`agent-${job.id}`} label={hasSpymaster ? 'Write the brief' : 'Have Claude do it'} onPress={() => (hasSpymaster ? sendAgent($, job.forAgent) : handToClaude($, job))} />
            </Box>
          ))}
          {hasSpymaster && <Text dimColor>You read the brief and set the most it may cost before anything is sent.</Text>}
        </Box>
      )}

      {hasSpymaster ? (
        <Box columnGap={1} flexWrap="wrap">
          <Button key="station" hotkey="s" label="Open Spymaster" variant="primary" onPress={() => spymaster($, '')} />
          <Button key="rehearse" label="Rehearse a mission, free" onPress={() => spymaster($, 'demo')} />
        </Box>
      ) : (
        <Box flexDirection="column">
          <Text>Spymaster sends agents to the cloud with a copy of this project. They come back with a patch.</Text>
          <Text mono>{GET_SPYMASTER}</Text>
          <Box>
            <Button key="copy" label="Copy the command" onPress={press => $.ui.copy({ text: GET_SPYMASTER, surface: press.surface })} />
          </Box>
        </Box>
      )}
    </Box>
  )
}

// ------------------------------------------------------------------- the views

const BAND_WORDS: Record<StockpotViews['band'], string> = {
  line: 'One quiet row.',
  tickets: 'A ticket for each fact.',
  gauges: 'Bars for the day, and who used it.',
  alerts: 'Nothing until CI is red or an agent waits.',
  off: 'Break nudges only.',
}
const BAND_NAME: Record<StockpotViews['band'], string> = { line: 'Line', tickets: 'Tickets', gauges: 'Gauges', alerts: 'Alerts only', off: 'Off' }

async function views($: Engine, shown: Shown, look: StockpotLook, agents: FieldAgent[]) {
  const { ui, columns } = shown
  const { Box, Button, Text } = ui
  const now = await readViews($)
  const pick = (key: string, label: string, isOn: boolean, change: Partial<StockpotViews>) => (
    <Button key={key} label={isOn ? `✓ ${label}` : label} variant={isOn ? 'primary' : 'secondary'} onPress={() => changeViews($, change)} />
  )
  return (
    <Box flexDirection="column" gap={1}>
      <Text dimColor>None of these uses your statusLine setting. All but the last row also show in the desktop app.</Text>
      <Box flexDirection="column">
        <Text weight="semibold">Above the prompt</Text>
        <Box columnGap={1} flexWrap="wrap">
          {(Object.keys(BAND_NAME) as StockpotViews['band'][]).map(band => pick(`band-${band}`, BAND_NAME[band], now.band === band, { band }))}
        </Box>
        <Text dimColor>{BAND_WORDS[now.band]}</Text>
        {now.band !== 'alerts' && now.band !== 'off' && bandLook({ ...shown, columns: columns - 2 }, now.band, look, agents)}
      </Box>
      <Box flexDirection="column">
        <Text weight="semibold">Beside the prompt</Text>
        <Box columnGap={1} flexWrap="wrap">
          {pick('corner-pot', 'Pot', now.corner === 'pot', { corner: 'pot' })}
          {pick('corner-meter', 'Meter', now.corner === 'meter', { corner: 'meter' })}
          {pick('corner-off', 'Off', now.corner === 'off', { corner: 'off' })}
        </Box>
        <Text dimColor>Desktop app and fullscreen terminal. The fire is CI, the level is your day, steam means agents are at work.</Text>
      </Box>
      <Box flexDirection="column">
        <Text weight="semibold">Floating card</Text>
        <Box columnGap={1} flexWrap="wrap">
          {pick('card-on', 'Open by itself', now.card, { card: true })}
          {pick('card-off', 'Only when asked', !now.card, { card: false })}
          <Button key="card-now" label="Float it now" onPress={() => showCard($)} />
        </Box>
        <Text dimColor>Desktop app. This panel, folded into a small card over the chat.</Text>
      </Box>
      <Box flexDirection="column">
        <Text weight="semibold">Under your status line</Text>
        <Box columnGap={1} flexWrap="wrap">
          {pick('rows-on', 'On', now.rows, { rows: true })}
          {pick('rows-off', 'Off', !now.rows, { rows: false })}
        </Box>
        <Text dimColor>Terminal only. Your own status line stays as it is.</Text>
      </Box>
    </Box>
  )
}

// -------------------------------------------------------------------- the card

/** The panel at a glance. A press may not reach a button here, so there is none. */
function card(shown: Shown, look: StockpotLook, agents: FieldAgent[]) {
  const { Box, Text } = shown.ui
  return (
    <Box gap={2} alignItems="center">
      {pot(shown, look, agents, { key: 'stockpot-card', width: 96 })}
      <Box flexDirection="column" flexGrow={1}>
        <Box gap={1}>
          <Text weight="bold" tabular color={timeTone(look)}>{duration(look.minutes)}</Text>
          {look.target !== undefined && <Text dimColor tabular>of {duration(look.target)}</Text>}
        </Box>
        <Text color={FIRE[look.ci.verdict]}>CI {verdict(look.ci)}</Text>
        {agents.filter(agent => agent.status === 'running' || agent.status === 'needs-you').slice(0, 2).map(agent => (
          <Text key={agent.id} color={STANDING[agent.status][1]} wrap="truncate-end">
            {agent.codename} {STANDING[agent.status][0]}
          </Text>
        ))}
      </Box>
    </Box>
  )
}

