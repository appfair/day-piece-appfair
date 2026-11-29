#!/usr/bin/env python3
# Copyright © The Daybrite Project
# SPDX-License-Identifier: GPL-2.0-or-later
"""Refresh the feed copy bundled with the crate (resource/assets/day-piece-appfair/).

The page lists this copy before its first download and whenever the device is offline, so a
release should carry a recent one:

    scripts/snapshot.py                 # from https://appfair.net/api/v1/apps.json
    scripts/snapshot.py PATH/apps.json  # from a generated feed on disk (icons/ beside it)

It writes `apps.json` without its announcements (news is dated; a bundled copy must not show
it) and one `icons/<token>.png` per app, and removes thumbnails of apps the feed dropped.
Review the diff before committing it.
"""

import json
import pathlib
import re
import sys
import urllib.parse
import urllib.request

FEED_URL = "https://appfair.net/api/v1/apps.json"
SNAPSHOT = (
    pathlib.Path(__file__).resolve().parent.parent / "resource" / "assets" / "day-piece-appfair"
)
TOKEN = re.compile(r"[A-Za-z0-9][A-Za-z0-9._-]{0,63}")
MAX_FEED = 512 * 1024
MAX_ICON = 256 * 1024
PNG = b"\x89PNG\r\n\x1a\n"


def fetch(url, limit):
    if not url.startswith("https://"):
        raise SystemExit(f"refusing a non-https address: {url}")
    request = urllib.request.Request(url, headers={"User-Agent": "day-piece-appfair-snapshot"})
    with urllib.request.urlopen(request, timeout=30) as response:
        data = response.read(limit + 1)
    if len(data) > limit:
        raise SystemExit(f"{url} is larger than {limit} bytes")
    return data


def main(argv):
    source = argv[1] if len(argv) > 1 else FEED_URL
    local = None if source.startswith("https://") else pathlib.Path(source)
    raw = local.read_bytes() if local else fetch(source, MAX_FEED)
    feed = json.loads(raw)
    if feed.get("schema") != 1:
        raise SystemExit(f"schema {feed.get('schema')!r}, expected 1")

    icons = {}
    for app in feed["apps"]:
        token = app["token"]
        if not TOKEN.fullmatch(token):
            raise SystemExit(f"unusable token {token!r}")
        url = app.get("icon")
        if not url:
            raise SystemExit(f"{token} has no icon")
        if local:
            name = pathlib.PurePosixPath(urllib.parse.urlparse(url).path).name
            data = (local.parent / "icons" / name).read_bytes()
        else:
            data = fetch(url, MAX_ICON)
        if not data.startswith(PNG):
            raise SystemExit(f"{token}: the icon is not a PNG")
        icons[token] = data

    feed["announcements"] = []
    (SNAPSHOT / "icons").mkdir(parents=True, exist_ok=True)
    text = json.dumps(feed, ensure_ascii=False, indent=1, sort_keys=False) + "\n"
    (SNAPSHOT / "apps.json").write_text(text, encoding="utf-8")
    for stale in (SNAPSHOT / "icons").glob("*.png"):
        if stale.stem not in icons:
            stale.unlink()
    for token, data in icons.items():
        (SNAPSHOT / "icons" / f"{token}.png").write_bytes(data)
    size = len(text.encode()) + sum(len(d) for d in icons.values())
    print(f"{len(icons)} apps, {size} bytes in {SNAPSHOT}")


if __name__ == "__main__":
    main(sys.argv)
