// Copyright © The Daybrite Project
// SPDX-License-Identifier: GPL-2.0-or-later

//! App Fair Module Demo: an app whose only content is its settings, which carry the App Fair
//! group from `day-piece-appfair`. Driven by `dayscript/demo.yaml`.

use day::prelude::*;
use day::{Case, Drive};
use day_piece_settings::prelude::*;

// Typed constants for everything under resource/: https://daybrite.dev/docs/how-to/resources
day::resources!();
// The mobile and web entry point; desktop enters through src/main.rs.
day::day_start!(options: res::window_options(), root);

/// The app, and each test's page while the tests below run.
pub fn root() -> impl Piece {
    day::test_host(app)
}

/// The settings declaration. The provider line is the one an App Fair app adds.
fn settings() -> Preferences {
    Preferences::new()
        .about(About::from_manifest().source("https://github.com/appfair/day-piece-appfair"))
        .group(general_group(res::locales::ALL))
        .provider(&day_piece_appfair::APP_FAIR)
}

/// The page: what the module has heard from the app's lifecycle, and three ways in. Each piece
/// has an id, so `dayscript/demo.yaml` can find it.
fn app() -> impl Piece {
    let prefs = settings().install();
    let page = prefs.clone();
    column((
        label(res::str::app_title())
            .font(Font::Title)
            .id(id!(demo_title)),
        label(res::str::intro()).id(id!(demo_intro)),
        // The lifecycle hook: the counts move as the app leaves and returns to the foreground.
        label(move || {
            let heard = day_piece_appfair::session();
            format!(
                "{}: {}",
                res::str::heard().format(),
                res::str::heard_value(res::str::HeardValue {
                    launch: i64::from(heard.launched),
                    foreground: i64::from(heard.foregrounds),
                    background: i64::from(heard.backgrounds),
                })
                .format()
            )
        })
        .secondary()
        .id(id!(demo_heard)),
        button(res::str::open_settings())
            .action(move || {
                prefs.open();
            })
            .id(id!(open_settings)),
        button(res::str::open_appfair())
            .action(move || {
                page.open_at(day_piece_appfair::GROUP_ID);
            })
            .id(id!(open_appfair)),
        button(res::str::donate())
            .action(day_piece_appfair::donate)
            .id(id!(demo_donate)),
    ))
    .spacing(Space::M)
    .padding(Space::L)
}

// ---------------------------------------------------------------------------
// The module's acceptance tests: `day test`, and the walkthrough's `run_tests` step
// ---------------------------------------------------------------------------

/// Where a tap on Fleet Reader goes on this platform, in the feed bundled with the crate: the
/// App Store on iOS, Google Play on Android, and the app's page on appfair.net elsewhere. A
/// refreshed bundle that moves the app changes this line.
const FLEET_READER: &str = if cfg!(target_os = "ios") {
    "https://apps.apple.com/app/id6832401867"
} else if cfg!(target_os = "android") {
    "https://play.google.com/store/apps/details?id=org.appfair.app.FleetReader"
} else {
    "https://appfair.net/en/apps/Fleet-Reader/"
};

/// From the settings root, as a user arrives: the App Fair card opens the App Fair page, Donate
/// asks for the donation page, and an app's row asks for its store page. While a test runs, Day
/// records the addresses an app asks to open and opens none.
///
/// The settings are installed again for the test, which puts them at their root. The app's own
/// keep the page they were left on, and the walkthrough leaves them on the App Fair page.
#[day::test]
fn appfair_card_opens_donate_and_store() -> Case {
    Case::new()
        .page(|| settings().install().page())
        .shot("settings")
        .drive(|d: Drive| async move {
            d.assert_visible("prefs_group:appfair").await?;
            d.tap("prefs_group:appfair").await?;
            d.assert_visible("appfair_mission").await?;
            d.assert_visible("appfair_donate").await?;
            d.shot("appfair").await?;
            d.tap("appfair_donate").await?;
            d.assert_opened_url(day_piece_appfair::DONATE_URL).await?;
            d.assert_visible("appfair_app:Fleet-Reader").await?;
            d.tap("appfair_app:Fleet-Reader").await?;
            d.assert_opened_url(FLEET_READER).await
        })
}

/// An app that already had a settings group under the module's id: the card still opens the
/// module's page, and the app's group is left out.
#[day::test]
fn appfair_page_keeps_its_route() -> Case {
    Case::new()
        .page(|| {
            settings()
                .group(
                    Group::new(day_piece_appfair::GROUP_ID, "Earlier group")
                        .row(rows::note("Earlier row").id(id!(earlier_row))),
                )
                .presentation(Presentation::Navigation)
                .install()
                .page()
        })
        .drive(|d: Drive| async move {
            d.tap("prefs_group:appfair").await?;
            d.assert_visible("appfair_donate").await?;
            d.assert_hidden(id!(earlier_row).as_str()).await
        })
}
