# serve

The self-hosted half of stockpot. `stockpot serve` is one process that takes
dead drops and keeps garlic's shared state, and `stockpot drop` sends a drop and
looks after the queue. `stockpot serve --help` and `stockpot drop --help` list
every option. This page is what does not fit there: how to run the server, and
the API garlic speaks to it.

## Running it

```sh
GARLIC_AUTH_TOKENS="a-long-random-token" stockpot serve --data-dir /var/lib/stockpot
```

- It listens on `127.0.0.1:8787` unless `--listen` says otherwise, and speaks
  plain HTTP. Put a proxy that ends TLS in front of it (Caddy, nginx, a tunnel):
  garlic sends its token over `https://` only, or to `localhost`.
- `--data-dir` is where everything is kept: the drop queue, and under `garlic/`
  one JSON file for each token. Without it that is `stockpot/serve` in the user
  data directory (`$XDG_DATA_HOME`, else `~/.local/share`). What the server
  creates there is private to its user. One server uses a directory at a time: a
  second one is refused.
- `--trust-proxy <HEADER>` names the header the proxy writes the client's
  address into (such as `cf-connecting-ip`). Dead drops count their senders by
  that address. It is only safe behind a proxy that always sets the header.
- `--no-drop` serves garlic's state alone, and `--no-garlic` dead drops alone.
- It stops on SIGINT or SIGTERM after the requests in hand, and exits 0. It
  exits 1 when it could not run and 2 for a usage or configuration error. What
  it has to say goes to stderr, a line at a time.

### Environment

| variable | what it sets |
| --- | --- |
| `GARLIC_AUTH_TOKENS` | The tokens garlic's state accepts, comma separated. Each token is one shared day of its own. With none, every request is answered 401. |
| `GARLIC_TZ` | A time zone by name, such as `Europe/London`. Every machine's day is then kept in that zone (see [Whose day it is](#whose-day-it-is)). A name the server's machine does not know stops it from starting. |
| `TZ` | The server's own time zone. It decides the day only for a garlic too old to say what its clock reads, and only when `GARLIC_TZ` is not set. A name the server's machine does not know is read as UTC, and the server says so at start. |
| `SLACK_BOT_TOKEN`, `SLACK_CHANNEL_ID` | Where drops are delivered. Without both, drops are queued and not delivered. |
| `ALLOWED_ORIGIN` | The one origin a browser may post a drop from (default `https://justanotherspy.com`). |
| `GLOBAL_HOURLY_CEILING` | How many drops an hour are taken from everyone together (default 20, 0 for no ceiling). |

A token is a secret. The server keeps none of them on disk: a state file is
named by the SHA-256 of its token.

## garlic's shared state

garlic accounts time on the machine it runs on. With `GARLIC_URL` and
`GARLIC_TOKEN` set, it also sends the day's closed intervals here, and the
server merges the intervals of every machine that sends the same token into one
total. Point every machine at the proxy in front of the server:

```sh
export GARLIC_URL="https://garlic.example.com"
export GARLIC_TOKEN="a-long-random-token"
```

### Whose day it is

A tracking day begins at `reset_hour` (2 by default) and the bedtime nudge
belongs to the hour before it. Both need a time zone, and the server's own is
rarely the user's. So the day follows, in this order:

1. `GARLIC_TZ`, when the server has it: one zone for every machine.
2. Otherwise the clock of the machine that sends the request. garlic says how
   far its clock is from UTC with each request (`utc_offset_seconds`).
3. For a client that does not say (a garlic from before stockpot, a script):
   the server's own zone, which is `TZ` or the system's.

Without `GARLIC_TZ`, machines in different zones do not agree on when the day
ends: the first to pass its own `reset_hour` closes the day for all of them. A
laptop and cloud sessions on UTC are the usual case. Set `GARLIC_TZ` to the zone
you live in and they share one day. The server says at start which of the two it
is doing.

A stored day that is ahead of the sender's own is kept, so a machine further
west, or one with a later `reset_hour`, does not end a day another machine has
begun, and never moves the date back. Time zones and reset hours together can
put two machines' days up to three dates apart, and a date further ahead than
that is taken for a wrong clock and closed. What a machine that is behind sends
from before the day began was yesterday's, and is left out of today.

A new day begins at the `reset_hour` of the machine that starts it, which can
be hours before its first request. What other machines had already sent of
those hours moves into the new day with it, and only the time before goes into
the history, so no minute is counted in two days.

### The API

Every `/v1` request carries `Authorization: Bearer <token>`. The token is
checked before the body is read. A body is JSON, at most 2 MiB (2,097,152
bytes), and may be empty, which means the defaults.

| request | what it does |
| --- | --- |
| `GET /health` | No token. 200 with `{"status":"ok","redis":"ok","version":"…"}`, or 503 with `degraded` and `down` when the state directory cannot be read. The key is still called `redis`, as clients of the original backend know it. |
| `GET /version` | No token. `{"name":"garlic-backend","version":"…"}`. |
| `GET /v1/state` | The state, after closing a day that is over. The query may give `reset_hour` and `utc_offset_seconds`. Changes nothing else, so it is the request for a script or `curl`. |
| `POST /v1/intervals` | Merge a machine's closed intervals into the day and answer with the merged state. |
| `POST /v1/reset` | Zero today: the total, the intervals, the nudges given, the pause. Earlier days stay. |
| `POST /v1/ignore` | Pause nudges for the day. `"set": true` or `false` says which; without it the pause is flipped. |

Every body may carry these, and each has a default:

| field | default | meaning |
| --- | --- | --- |
| `reset_hour` | 2 | The hour the day begins. |
| `nudge_thresholds_minutes` | 30, 60, … 240 | The totals at which to nudge. |
| `utc_offset_seconds` | none | What the sender's clock reads, as seconds east of UTC. More than 18 hours either way is refused. |

garlic sends more of its settings than these, and a later one may send more
still. A field the server does not read is passed by.

`POST /v1/intervals` also takes:

```json
{
  "intervals": [
    { "session_id": "b7c1…", "kind": "agent", "start": 1773655200.0, "end": 1773656100.0 }
  ],
  "check_nudges": false
}
```

- `kind` is `agent` (the agent was generating) or `user` (the person was
  reading, thinking or typing). `start` and `end` are Unix seconds.
- The intervals of a `session_id` replace what the server holds for that
  session from their earliest `start` on, so a machine sends its whole day each
  time and sending it twice changes nothing. What the server holds of the
  session from before that is kept: a machine whose own day has just begun no
  longer sends the hours before, and they are still part of the shared day.
  Sessions it does not name are kept: those are other machines.
- The total is the union of everything held, so two agents over the same hour
  are one hour.
- With `check_nudges`, which garlic sets for a prompt when `GARLIC_SYNC=blocking`,
  the answer says which threshold the merged total has newly reached and
  whether it is bedtime. Without it, nudges are left alone.

Every `/v1` request answers the same way:

```json
{
  "state": {
    "date": "2026-03-16",
    "accumulated_minutes": 15.0,
    "nudges_given": [],
    "ignored": false,
    "bedtime_nudge_given": false,
    "history": [{ "date": "2026-03-15", "minutes": 212.5 }],
    "intervals": [
      { "session_id": "b7c1…", "kind": "agent", "start": 1773655200.0, "end": 1773656100.0 }
    ],
    "day_began": 1773626400.0
  },
  "crossed_threshold": null,
  "bedtime": false
}
```

- `date` is the tracking day and `accumulated_minutes` its total. `history`
  holds the last 30 days that had any time.
- `day_began` is the server's own note of when this day began, in Unix seconds.
  garlic does not read it.
- `crossed_threshold` and `bedtime` are worked out only for a
  `POST /v1/intervals` with `check_nudges`. Everywhere else they are `null` and
  `false`.
- `crossed_threshold` is the highest threshold newly reached, or `null`. Every
  threshold the total has reached is put in `nudges_given`, so a lower one does
  not fire later.
- `bedtime` is true once a night, in the hour before `reset_hour`, when no
  threshold was crossed and nudges are not paused.

What goes wrong is `{"error": "…"}` with a status: 400 for a body that is not
JSON, an interval that is not in Unix seconds or an offset no clock has, 401
without an accepted token, 500 when the state could not be read or written. A
body over the limit is answered 413.

This began as the API of garlic's own backend (axum and Redis). It differs in
three ways. A request may say what its sender's clock reads, the state notes
when its day began, and `POST /v1/events/…`, which took one hook event at a
time, is gone: garlic 0.3.1 was the only client that used it, and every garlic
since sends intervals. The state no longer carries `open` and `last_event_time`,
which only those events filled.

### What is on disk

`<data-dir>/garlic/<sha-256 of the token>.json` is one token's state, replaced
in one step each time it changes. A file that cannot be read as state is moved
beside itself as `<sha-256 of the token>.damaged` and that token starts over, so
one bad file does not stop garlic's hooks.

## Dead drops

`POST /drop` (and `POST /`) takes a message, counts it against its sender's
limits, queues it on disk and answers 202. The server posts it to Slack later
and retries when Slack is down. No answer repeats the message, and no log line
carries a message or a sender's address.

```sh
stockpot drop "hello"          # send one
stockpot drop queue            # what waits, and what was given up on
stockpot drop retry            # queue the given-up ones again
```

## The code

- `src/cli.rs`: the two command lines.
- `src/server.rs`: start-up, the data directory's lock, shutdown.
- `src/garlic/`: garlic's shared state (mounted as `serve::state`). `routes.rs`
  is the API above, `engine.rs` the day and the merge, `store.rs` the files,
  `auth.rs` the tokens. The rules of a day that garlic itself also goes by are
  not copied here: they are `garlic::day` and `garlic::intervals`, in
  `crates/garlic`.
- `src/drop/`: dead drops (mounted as `serve::dropbox`).
- `src/listener.rs`, `src/http.rs`, `src/paths.rs`: connections in, requests
  out, files.
