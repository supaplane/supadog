# Clean-room record

supadog is an original implementation under the MIT License.

## Provenance

- Inputs used for design: public GitHub repository metadata, README/documentation summaries, and observed behavior from public project descriptions listed in [FEATURES.md](FEATURES.md).
- We did not copy source code, tests, comments, UI strings, icons, screenshots, or configuration tables from any reviewed project.
- No GPL/LGPL/AGPL project code was read into this repository or translated into it.
- The implementation was written independently for this repository from the feature requirements and local harness behavior (AO CLI JSON, T3 SQLite schema, OpenCode SQLite schema, Codex SQLite schema, Claude session metadata).

## Reference-license notes

- MIT projects: Stats, BlitzClean, macmon, OnlySwitch, Ballast, DevSweep, dev-cleaner, mac-memory-guard, SimWatchdog, claude-ram-guard, claude-vps-guard, devmon, caproom, ramroom, light-stats, MemStats.
- Apache-2.0: btop (NOTICE/patent terms if ever reusing code; we did not).
- Copyleft: iGlance (GPL-3.0), Netdata (GPL-3.0+), htop (GPL-2.0+), Glances (LGPL-3.0) — behavior only; no code copied.
- No license / all-rights-reserved: geetpurwar/Watchdog and n-WN/oom publish no LICENSE and GitHub reports `license: null`. They were used only for high-level functional observations from public documentation; no source, comments, tests, or strings were copied.
- AO/T3 gap confirmed: none of the reviewed projects documents AO or T3 integration; only ramroom documents first-class Codex support. supadog's AO/T3/OpenCode + pool-aware attribution is original work based on local schemas and public CLI behavior.

## Rust + GPUI port

The current implementation is an original Rust workspace (`crates/supadog-core`, `crates/supadog-cli`, `crates/supadog-ui`, `crates/supadog-gpui`) written from this repository's documented behaviour — the earlier Python prototype's README, architecture/feature docs, and test fixtures — plus local harness schemas (AO CLI JSON, T3/OpenCode/Codex SQLite, Claude session files). The GPUI shell follows the engineering pattern of the user's own desktop apps (windowing, off-thread polling, toolchain pin) with original supadog naming, colours, layout, and wording; no task-app chrome or third-party monitor UI was copied.

## Bundled files from others

- Brand marks from LobeHub lobe-icons (MIT) and Simple Icons (CC0). Which file comes from where is in [NOTICE.md](../crates/supadog-ui/assets/brands/NOTICE.md). The marks stay trademarks of their owners and only say which tool a row belongs to.
- The Inter and JetBrains Mono fonts (SIL Open Font License), with their licences next to them.
- The supadog mark and both sounds were made for this project. `scripts/make-logo.py` draws the mark and `scripts/make-sounds.py` makes the sounds.

## Our license

supadog code and documentation are MIT licensed. Copyright (c) 2026 Supaplane.
