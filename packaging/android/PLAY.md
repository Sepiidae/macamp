# Publishing on Google Play

The Play build is the same app as the GitHub APK, built with the cargo feature `store`. That
build has no update check or update menu (Play updates the app) and no Support link (Play
doesn't allow payment links outside Play billing).

## Building the bundle

Play only accepts app bundles (`.aab`). The release workflow builds one for every tag, signed
with the same key as the APKs. It's kept as the workflow artifact **play-bundle** and isn't
attached to the GitHub release. To build it locally:

```sh
BUNDLETOOL=/path/to/bundletool-all-1.18.3.jar \
ANDROID_KEYSTORE=... ANDROID_KEYSTORE_PASSWORD=... \
  packaging/android/build-apk.sh --bundle arm64-v8a x86_64   # → dist/rustyamp-android.aab
```

The bundle keeps `extractNativeLibs="true"` (`BundleConfig.json` turns off bundletool's
uncompressed-native-libraries optimisation): ffmpeg and ffprobe ship as `lib*.so` files and must
be extracted to be run. CI installs the APK that Play would make from the bundle
(`bundletool build-apks --mode=universal`) in the emulator and launches it.

## One-time setup (maintainer)

1. Create a Google Play developer account ($25) and fill in the payments profile.
2. In Play Console, create the app: name **RustyAmp**, app (not game), **paid**.
   A paid app can't be made free later or the other way round without a new listing.
3. **App signing.** Keep the GitHub APK's signing key as the app signing key, so Play and
   GitHub installs can update each other. Choose "Use a different key" / "Export and upload a key
   from Java keystore" and follow Play's PEPK steps with the release keystore. Play then uses the
   same key for the APKs it serves, and the release keystore also works as the upload key.
   (If you let Google generate a new signing key instead, users have to uninstall the GitHub
   version before installing from Play.)
4. Upload `rustyamp-android.aab` from the release workflow's **play-bundle** artifact to an
   internal test track first, install it from Play on a phone, then promote it to production.

## Store listing

- **App name:** RustyAmp
- **Short description (80 characters max):** Skinnable music, video and live TV player with
  visualizers and closed captions.
- **Full description:**

  RustyAmp is a classic-style media player with skins, a 10-band equalizer, playlists and
  full-screen visualizations, plus live TV from HDHomeRun tuners on your home network.

  Music: MP3, AAC, FLAC, WAV, Ogg Vorbis, ALAC and more, with a library you can browse by artist,
  album and genre.
  Video: MP4, MKV, MOV, WebM and more, with subtitles.
  Live TV: finds HDHomeRun tuners on your network automatically and shows a channel grid. Closed
  captions included.
  Network: browse and play DLNA/UPnP media servers on your network.
  Skins: four original skins built in, and you can install classic .wsz skins.
  Accessibility: adjustable text size, reduce-motion and visuals-off options, high-contrast text
  and TalkBack support.

  No accounts, ads or tracking. RustyAmp is open source (MIT):
  https://github.com/Sepiidae/rustyamp

  HDHomeRun is a trademark of SiliconDust. RustyAmp isn't affiliated with SiliconDust.

- **Category:** Music & Audio. **Tags:** music player, video player.
- **Contact email:** required by Play; use an address you're happy to publish.
- **Privacy policy URL:** https://github.com/Sepiidae/rustyamp/blob/main/PRIVACY.md
- **Graphics:** 512×512 icon (`packaging/android/res/mipmap-*` artwork scaled up from
  `assets/icon.png`), a 1024×500 feature graphic, and at least two phone and two tablet
  screenshots. Use RustyAmp's own skins and demo content only: no real channel lineups or
  third-party skins.
- Don't use "Winamp" anywhere in the listing (trademark).

## Data safety form

- Does the app collect or share any of the required user data types? **No.**
- Is all user data encrypted in transit? Not applicable (no user data leaves the device).
- Can users request that data be deleted? Not applicable (no data is collected).

## Content rating

Answer the IARC questionnaire as a media player: no violence, sexual content, gambling or user
interaction features. The app can play whatever media the user owns, which doesn't change the
rating. Expect "Everyone" / PEGI 3.

## Target API level

Play requires new apps and updates to target a recent Android version (API 35 from 31 August
2025). `TARGET_SDK` in `build-apk.sh` is 35; raise it when Play's requirement moves.
