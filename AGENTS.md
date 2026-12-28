# JBash for agents

A Bash-style shell for macOS on a patched [Brush](vendor/brush-core) core. It runs common reads inside the shell with JUtils from a sibling checkout, `../JUtils`.

## Tools

For first use, updates or missing fast paths on macOS, follow the [agent setup guide](https://github.com/JudeMurphy/JUtils/blob/main/docs/agent-setup.md). Run the read-only `check-agent-tools.py` if installed. Older installers can ignore `--check`. Confirm the approved project before configuring MCP.

- Run shell commands with JBash (`jbash -c '...'`), file reads, searches and edits with JUtils (`jutils batch`, `jutils grep`, `jutils edit`), and several light commands at once with JTerm (`jterm-jobs run`). The skills are in `.agents/skills/jbash` here and in the JUtils and JTerm repositories. Use `/bin/bash` for what JBash does not know, such as `select`.
- Build the matching JUtils release with its library. The session test requires an absolute path to the trusted library. Run `JCORE="$PWD/../JUtils/target/release/libjcore.dylib" JBASH_TEST_JUTILS="$PWD/../JUtils/target/release/jutils" jutils run cargo test --release --locked --offline -- --include-ignored`.

## Rules

- Same output, exit code and `PIPESTATUS` as macOS Bash and Bash 5.3. Where the two differ, say which one is followed.
- A fast path prepares its whole answer before it writes. If anything is unclear, the ordinary programs run. `--no-fuse` turns all of them off.
- Every fix gets a test that fails without it. Compare with `--no-fuse` and `/bin/bash` in `tests/fusion.rs`.
- Known differences are listed in `docs/compatibility.md`, `SKILL.md` and the README. Try each one again before a release and delete those that are gone.
- A new or changed option, limit or default changes `.agents/skills/jbash/SKILL.md` and `docs/guide.md` in the same commit.
