/**
 * Stockpot in Claude Code: the day's time, CI and the agents, on one stove.
 *
 * `stove.ts` keeps the look current by asking the `stockpot` binary, `actions.ts`
 * is what the buttons do, `views.tsx` and `panel.tsx` draw, and `../lib` holds
 * the rules. The binary does the accounting; this only shows it.
 */

import type { Register } from 'claude-code'

import { BANDS, changeViews, CORNERS, asText, findErrand, handToClaude, PANE, placeCard, readOut, sendAgent, setDemo, settleViews, show, showCard, togglePause } from './actions.ts'
import { panel } from './panel.tsx'
import { readIsDemo, readViews, type Engine } from './state.ts'
import { findSpymaster, follow, goOn, light, look, putOut, track, wishes } from './stove.ts'
import { band, beside, corner, CORNER_POT, statusRow } from './views.tsx'

const SUMMARY = 'Your day, your CI and your agents in one panel'
const HINT = '[ci | agents | views | fix | send | demo | help]'
const HELP = `/stockpot                  open the panel
/stockpot ci | agents | views
/stockpot fix              have Claude fix the red CI
/stockpot send [task]      write a brief for a cloud agent (needs Spymaster)
/stockpot pause            no more break nudges today
/stockpot week | month     time reports
/stockpot reset            set today back to zero (asks first)
/stockpot card             the small floating card, in the desktop app
/stockpot band line|tickets|gauges|alerts|off
/stockpot corner pot|meter|off
/stockpot rows on|off      a row under your status line, in the terminal
/stockpot demo             a sample day, no binary needed
/stockpot status           everything as text`

async function enroll($: Engine): Promise<void> {
  try {
    await $.command.register({ name: 'stockpot', description: SUMMARY, argumentHint: HINT })
  } catch {
    $.ui.toast('Another command is called /stockpot, so this one is missing. The Stockpot button above the prompt still opens the panel.')
  }
}

export const register: Register = (on, options) => {
  wishes.nudges = options.nudges !== false
  wishes.views = {
    band: BANDS.find(one => one === options.band) ?? 'line',
    corner: CORNERS.find(one => one === options.corner) ?? 'pot',
    card: options.card === true,
    rows: options.rows === true,
  }

  on('session.start', async ($, e, next) => {
    await enroll($)
    // With nobody to look at it, there is nothing to draw and no day to track.
    if (e.isInteractive !== false) {
      await settleViews($)
      await light($)
      void findSpymaster($)
      void placeCard($).catch(() => {})
    }
    return next(e)
  })

  // The desktop app may join a session that is already running.
  on('session.attach', async ($, e, next) => {
    if (e.surface === 'desktop') void placeCard($).catch(() => {})
    return next(e)
  })

  on('session.end', async ($, e, next) => {
    // After /clear and /resume another conversation goes on in this window, and
    // no session.start comes for it: the pot stays on.
    if (e.reason === 'clear' || e.reason === 'resume') await goOn($)
    else await putOut($)
    return next(e)
  })

  on('turn.start', async ($, e, next) => {
    // An agent's own turns are part of the turn that sent it.
    if (e.agentId === undefined) void track($, 'prompt').then(() => look($))
    return next(e)
  })

  on('turn.complete', async ($, e, next) => {
    const done = await next(e)
    if (e.agentId === undefined) void track($, 'stop').then(() => look($))
    return done
  })

  // Tells the monitor where the session moved to, and to look again after a push.
  on('classic.PostToolUse', async ($, e, next) => {
    if (e.tool_name === 'Bash' || e.tool_name === 'EnterWorktree' || e.tool_name === 'ExitWorktree') {
      // What the tool printed can be long and is not asked for.
      const { hook_event_name, session_id, cwd, tool_name, tool_input } = e
      void follow($, 'post-tool-use', { hook_event_name, session_id, cwd, tool_name, tool_input })
    }
    return next(e)
  })

  on('command.run', { command: 'stockpot' }, async ($, e) => {
    const [, first = '', rest = ''] = /^\s*(\S*)\s*([\s\S]*)$/.exec(e.args ?? '') ?? []
    const word = rest.trim().toLowerCase()
    const orText = async (isPlaced: boolean) => (isPlaced ? {} : { text: await asText($) })
    switch (first.toLowerCase()) {
      case '':
      case 'open':
      case 'today':
      case 'refresh':
        return orText(await show($, 'today'))
      case 'ci':
      case 'agents':
      case 'views':
        return orText(await show($, first.toLowerCase() as 'ci' | 'agents' | 'views'))
      case 'reset':
        return (await show($, 'reset')) ? {} : { text: 'To set today back to zero, run: stockpot garlic reset' }
      case 'fix': {
        const errand = await findErrand($, 'red')
        if (!errand) return { text: 'CI is not red here, so there is nothing to fix.' }
        await handToClaude($, errand)
        return {}
      }
      case 'send': {
        const task = rest.trim() || ((await findErrand($, 'red')) ?? (await findErrand($, 'pins')))?.forAgent
        if (!task) return { text: 'Nothing here needs an agent right now. Say what it should do: /stockpot send <task>' }
        await sendAgent($, task)
        return {}
      }
      case 'pause':
        return { text: await togglePause($) }
      case 'week':
      case 'month': {
        const title = first.toLowerCase() === 'week' ? 'This week' : 'This month'
        const text = await readOut($, title, [`--${first.toLowerCase()}`])
        return (await show($, 'report')) ? {} : { text }
      }
      case 'card':
        return (await showCard($)).isPlaced ? {} : { text: 'The card floats in the desktop app. Here, /stockpot opens the panel.' }
      case 'demo': {
        await setDemo($, !(await readIsDemo($)) || word === 'on')
        if (!(await readIsDemo($))) return { text: 'Back to your own day.' }
        return orText(await show($, 'today'))
      }
      case 'band': {
        const chosen = BANDS.find(one => one === word)
        if (!chosen) return { text: `The band can be ${BANDS.join(', ')}. It is ${(await readViews($)).band}.` }
        await changeViews($, { band: chosen })
        return { text: `Band: ${chosen}.` }
      }
      case 'corner': {
        const chosen = CORNERS.find(one => one === word)
        if (!chosen) return { text: `The corner can be ${CORNERS.join(', ')}. It is ${(await readViews($)).corner}.` }
        await changeViews($, { corner: chosen })
        return { text: `Corner: ${chosen}.` }
      }
      case 'rows': {
        if (word !== 'on' && word !== 'off') return { text: `The row under your status line is ${(await readViews($)).rows ? 'on' : 'off'}. Say on or off.` }
        await changeViews($, { rows: word === 'on' })
        return { text: `Row under your status line: ${word}.` }
      }
      case 'status':
        return { text: await asText($) }
      case 'help':
        return { text: HELP }
      default:
        return { text: `There is no "${first}".\n\n${HELP}` }
    }
  })

  on('ui.message', { element: CORNER_POT }, async ($, e, next) => {
    void show($, 'today')
    return next(e)
  })

  on('ui.fault', { element: CORNER_POT }, async ($, e, next) => {
    corner.isBroken = true
    return next(e)
  })

  on('ui.render', { component: 'Pane', requestId: PANE }, ($, e) => panel($, e))

  on('ui.render', { component: 'AbovePrompt' }, async ($, e, next) => {
    if (e.props.hasSurvey) return next(e)
    return (await band($, e)) ?? next(e)
  })

  on('ui.render', { component: 'BesidePrompt' }, async ($, e, next) => (await beside($, e)) ?? next(e))

  on('ui.render', { component: 'StatusLine' }, async ($, e, next) => {
    const row = await statusRow($, e)
    if (!row) return next(e)
    const { Box } = $.ui.resolve(e)
    return (
      <Box flexDirection="column">
        {await next(e)}
        {row}
      </Box>
    )
  })
}
