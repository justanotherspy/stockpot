## Summary

<!-- What does this change do, and why? Link the issue it closes, if any.
This text is public: say what a run showed in your own words, with made-up
values, and never paste its output. -->

## Changes

-

## Checklist

- [ ] `just check` passes on the last commit (there is no CI behind it)
- [ ] `just ci` passes too, for a change to dependencies (`Cargo.toml`, `Cargo.lock`, `deny.toml`), `scripts/` or `.github/`
- [ ] Tests added or updated where behaviour changed, and none touches the real home directory or the network
- [ ] `CHANGELOG.md` has a line under `## Unreleased` for what a user would notice
- [ ] Docs updated where behaviour or a rule changed (`README.md`, `docs/`, `CLAUDE.md` or `.claude/rules/`)
- [ ] Nothing personal and no secret in the diff, the commit messages or this text
- [ ] No new dependency without asking the maintainer first
- [ ] A command this adds that would change anything prints a plan and changes nothing unless `--apply` is given
- [ ] The four commands the plugin stands on keep their output (`CLAUDE.md` § Layout)
