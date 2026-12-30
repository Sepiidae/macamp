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
- **The native look** uses high-contrast text on dark backgrounds, and you can choose it instead
  of a pixel-art skin (☰ → Skins…).
- **The web remote and the MCP server** let you control playback from another device, a browser,
  or an AI assistant, which can help if the main window is hard to use.
- **Android:** the layout adapts to small screens and system bars, and one tap opens or plays an
  item.

## Known limitations

- **Screen readers:** many custom-drawn parts (the playlist and library rows, the network browser,
  pixel-art skins, sliders and the visualizer) aren't fully described to screen readers yet. The
  Android build has no screen-reader support (TalkBack) at the moment.
- **Text size:** the interface follows the system's display scaling, but there's no separate
  text-size setting yet.
- **Keyboard focus:** moving focus between panels and list rows with the keyboard is limited.
- **Classic skins** use small pixel fonts and fixed colours that may have low contrast. Use the
  native look if they are hard to read.
- **Motion and flashing:** visualizations can contain fast motion and flashing colours. If that's
  a problem for you, stay off the VIZ tab and don't use fullscreen visuals.
- Live TV and video play subtitles or captions only if they are burned into the picture.

## Reporting a barrier

If something gets in your way, please
[open an issue](https://github.com/Sepiidae/rustyamp/issues/new?template=accessibility.yml)
using the accessibility template. Tell us what you were trying to do, what got in the way, and
which assistive technology, operating system and RustyAmp version you use. Accessibility issues
are labelled `accessibility` and treated as bugs.
