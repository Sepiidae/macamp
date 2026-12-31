# Privacy policy

RustyAmp doesn't collect, store or share any personal data. It has no accounts, analytics,
advertising or tracking, and it doesn't send anything about you or your media to its developers.

This policy covers every RustyAmp build: the downloads on GitHub, the Linux repositories, the
Homebrew cask and the app-store versions.

## What stays on your device

Your library (the folders you add, song details, ratings and play counts), playlists, settings,
equalizer presets, favourite channels and installed skins are stored only on your device, in
RustyAmp's own data folder. Uninstalling the app (or deleting that folder) removes them.

## Network use

RustyAmp only connects to:

- **Devices on your own network** that you use with it: HDHomeRun tuners, DLNA/UPnP media servers
  and file shares. To find them it sends discovery messages (SSDP, mDNS and the HDHomeRun
  discovery protocol) on your local network only.
- **Addresses you add yourself**, such as internet radio streams, skin URLs and media links.
- **GitHub, to check for updates** (GitHub downloads and Linux packages only). Once a day it reads
  a small file listing the latest version from github.com. You can turn this off in the ☰ menu.
  App-store versions don't do this: the store updates them.

When you turn on the **web remote**, RustyAmp runs a web page on your local network (port 8787)
so your phone or another device on the same network can control it. It isn't reachable from the
internet unless you set up your router to allow that.

The **MCP server** is for AI assistants running on your own computer. It is only started by an
assistant you set up, and it talks to that assistant only, on your computer.

## Android permissions

- **Music and video** (read media): to find and play the audio and video files on your device.
- **Network, Wi-Fi state and multicast**: to find and play from tuners and media servers on your
  network, and for the web remote.
- **Wake lock**: to keep playing while the screen is on.

## Children

RustyAmp collects no data from anyone, including children.

## Changes and contact

If this policy changes, the new version will be published here with the date below.
Questions: open an issue at <https://github.com/Sepiidae/rustyamp/issues>.

Last updated: 31 December 2026.
