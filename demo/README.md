<!--
Copyright © The Daybrite Project
SPDX-License-Identifier: GPL-2.0-or-later
-->

# App Fair Module Demo

An app whose only content is its settings, which carry the App Fair group from
[`day-piece-appfair`](..). It depends on the crate by path
(`day-piece-appfair = { version = "0.*", path = ".." }`), so it always builds the code beside it.

## Run it

```sh
day doctor
day launch -t ios-uikit --script dayscript/demo.yaml
```

`Day.toml` lists the targets. The walkthrough opens the App Fair page, checks the donation row and
the app list, and saves screenshots under `build/day/screenshots/`. A scripted run lists the apps
bundled with the crate and makes no request, so every run shows the same page. Launch without
`--script` to see the page refresh from <https://appfair.net/api/v1/apps.json>.

The home page also shows what the module has heard from the app's lifecycle. Send the app to the
background and bring it back on a phone, and the counts move.
