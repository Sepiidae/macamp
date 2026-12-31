#!/usr/bin/env python3
"""Post a release announcement to the project's WordPress site.

    announce.py v0.5.1 notes.md

Environment:
  WP_URL            site, e.g. https://www.sepiidae.com
  WP_USER           WordPress user that posts
  WP_APP_PASSWORD   that user's application password (Users -> Profile -> Application Passwords)
  WP_CATEGORY       category slug for the post (default: software; created if missing)
  WP_STATUS         publish (default) or draft
  GITHUB_REPOSITORY owner/name (set by GitHub Actions)

It uses XML-RPC, because some hosts strip the Authorization header the REST API needs.
The release notes (GitHub's markdown) are rendered to HTML with GitHub's markdown API (gh).
Running it again for the same tag does nothing: the post's slug is checked first.
"""
import json
import re
import os
import subprocess
import sys
import time
import urllib.parse
import urllib.request
import xmlrpc.client

ASSETS = [
    ("macOS (Apple silicon)", "rustyamp-macos-arm64.dmg"),
    ("macOS (Intel)", "rustyamp-macos-x86_64.dmg"),
    ("Windows", "rustyamp-windows-x86_64.msi"),
    ("Debian / Ubuntu", "rustyamp-linux-x86_64.deb"),
    ("Fedora / RHEL 9", "rustyamp-el9-x86_64.rpm"),
    ("Android", "rustyamp-android-arm64.apk"),
]


def call(fn, *args, tries=6):
    """The host answers 500 for a while after a burst of requests: back off and retry."""
    for i in range(tries):
        try:
            return fn(*args)
        except xmlrpc.client.ProtocolError as e:
            if e.errcode < 500 or i == tries - 1:
                raise
            time.sleep(20 * (i + 1))


def render_markdown(text, repo):
    if not text.strip():
        return ""
    r = subprocess.run(
        ["gh", "api", "markdown", "-f", f"text={text}", "-f", "mode=gfm", "-f", f"context={repo}"],
        capture_output=True, text=True,
    )
    if r.returncode != 0:
        # Fall back to the plain text, escaped.
        from html import escape
        return "<pre>" + escape(text) + "</pre>"
    return r.stdout


def one_line(html):
    """The host's firewall rejects (HTTP 500) a post with a newline between tags, so send the
    content on one line, keeping line breaks inside <pre> as character references."""
    parts = re.split(r"(<pre[\s>].*?</pre>)", html, flags=re.S)
    return "".join(p.replace("\n", "&#10;") if p.startswith("<pre") else p.replace("\n", "") for p in parts)


def public_json(url):
    with urllib.request.urlopen(url, timeout=30) as f:
        return json.load(f)


def main():
    if len(sys.argv) < 2:
        sys.exit(__doc__)
    tag = sys.argv[1]
    notes = open(sys.argv[2], encoding="utf-8").read() if len(sys.argv) > 2 and os.path.exists(sys.argv[2]) else ""
    site = os.environ["WP_URL"].rstrip("/")
    user, pw = os.environ["WP_USER"], os.environ["WP_APP_PASSWORD"]
    cat_slug = os.environ.get("WP_CATEGORY", "software")
    status = os.environ.get("WP_STATUS", "publish")
    repo = os.environ.get("GITHUB_REPOSITORY", "Sepiidae/rustyamp")
    version = tag.lstrip("v")
    slug = "rustyamp-" + version.replace(".", "-")
    rel = f"https://github.com/{repo}/releases/tag/{tag}"
    dl = f"https://github.com/{repo}/releases/download/{tag}"

    s = xmlrpc.client.ServerProxy(f"{site}/xmlrpc.php")

    recent = call(s.wp.getPosts, 1, user, pw, {"post_type": "post", "number": 50, "post_status": "any"}, ["post_name", "post_title", "post_status"])
    for p in recent:
        if p.get("post_name") == slug or p.get("post_title") == f"RustyAmp {version} released":
            print(f"already announced ({p.get('post_status')}): {slug}")
            return

    terms = call(s.wp.getTerms, 1, user, pw, "category")
    cat = next((t["term_id"] for t in terms if t["slug"] == cat_slug), None)
    if cat is None:
        cat = call(s.wp.newTerm, 1, user, pw, {"taxonomy": "category", "name": cat_slug.title(), "slug": cat_slug})

    # The screenshot uploaded with the first announcement, if there is one.
    thumb = None
    try:
        media = public_json(f"{site}/wp-json/wp/v2/media?search=rustyamp-hero&_fields=id,source_url")
        if media:
            thumb = media[0]["id"]
    except Exception:
        pass

    links = "".join(f'<li><a href="{dl}/{f}">{label}</a></li>' for label, f in ASSETS)
    content = f"""<!-- wp:paragraph -->
<p><strong>RustyAmp {version}</strong> is out. RustyAmp is a free, open-source, skinnable media player for music, video and live TV from HDHomeRun tuners, for macOS, Windows, Linux and Android.</p>
<!-- /wp:paragraph -->

<!-- wp:heading -->
<h2 class="wp-block-heading">What's new</h2>
<!-- /wp:heading -->

<!-- wp:html -->
{render_markdown(notes, repo)}
<!-- /wp:html -->

<!-- wp:heading -->
<h2 class="wp-block-heading">Download</h2>
<!-- /wp:heading -->

<!-- wp:list -->
<ul class="wp-block-list">{links}</ul>
<!-- /wp:list -->

<!-- wp:paragraph -->
<p>RustyAmp updates itself on macOS, Windows and Linux; Homebrew, apt and dnf users get it from their package manager. All downloads, checksums and the source are on the <a href="{rel}">GitHub release page</a>.</p>
<!-- /wp:paragraph -->

<!-- wp:paragraph -->
<p>Enjoying RustyAmp? You can support it through <a href="https://github.com/sponsors/{repo.split('/')[0]}">GitHub Sponsors</a>.</p>
<!-- /wp:paragraph -->
"""
    post = {
        "post_type": "post",
        "post_status": status,
        "post_title": f"RustyAmp {version} released",
        "post_name": slug,
        "post_content": one_line(content),
        "post_excerpt": f"RustyAmp {version}, the free and open-source skinnable media player with live TV, is out.",
        "terms": {"category": [int(cat)]},
        "comment_status": "closed",
    }
    if thumb:
        post["post_thumbnail"] = int(thumb)
    pid = call(s.wp.newPost, 1, user, pw, post)
    print(f"posted {status}: {site}/?p={pid}")


if __name__ == "__main__":
    main()
