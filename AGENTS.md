# Instructions for AI agents (Claude Code, Codex, Copilot, Cursor and others)

RustyAmp is a Rust media player (eframe/egui UI, cpal audio, ffmpeg for video and live TV,
SQLite library, MCP server). The repository is <https://github.com/Sepiidae/rustyamp>; use the
`gh` CLI for GitHub.

## Track every change with a GitHub issue

Every change you make to this repository (feature, bug fix, refactor, docs, packaging, CI,
release) must have a GitHub issue that describes it. No untracked changes.

1. **Before you start**, look for an existing issue:
   `gh issue list -R Sepiidae/rustyamp --state open --search "<keywords>"`.
   If none fits, create one:

   ```sh
   gh issue create -R Sepiidae/rustyamp --title "<short imperative summary>" \
     --label <bug|enhancement|documentation> --body "<what and why; acceptance criteria>"
   ```

   - Title: what will change ("Play intro clip on first launch"), not how.
   - Body: the request or problem, why it matters, and how you'll know it's done.
   - Label: `bug` for defects, `enhancement` for features and other improvements,
     `documentation` for docs-only changes.
   - Several unrelated changes in one request → one issue each.
2. **While you work**, comment on the issue with anything a later reader needs: decisions,
   trade-offs, things you ruled out, test results (`gh issue comment <n> --body "..."`).
3. **Reference the issue in every commit and pull request.** Put `Fixes #<n>` (or `Refs #<n>`
   for partial work) in the commit message body or PR description so GitHub links them and
   closes the issue when it lands on `main`.
4. **When done**, if the issue wasn't closed by a commit, close it with a comment summarising
   what shipped and how it was verified: `gh issue close <n> --comment "..."`.
   If you stop before finishing, leave a comment saying what is left.

Don't put secrets, tokens, personal data or the contents of the user's library in issues:
the repository is public.

## Working conventions

- Build: `cargo build --release`. Tests: `cargo test`. Both must pass before you commit.
- `main` is protected: no force pushes, no deletion, and changes land through a pull request
  whose **CI passed** check (`.github/workflows/ci.yml`, Linux/macOS/Windows) is green. Work on a
  branch, open a PR that says `Fixes #<n>`, and merge once CI passes.
- Run the app against a scratch data directory: `RUSTYAMP_DATA_DIR=/some/tmp/dir`. Never touch
  the user's real data directory. `RUSTYAMP_SCREENSHOT=out.png` saves a screenshot after 5 s
  (`RUSTYAMP_SCREENSHOT_DELAY=<seconds>` to change that). `RUSTYAMP_LAN=off` stops it searching
  the network, so only saved devices (`media_servers.json`, `tv_devices.json`) are used.
- Bundled skins, icons and the intro clip are generated and original
  (`cargo run --example gen_skins`, `scripts/make_intro.sh`). Don't add third-party skins,
  audio or art.
- Releases: bump `version` in `Cargo.toml`, then push a `v<version>` tag. Ask the user first:
  a tag publishes installers, the update feed, the apt/dnf repositories and the Homebrew cask.
  See "Updates" in README.md.
- Never change the MSI `UpgradeCode` in `packaging/windows/rustyamp.wxs`.
