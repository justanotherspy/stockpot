# Changelog

What changed for someone who uses stockpot. A version's section is its tag
message and its release notes ([docs/releasing.md](docs/releasing.md)).

## Unreleased

- `stockpot` in a terminal opens a screen with a tab for each tool: what it is
  for, how things stand, and every command with its options. A welcome explains
  it all on the first visit. There are eight themes (`t`), and a small
  animated scene for each tool; `a` turns the animations off. In a pipe it still prints `stockpot status`.
- `stockpot freeze` backs up what you choose into an encrypted folder and checks it,
  and `stockpot thaw` restores all or part of it. restic does the work. stockpot
  fetches it, and `restock` keeps it current.
- `stockpot stove` shows waiting firmware updates. `stove --apply` installs them
  after checking power, disk encryption and the last backup, and asking.
- A full `restock`, `stockpot status` and `stockpot board` mention waiting firmware
  and the last backup. `restock` never installs firmware.
- `devup` is now `restock`. The old name still works, as `stockpot devup` and as
  a link. Run `stockpot link` again to get the new one.
- Prebuilt binaries and the Homebrew cask are for Linux only.
- `restock` also updates crates installed from git or from a local checkout,
  stockpot itself among them. A checkout has to be clean and on its default
  branch.
- `restock` offers to remove unused Flatpak runtimes.
- `restock --clean` shows what apt, npm, uv, Go, old Node versions, stale Rust
  builds, logs and thumbnails take up, and asks about each before it removes
  anything. `restock --clean --plan` only shows it.
- `restock` only runs on Pop!_OS, the one system its modules are written for.
- `restock` no longer counts a failed installer download as a success, verifies
  release downloads against a published sha256, and checks that most updates
  took.
- `restock` keeps pnpm and yarn on the current Node LTS, which no longer bundles
  corepack.
- `restock` also updates gocryptfs, the JetBrainsMono Nerd Font, gh extensions and
  the Grok CLI.
- `restock` refuses to run twice at once, refreshes completions after an upgrade,
  and is not fooled by a last run dated in the future.

## 0.1.0 (2026-12-25)

First release: garlic, garnish, shuck, devup and dead-drop as one binary.

- `brew install --cask justanotherspy/tap/stockpot`, for Linux on Intel
  and Arm. The Linux builds are static and run on any distribution.
- `stockpot` shows time, CI, action pins, toolchain, mail and drops at once.
  `stockpot board` keeps that on screen, and `stockpot status --json` hands it
  to a script.
- `stockpot line`, `stockpot hook` and `stockpot mcp` put all of it into Claude
  Code. `stockpot setup` wires the first two.
- `stockpot link` makes the binary answer to `garlic`, `garnish`, `shuck` and
  `devup`.
- `stockpot serve` is dead-drop's ingest and garlic's shared state in one
  server.
