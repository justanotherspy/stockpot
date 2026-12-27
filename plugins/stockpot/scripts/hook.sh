#!/bin/sh
# One event of the session, for a Claude Code that runs this plugin's hook
# commands and not its module (hooks modules are turned off there). It hands
# the event to the binary: `stockpot hook <event>`, with what Claude Code wrote
# to stdin, and passes on what the binary prints.
#
# Where the module runs, it counts the session itself and says so in the
# environment, and this steps aside so that an event is handed over once.
# Whatever happens, it ends with 0 and prints nothing of its own: a hook of
# this plugin may never cost a session anything, and a hook that ends with 2
# would stop the prompt it was told about.

[ -n "${1:-}" ] || exit 0
[ -z "${STOCKPOT_MOD:-}" ] || exit 0
command -v stockpot >/dev/null 2>&1 || exit 0
stockpot hook "$1"
exit 0
