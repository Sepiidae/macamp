#!/usr/bin/env bash
# Add a release to the apt (Debian/Ubuntu) and dnf (EL9) repositories kept on the gh-pages branch.
#
#   publish-repos.sh <site-dir> <dist-dir> <version> <site-url> [brew-tap]
#
# <site-dir> is a checkout of gh-pages. If REPO_GPG_PRIVATE_KEY is set (an ASCII-armoured
# secret key with no passphrase), the repositories are signed and the public key is published
# as macamp.gpg; otherwise they are unsigned and the instructions say so.
# Needs: apt-ftparchive (apt-utils), createrepo_c, gpg, python3.
set -euo pipefail
SITE="$(cd "$1" && pwd)"; DIST="$(cd "$2" && pwd)"; VERSION="${3#v}"; URL="${4%/}"; BREW_TAP="${5:-sepiidae/macamp}"
KEEP=5

mkdir -p "$SITE/apt/pool/main/m/macamp" "$SITE/apt/dists/stable/main/binary-amd64" "$SITE/rpm/el9/x86_64"
cp "$DIST/macamp-linux-x86_64.deb" "$SITE/apt/pool/main/m/macamp/macamp_${VERSION}_amd64.deb"
cp "$DIST/macamp-el9-x86_64.rpm" "$SITE/rpm/el9/x86_64/macamp-${VERSION}-1.el9.x86_64.rpm"
cp "$DIST/latest.json" "$SITE/latest.json"

# keep the newest $KEEP packages of each kind
prune() { ls -1 "$1" | sort -V | head -n -"$KEEP" | while read -r f; do rm -f "$1/$f"; done; }
prune "$SITE/apt/pool/main/m/macamp"
prune "$SITE/rpm/el9/x86_64"

SIGN=""
if [ -n "${REPO_GPG_PRIVATE_KEY:-}" ]; then
  export GNUPGHOME="$(mktemp -d)"
  echo "$REPO_GPG_PRIVATE_KEY" | gpg --batch --import
  SIGN="$(gpg --batch --list-secret-keys --with-colons | awk -F: '/^sec/ {print $5; exit}')"
  gpg --batch --armor --export "$SIGN" > "$SITE/macamp.gpg"
fi

# ---- apt ----
cd "$SITE/apt"
apt-ftparchive packages pool > dists/stable/main/binary-amd64/Packages
gzip -9kf dists/stable/main/binary-amd64/Packages
apt-ftparchive \
  -o APT::FTPArchive::Release::Origin=MacAmp \
  -o APT::FTPArchive::Release::Label=MacAmp \
  -o APT::FTPArchive::Release::Suite=stable \
  -o APT::FTPArchive::Release::Codename=stable \
  -o APT::FTPArchive::Release::Architectures=amd64 \
  -o APT::FTPArchive::Release::Components=main \
  release dists/stable > dists/stable/Release.new
mv dists/stable/Release.new dists/stable/Release
rm -f dists/stable/Release.gpg dists/stable/InRelease
if [ -n "$SIGN" ]; then
  gpg --batch --yes -u "$SIGN" --armor --detach-sign -o dists/stable/Release.gpg dists/stable/Release
  gpg --batch --yes -u "$SIGN" --clearsign -o dists/stable/InRelease dists/stable/Release
fi

# ---- dnf / yum ----
cd "$SITE/rpm/el9"
createrepo_c --update .
rm -f repodata/repomd.xml.asc
if [ -n "$SIGN" ]; then
  gpg --batch --yes -u "$SIGN" --armor --detach-sign -o repodata/repomd.xml.asc repodata/repomd.xml
  cat > macamp.repo <<REPO
[macamp]
name=MacAmp (EL9)
baseurl=$URL/rpm/el9
enabled=1
gpgcheck=0
repo_gpgcheck=1
gpgkey=$URL/macamp.gpg
REPO
else
  cat > macamp.repo <<REPO
[macamp]
name=MacAmp (EL9)
baseurl=$URL/rpm/el9
enabled=1
gpgcheck=0
repo_gpgcheck=0
REPO
fi

# ---- landing page ----
if [ -n "$SIGN" ]; then
  APT="curl -fsSL $URL/macamp.gpg | sudo gpg --dearmor -o /usr/share/keyrings/macamp.gpg
echo \"deb [signed-by=/usr/share/keyrings/macamp.gpg] $URL/apt stable main\" | sudo tee /etc/apt/sources.list.d/macamp.list
sudo apt update &amp;&amp; sudo apt install macamp"
else
  APT="echo \"deb [trusted=yes] $URL/apt stable main\" | sudo tee /etc/apt/sources.list.d/macamp.list
sudo apt update &amp;&amp; sudo apt install macamp"
fi
cat > "$SITE/index.html" <<HTML
<!DOCTYPE html>
<html lang="en"><head><meta charset="utf-8"><meta name="viewport" content="width=device-width, initial-scale=1">
<title>MacAmp package repositories</title>
<style>body{font:15px/1.5 system-ui,sans-serif;max-width:46rem;margin:2rem auto;padding:0 1rem;background:#111318;color:#dde}
pre{background:#1c1f27;padding:.8rem 1rem;border-radius:6px;overflow-x:auto}a{color:#7cd4ff}h1{color:#ffa24a;letter-spacing:.2em}</style></head>
<body><h1>MACAMP</h1>
<p>Latest version: <b>$VERSION</b> · <a href="latest.json">latest.json</a> (update manifest)</p>
<h2>Debian / Ubuntu</h2><pre>$APT</pre>
<h2>RHEL / Rocky / AlmaLinux 9</h2><pre>sudo curl -fsSL -o /etc/yum.repos.d/macamp.repo $URL/rpm/el9/macamp.repo
sudo dnf install macamp</pre>
<h2>macOS (Homebrew)</h2><pre>brew install $BREW_TAP/macamp</pre>
<p>Your package manager then keeps MacAmp current. The Windows MSI and the macOS DMG update themselves from inside the app.</p>
</body></html>
HTML
touch "$SITE/.nojekyll"
echo "repositories updated for $VERSION"
