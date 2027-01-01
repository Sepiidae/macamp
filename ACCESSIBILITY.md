# Accessibility

We want RustyAmp to be usable by as many people as possible. This page says what works today,
what doesn't yet, and how to tell us about barriers.

## Supported environments

- **macOS, Windows and Linux** desktop apps, built with egui. On desktop, standard egui controls
  (buttons, checkboxes, text fields, menus) are exposed to assistive technology through AccessKit:
  VoiceOver on macOS, Narrator and NVDA on Windows, and Orca on Linux (AT-SPI).
- **Android** phones and tablets, in landscape.
- **The web remote**, in any modern browser.

## What works

- **Keyboard control** of playback while the main window has focus: `Z` previous, `X` play,
  `C` or `Space` pause, `V` stop, `B` next, `←`/`→` seek 5 s, `↑`/`↓` volume, `F` fullscreen
  visuals, `N`/`P` next/previous visual, `Enter` plays the selected playlist item, `Delete`
  removes it, `Ctrl`/`⌘`+`O` opens files, `Ctrl`/`⌘`+`L` opens a folder. The full list is in the
  README under "Keyboard".
- **Screen readers (desktop):** every control, including the hand-drawn ones and the classic
  skins, tells VoiceOver, NVDA, Narrator and Orca (through AccessKit) what it is and what state
  it's in. Buttons have spoken names ("Remove selected", not "REM"); toggles say on or off;
  sliders give their value ("Volume, 70%", "60 Hz, +3.0 dB", "Position, 1:23 of 3:52"); lists
  are list boxes whose rows read like "Track 3 of 14, Artist – Title, 3:52, playing"; and the
  visualizer is one picture named after its preset. Classic skin controls use the same names as
  the native look.
- **Keyboard focus:** Tab / Shift+Tab reach every control, with a high-contrast amber focus
  ring while you use the keyboard. Lists take ↑ / ↓ / Page Up / Page Down / Home / End and Enter
  once focused, Shift+F10 opens a row's right-click menu, Escape closes menus and dialogs, and ⌘ / Ctrl + arrows seek and change the volume from
  anywhere.
- **Text size:** ☰ → Text size, or `Ctrl`/`⌘` `+` / `−` / `0`, scales the whole interface from
  75% to 200% and is remembered. At large sizes the tab row and toolbar wrap and the left column
  scrolls; a bigger window helps at 200%.
- **The native look** uses high-contrast text on dark backgrounds, and you can choose it instead
  of a pixel-art skin (☰ → Skins…).
- **Classic skins:** the four bundled skins meet 4.5:1 contrast for active text (checked by
  `cargo run --example gen_skins -- --contrast`, which also runs on every regeneration). Right-click
  (long-press on Android) a skin window → **Readable text** shows the song title in the regular font and raises the playlist and
  title colours of any skin to at least 4.5:1. The classic playlist uses the regular font and its
  rows grow with the text size.
- **The web remote and the MCP server** let you control playback from another device, a browser,
  or an AI assistant, which can help if the main window is hard to use.
- **Closed captions and subtitles:** press **CC** on the VIDEO tab. Live TV shows the broadcast's
  CEA-608 captions; video files show text subtitle tracks and `.srt`/`.vtt` files saved next to
  them. Captions are white text on a dark box, sized to the picture, and the on/off choice is
  remembered. Assistants can switch them with the MCP `player_mode` tool (`captions`).
- **Reduced motion and flashing:** ☰ → **Reduce motion and flashing** slows the visualizations,
  removes beat pulses, smooths brightness so nothing flashes more than a gentle fade (a 3 Hz
  flash drops to under a fifth of its contrast), and stops presets auto-cycling. It's on
  automatically when your system asks for reduced motion (macOS "Reduce motion", Windows
  "Animation effects" off, GNOME animations off, Android "Remove animations"); **Use system
  setting** goes back to following it. ☰ → **Visuals off** replaces the visualizations with a
  still screen.
- **Android:** the layout adapts to small screens and system bars, and one tap opens or plays an
  item.

## Known limitations

- **Screen readers:** the descriptions below haven't been tried with every screen reader yet;
  please report anything that's read wrongly. On Android the controls are exposed to TalkBack
  (the same names as on the desktop), but TalkBack itself hasn't been tried on a phone yet.
- **Classic skins:** the pixel-art buttons, EQ labels and kbps/kHz fields keep the skin's own small
  bitmap font, and a third-party skin's artwork can still have low contrast. Use the native look
  if they are hard to read.
- **Captions:** CEA-708-only captions, picture-based subtitles (Blu-ray PGS, DVD) and caption
  styling options (size, colour, position) aren't supported yet. Subtitle tracks inside files on
  network media servers aren't read, because that would mean downloading the whole file.

## Reporting a barrier

If something gets in your way, please
[open an issue](https://github.com/Sepiidae/rustyamp/issues/new?template=accessibility.yml)
using the accessibility template. Tell us what you were trying to do, what got in the way, and
which assistive technology, operating system and RustyAmp version you use. Accessibility issues
are labelled `accessibility` and treated as bugs.
