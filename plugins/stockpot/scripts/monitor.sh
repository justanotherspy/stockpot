#!/bin/sh
# What the plugin's monitor runs: new CI failures and reviews, as they happen.
#
# Claude Code tells Claude when a monitor ends, which costs a turn. With no
# binary or no GitHub token there is nothing to watch, and the panel says why,
# so this waits in silence instead of ending.
if command -v stockpot >/dev/null 2>&1; then
  stockpot shuck monitor stream | grep -v --line-buffered '^The shuck monitor is not streaming'
fi
exec sleep 2147483647
