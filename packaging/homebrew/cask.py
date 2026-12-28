#!/usr/bin/env python3
"""Write the Homebrew cask for a release.

    cask.py <version> <dist-dir> <owner/repo> > Casks/rustyamp.rb

Reads the SHA-256 of rustyamp-macos-arm64.dmg and rustyamp-macos-x86_64.dmg from <dist-dir>.
The release workflow commits the result to the <owner>/homebrew-rustyamp tap.
"""
import hashlib, os, sys

version, dist, repo = sys.argv[1].lstrip("v"), sys.argv[2], sys.argv[3]

def sha256(name):
    h = hashlib.sha256()
    with open(os.path.join(dist, name), "rb") as f:
        for chunk in iter(lambda: f.read(1 << 20), b""):
            h.update(chunk)
    return h.hexdigest()

arm, intel = sha256("rustyamp-macos-arm64.dmg"), sha256("rustyamp-macos-x86_64.dmg")
print(f'''cask "rustyamp" do
  arch arm: "arm64", intel: "x86_64"

  version "{version}"
  sha256 arm:   "{arm}",
         intel: "{intel}"

  url "https://github.com/{repo}/releases/download/v#{{version}}/rustyamp-macos-#{{arch}}.dmg"
  name "RustyAmp"
  desc "Classic-style media player with visualizations, skins, live TV and an MCP server"
  homepage "https://github.com/{repo}"

  livecheck do
    url :url
    strategy :github_latest
  end

  depends_on macos: ">= :big_sur"

  app "RustyAmp.app"
  binary "#{{appdir}}/RustyAmp.app/Contents/MacOS/rustyamp"

  # The app is ad-hoc signed, not notarized: clear the download quarantine so it opens.
  postflight do
    system_command "/usr/bin/xattr", args: ["-dr", "com.apple.quarantine", "#{{appdir}}/RustyAmp.app"]
  end

  zap trash: "~/Library/Application Support/RustyAmp"

  caveats <<~EOS
    RustyAmp plays most formats on its own. For video, live TV and uncommon audio formats:
      brew install ffmpeg
  EOS
end''')
