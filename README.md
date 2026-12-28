# MacAmp

A classic-style desktop media player written in Rust: skinned player, 10-band equalizer,
playlist editor, retro and MilkDrop-style visualizations, video playback, live TV from
HDHomeRun tuners, a SQLite music library, and an **MCP server** so local AI assistants can
drive all of it.

Runs on macOS, Windows and Linux.

## Features

- **Audio**: MP3, AAC/M4A, FLAC, WAV, OGG Vorbis, ALAC, AIFF, decoded in pure Rust (symphonia).
  Anything else ffmpeg can read (WMA, Opus, APE, AC3, …) goes through ffmpeg automatically.
- **Video**: MP4, MKV, MOV, AVI, WebM and more, decoded by ffmpeg and synced to the audio clock.
- **Live TV**: auto-discovers HDHomeRun tuners on your LAN and shows a channel grid. One
  tuner per channel: the stream is teed to the audio and video decoders.
- **Internet radio and streams**: add any `http(s)://` URL to the playlist.
- **Visualizations**
  - In the player: classic spectrum analyzer with falling peaks, or an oscilloscope (click to switch).
  - Full-size stage, 10 presets: Hyperspace Tunnel, Nebula Drift, Spectral Fire, Waterfall,
    Kaleidoscope, Starfield Beat, Radial Burst, Liquid Plasma, Vortex Scope, Classic Analyzer.
    They use per-pixel feedback warping, beat detection and bass/mid/treble reactivity.
    Auto-cycle, fullscreen, keyboard switching.
- **Classic skins**: loads Winamp 2.x `.wsz` skins (main window, equalizer, playlist, visualizer
  colours). Four original skins are built in; install more from a file, a URL or by drag-and-drop.
- **Equalizer**: 10 bands plus preamp, 13 presets, live response curve.
- **Library**: watched folders, incremental rescans, browse by artist / genre / album, search,
  ratings, play counts, tag editing (written into the files), duplicate finder, missing-metadata
  report, saved playlists, and **Organize**, which moves or copies files into
  `Artist/Album/NN - Title` (or your own pattern), with a preview first.
- **Web remote and streaming**: a built-in web page (port 8787, QR code in the REMOTE window)
  for any phone, tablet or browser on your LAN. Control the desktop player, browse the library and
  TV channels, or play anything on the device itself (direct files, live transcode, HLS for Safari/iOS).
- **MCP server**: more than 35 tools, plus resources and prompts, for any MCP client
  (Claude Desktop, Claude Code, LM Studio, Ollama front-ends, …).

## Requirements

- Rust 1.80+ to build.
- **ffmpeg** (with ffprobe) on `PATH` for video, live TV, streams and the less common audio
  formats. Common audio formats play without it.
  - macOS: `brew install ffmpeg`
  - Windows: `winget install ffmpeg`
  - Linux: `sudo apt install ffmpeg`
- Linux build packages: `libasound2-dev libgtk-3-dev libxkbcommon-dev`.

## Build and run

```sh
cargo run --release                   # open the player
cargo run --release -- ~/Music        # open and play a folder
cargo build --release                 # binary at target/release/macamp
```

Command line:

```
macamp [FILES/FOLDERS...]   open the player (or send files to the one already open)
macamp mcp                  run the MCP server on stdio
macamp scan [FOLDER...]     add folders to the library and scan them
macamp status               print the running player's status as JSON
macamp play|pause|toggle|stop|next|previous
```

### Keyboard

| Key | Action | Key | Action |
|---|---|---|---|
| Z / X / C / V / B | prev / play / pause / stop / next | Space | play/pause |
| ← / → | seek ∓5 s | ↑ / ↓ | volume |
| N / P | next / previous visualizer preset | F | fullscreen stage (Esc exits) |
| ⌘O / Ctrl+O | open files | ⌘L / Ctrl+L | open folder |
| Delete | remove selected playlist items | Enter | play selected |

Click the time display to toggle elapsed/remaining. Click the stage for the next preset;
double-click for fullscreen. Drag files onto the window to queue them, or onto the
Library tab to import them.

## Using it with an AI assistant (MCP)

The MCP server is the same binary: `macamp mcp`. Example config for Claude Desktop
(`~/Library/Application Support/Claude/claude_desktop_config.json`) or any MCP client:

```json
{
  "mcpServers": {
    "macamp": { "command": "/path/to/macamp", "args": ["mcp"] }
  }
}
```

Claude Code: `claude mcp add macamp -- /path/to/macamp mcp`

Library tools work directly on the database, so the player doesn't need to be open. Playback
tools talk to the running player and launch it if needed.

| Area | Tools |
|---|---|
| Player | `player_status`, `player_control`, `player_seek`, `player_volume`, `player_mode`, `equalizer`, `visualization`, `player_show` |
| Queue | `queue_get`, `queue_add`, `queue_from_library`, `queue_play_index`, `queue_remove`, `queue_move`, `queue_arrange` |
| Library | `library_search`, `library_browse`, `library_track`, `library_stats`, `library_folders`, `library_scan`, `library_update_tags`, `library_bulk_update_tags`, `library_rate`, `library_organize`, `library_duplicates`, `library_missing_metadata`, `library_cleanup` |
| TV / streams | `tv_discover`, `tv_channels`, `tv_watch`, `stream_play`, `web_remote` |
| Look | `skin` (list, switch, install from URL or file) |
| Playlists | `playlist_list`, `playlist_save`, `playlist_load`, `playlist_delete`, `playlist_export_m3u` |

Prompts: `dj_set`, `clean_library`, `organize_library`. Resources: `macamp://player/status`,
`macamp://player/queue`, `macamp://library/stats`, artists, genres, tracks.

`library_organize` defaults to a dry run. Review the plan before running it with `dry_run: false`.

## Skins

Click **SKIN** in the player, or right-click any skinned window. Built in: *Midnight Chrome*,
*Neon Arcade*, *Copper Console* and *Paper Mint*. They are original artwork drawn by
`cargo run --example gen_skins`, which also draws the app icon.

Thousands of classic skins are archived at the [Winamp Skin Museum](https://skins.webamp.org).
Download a `.wsz` and choose **Install from file…**, paste its link into **Install URL**, or drop
it on the player. Installed skins go in `<data dir>/skins`. If a skin leaves out a sprite sheet,
MacAmp uses the one from Midnight Chrome. Third-party skins belong to their authors, so none are
bundled.

## Web remote

Click **REMOTE** in the player (or ask your assistant to use `web_remote`), turn it on and scan the
QR code. The URL includes an access key; **NEW KEY** revokes old links. It listens on all
interfaces on port 8787, so only enable it on networks you trust.

- **Desktop** mode: transport, seek, volume, EQ and visualizer presets, queue, library, live TV.
- **This device** mode: plays on the phone/browser. Files the browser can decode are served
  directly (with seeking); everything else, including live TV, is transcoded by ffmpeg on the fly.
  Safari and iOS get HLS.

## How it works

```
                ┌──────────── GUI (egui) ────────────┐
  control  ◀──▶ │ Core: queue, transport, EQ, video  │ ◀── tick thread (auto-advance)
  socket        └───────┬───────────────┬────────────┘
 (127.0.0.1,            │               │
  token auth)   decoder thread    VideoPlayer (ffmpeg → RGBA frames,
     ▲          symphonia/ffmpeg   paced by the audio clock)
     │                 │
  macamp mcp      ring buffer ──▶ cpal output callback (EQ, volume) ──▶ viz ring ──▶ FFT/analyzer
  (stdio JSON-RPC)                                                                    ▼
     │                                                              mini vis + stage renderer
     └──▶ SQLite library (WAL; shared by GUI, MCP and CLI)
```

Data lives in the platform data directory (`~/Library/Application Support/MacAmp`,
`%APPDATA%\MacAmp`, `~/.local/share/MacAmp`). Set `MACAMP_DATA_DIR` to use a different one.

## Installing

Every release has installers for each platform:

| Platform | Installer |
|---|---|
| macOS Apple silicon / Intel | `macamp-macos-arm64.dmg` / `macamp-macos-x86_64.dmg`: open it and drag MacAmp onto Applications. Or `brew install sepiidae/macamp/macamp` |
| Windows x64 | `macamp-windows-x86_64.msi` (adds `macamp` to PATH); portable `.zip` |
| Debian 12+ / Ubuntu 22.04+ | `macamp-linux-x86_64.deb`, or the apt repository below; portable `.tar.gz` |
| RHEL / Rocky / AlmaLinux 9 | `macamp-el9-x86_64.rpm`, or the dnf repository below |

From the DMG, link the command line tool (for `macamp mcp`) yourself:
`sudo ln -sf /Applications/MacAmp.app/Contents/MacOS/macamp /usr/local/bin/macamp`. Homebrew does this for you.

Builds are not code-signed. On macOS, right-click MacAmp.app and choose Open the first time
(Homebrew clears the quarantine flag itself). On EL9, ffmpeg comes from RPM Fusion.
On Windows, choose *More info → Run anyway*. ffmpeg is recommended for video, live TV and
uncommon formats (`brew install ffmpeg`, `winget install ffmpeg`, `apt install ffmpeg`).

## Updates

- **Windows and macOS**: MacAmp checks once a day (turn this off in the ☰ menu). When a newer
  version exists it offers to download it and verifies its SHA-256; on Windows it runs the MSI, on
  macOS it opens the DMG and swaps in the new MacAmp.app. Command line: `macamp update` or
  `macamp update --check`.
- **Homebrew**: `brew upgrade --cask macamp` (the app points you there instead of updating itself).
- **Linux**: add the package repository and your system updater handles it:

  ```sh
  # Debian / Ubuntu
  echo "deb [trusted=yes] https://sepiidae.github.io/macamp/apt stable main" | sudo tee /etc/apt/sources.list.d/macamp.list
  sudo apt update && sudo apt install macamp
  # RHEL / Rocky / AlmaLinux 9
  sudo curl -fsSL -o /etc/yum.repos.d/macamp.repo https://sepiidae.github.io/macamp/rpm/el9/macamp.repo
  sudo dnf install macamp
  ```

  (If the repository is signed, see its landing page for the `signed-by` form.) The `.tar.gz`
  build updates itself in place.

### How the release pipeline fits together

```
git tag v0.2.0 && git push --tags
        │
        ▼
.github/workflows/release.yml
  build (matrix) ─ macOS .dmg ─ Ubuntu 22.04 .deb/.tar.gz ─ Windows .msi/.zip
  build-el9 (AlmaLinux 9 container) ─ .rpm
        │
        ▼
  release ─ GitHub release with every installer
          ─ latest.json  ← the update manifest the app reads
                           (version, notes, per-platform url + sha256)
          ─ gh-pages branch:
              apt/  dists/stable/…  pool/main/m/macamp/*.deb   (apt-ftparchive)
              rpm/el9/  repodata/…  x86_64/*.rpm  macamp.repo   (createrepo_c)
              latest.json, index.html, macamp.gpg (if signed)
          ─ Sepiidae/homebrew-macamp: Casks/macamp.rb (new version + DMG sha256s)
```

| File | Role |
|---|---|
| `src/update.rs` | Update check, download, checksum, install |
| `packaging/repo/manifest.py` | Writes `latest.json` |
| `packaging/repo/publish-repos.sh` | Adds a release to the apt and dnf repositories |
| `packaging/windows/macamp.wxs` | MSI (WiX v5). Its `UpgradeCode` must never change |
| `packaging/macos/bundle.sh`, `dmg.sh` | `.app` bundle and drag-to-install disk image |
| `packaging/homebrew/cask.py` | Writes the Homebrew cask |
| `Cargo.toml` `[package.metadata.deb]` / `[…generate-rpm]` | Linux packages |

One-time setup:

1. **Make the update feed reachable.** The app reads
   `https://github.com/Sepiidae/macamp/releases/latest/download/latest.json`. Release downloads
   from a private repository need a login, so either make the repository public or point
   `update::DEFAULT_MANIFEST` at a public host.
2. **GitHub Pages** (Settings → Pages → deploy from branch `gh-pages`) serves the apt and dnf
   repositories. It needs a public repository or a paid plan.
3. **Optional repository signing**: put an ASCII-armoured, passphrase-less GPG secret key in the
   `REPO_GPG_PRIVATE_KEY` Actions secret. Without it the repositories are unsigned, which is why the
   instructions above use `trusted=yes`.
4. **Homebrew tap**: the workflow pushes the cask to `Sepiidae/homebrew-macamp` over SSH with a
   deploy key. Add the public half as a write-enabled deploy key on the tap repository and the
   private half as the `HOMEBREW_TAP_DEPLOY_KEY` Actions secret here. Without it the release
   skips the cask with a warning. Like the update feed, the tap and the release downloads
   need to be public for people who aren't logged in.

To release: bump `version` in `Cargo.toml`, commit, then tag `v<version>` and push the tag. The
workflow refuses a tag that doesn't match `Cargo.toml`.

## License

MIT
