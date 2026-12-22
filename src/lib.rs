// Copyright © The Daybrite Project
// SPDX-License-Identifier: GPL-2.0-or-later

//! day-piece-appfair: the App Fair group every App Fair Day app carries in its settings.
//!
//! An app adopts it with one dependency and one line where it declares its settings:
//!
//! ```ignore
//! Preferences::new()
//!     .about(About::from_manifest())
//!     .group(general_group(res::locales::ALL))
//!     .provider(&day_piece_appfair::APP_FAIR)
//!     .install();
//! ```
//!
//! That line gives the app three things:
//!
//! 1. **The group.** On a phone it is a card at the top of the settings root, under the About
//!    header; in a desktop Preferences window it is a page. It says what the App Fair Project
//!    is, links to <https://appfair.org/donate/>, and lists the other App Fair apps that are
//!    live on this platform's store, each with its icon and a link to its store page.
//! 2. **The list.** The page draws from a copy of the App Fair feed ([`FEED_URL`]): the last
//!    download, or the one `day build` bundles with the app. Opening the page refreshes it in the
//!    background, and the module makes a request at that time only. The request is a GET of a
//!    public file with the same `User-Agent` from every app, so it identifies neither the user
//!    nor the app.
//! 3. **The hook.** The module hears the app launch, return to the foreground, and leave it
//!    ([`Moment`], [`session`]). A later release of this crate acts on those moments (a news
//!    sheet, a call to action) and every app gets it with a dependency update.
//!
//! Every string comes from this crate's catalog (`resource/locales/<lang>/app.ftl`), so the
//! group reads the same in every app and an app's catalog needs no keys for it.

use std::cell::{Cell, OnceCell};
use std::sync::Arc;

use day_piece_settings::{Group, Provider, Row, Section, rows};
use day_reactive::{Scope, Signal};
use day_spec::Lifecycle;

mod piece_art {
    pub mod vectors {
        use day_spec::VectorName;
        include!(concat!(env!("OUT_DIR"), "/day_vectors.rs"));
    }
}

#[cfg(feature = "distribution")]
pub mod distribution;
mod feed;

pub use feed::FEED_URL;

day_localization_ui::locales!();

/// The files this crate ships (`resource/assets/day-piece-appfair/`), by generated name.
/// `day build` stages them into the app's bundle under the crate's name.
mod bundled {
    day::resources!();
}
use bundled::res::assets::day_piece_appfair as assets;

/// Where the Donate row takes the user, in the system's browser.
pub const DONATE_URL: &str = "https://appfair.org/donate/";
/// The App Fair Project's site.
pub const WEBSITE_URL: &str = "https://appfair.org/";
/// The directory of every App Fair app.
pub const APPS_URL: &str = "https://appfair.net/";

/// [`MARKER`] and a NUL, as one literal. The App Fair release pipeline reads the version out
/// of a built package, and the NUL is what ends it there: whatever the linker places after the
/// literal, the byte after the version is never one that could continue it.
const STAMP: &str = concat!("day-piece-appfair/", env!("CARGO_PKG_VERSION"), "\0");

/// The module's name and version as one token. It is the `User-Agent` of the feed request, the
/// same from every app, and the App Fair release pipeline looks for it in a built package to
/// confirm the module is in the binary that ships.
pub const MARKER: &str = STAMP.split_at(STAMP.len() - 1).0;

/// The group's route id: the page is `settings/appfair`.
pub const GROUP_ID: &str = "appfair";

day_piece_settings::provider! {
    /// The App Fair group. Name it in the app's settings declaration:
    /// `.provider(&day_piece_appfair::APP_FAIR)`.
    pub static APP_FAIR: Provider = Provider {
        id: GROUP_ID,
        order: 800,
        available: always,
        group,
        startup: Some(startup),
    };
}

fn always() -> bool {
    true
}

/// Open the App Fair donation page in the system's browser: for an app that offers Donate
/// elsewhere too (a menu item, a thank-you screen) beside the group's row.
pub fn donate() {
    day_core::open_url(DONATE_URL);
}

// ---------------------------------------------------------------------------
// The group
// ---------------------------------------------------------------------------

thread_local! {
    static MARK: OnceCell<Option<Arc<Vec<u8>>>> = const { OnceCell::new() };
}

/// The App Fair mark, 120 px: the group's picture on the phone settings root, and the
/// placeholder of an app whose thumbnail has not arrived. Read from the bundle once. `None` in
/// a binary `day build` did not stage, where the group shows its symbol.
fn mark() -> Option<Arc<Vec<u8>>> {
    MARK.with(|mark| {
        mark.get_or_init(|| day_core::resource(assets::mark_png).map(|r| Arc::new(r.to_vec())))
            .clone()
    })
}

fn group() -> Group {
    let mut group = Group::new(GROUP_ID, res::str::title())
        .subtitle(res::str::subtitle())
        .icon(crate::piece_art::vectors::star.symbol())
        .featured();
    if let Some(mark) = mark() {
        group = group.image(mark);
    }
    group
        .section(
            Section::new()
                .title(res::str::about_header())
                .row(rows::note(res::str::about_mission()).id(day_core::id!(appfair_mission)))
                .row(rows::note(res::str::about_promise()).id(day_core::id!(appfair_promise)))
                .row(
                    rows::link(res::str::website(), WEBSITE_URL).id(day_core::id!(appfair_website)),
                ),
        )
        .section(
            Section::new()
                .title(res::str::support_header())
                .footer(res::str::support_footer())
                .row(
                    rows::link(res::str::donate(), DONATE_URL)
                        .caption(res::str::donate_caption())
                        .id(day_core::id!(appfair_donate)),
                ),
        )
        .sections_with(live_sections)
}

/// The sections that follow the feed: news, when the App Fair has any for this platform today,
/// then the other App Fair apps. Built with the page, which is what asks for the refresh.
fn live_sections() -> Vec<Section> {
    let catalog = feed::current();
    feed::refresh();
    // A tracked read: the names follow a language change like every other row.
    let locale = day_localization::locale().get();
    let mut sections = Vec::new();

    let news = catalog.news(&feed::today());
    if !news.is_empty() {
        let mut section = Section::new().title(res::str::news_header());
        for item in news {
            let Some(title) = feed::pick(&item.title, &locale, "en") else {
                continue;
            };
            let id = day_core::id!(appfair_news, item.id.as_str());
            let body = feed::pick(&item.body, &locale, "en");
            let row = match (&item.url, body) {
                (Some(url), Some(body)) => rows::link(title, url.clone()).caption(body),
                (Some(url), None) => rows::link(title, url.clone()),
                (None, Some(body)) => rows::info(title, "").caption(body),
                (None, None) => rows::info(title, ""),
            };
            section = section.row(row.id(id));
        }
        sections.push(section);
    }

    let platform = feed::Platform::HOST;
    let app_id = day_process::storage::app_id();
    let mut section = Section::new().title(res::str::apps_header());
    section = match platform {
        feed::Platform::Ios => section.footer(res::str::apps_footer_ios()),
        feed::Platform::Android => section.footer(res::str::apps_footer_android()),
        feed::Platform::Other => section.footer(res::str::apps_footer_other()),
    };
    for app in catalog.listed(platform, &app_id) {
        if let Some(row) = app_row(&catalog, app, platform, &locale) {
            section = section.row(row);
        }
    }
    section =
        section.row(rows::link(res::str::all_apps(), APPS_URL).id(day_core::id!(appfair_all_apps)));
    sections.push(section);
    sections
}

/// One app: its thumbnail, its name over its one-line summary, and a tap that opens its store
/// page in the system's handler (the App Store or Google Play app, where one is installed).
fn app_row(
    catalog: &feed::Catalog,
    app: &feed::App,
    platform: feed::Platform,
    locale: &str,
) -> Option<Row> {
    let name = feed::pick(&app.name, locale, &app.locale)?;
    let link = app.link(platform)?;
    let mut row = rows::link(name, link).id(day_core::id!(appfair_app, app.token.as_str()));
    if let Some(picture) = catalog.icon(app).or_else(mark) {
        row = row.image(picture);
    }
    if let Some(summary) = feed::pick(&app.summary, locale, &app.locale) {
        row = row.caption(summary);
    }
    Some(row)
}

// ---------------------------------------------------------------------------
// The lifecycle hook
// ---------------------------------------------------------------------------

/// A moment in the app's life the module hears.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Moment {
    /// The process started and its first window is up. Heard once per process: Android
    /// rebuilding the activity (a theme or language change) is not another launch.
    Launch,
    /// The app came back to the foreground (phones and tablets).
    Foreground,
    /// The app left the foreground (phones and tablets).
    Background,
}

/// What the module has heard since the process started.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Session {
    /// Whether [`Moment::Launch`] was heard.
    pub launched: bool,
    /// How many times the app returned to the foreground.
    pub foregrounds: u32,
    /// How many times it left.
    pub backgrounds: u32,
}

thread_local! {
    static SESSION: Cell<Option<Signal<Session>>> = const { Cell::new(None) };
    /// The number of the latest [`startup`]: the registration whose handlers count.
    static REGISTRATION: Cell<u64> = const { Cell::new(0) };
}

fn session_signal() -> Signal<Session> {
    SESSION.with(|cell| {
        cell.get().unwrap_or_else(|| {
            let signal = Scope::root().enter(|| Signal::global(Session::default()));
            cell.set(Some(signal));
            signal
        })
    })
}

/// What the module has heard so far. A tracked read: a label built from it follows along.
pub fn session() -> Session {
    session_signal().get()
}

/// The provider's startup, run inside each `Preferences::install()`: register for the
/// lifecycle moments. day-core forgets every handler before a root is rebuilt, and an app can
/// also install its settings twice under one root (a test page does), which leaves the earlier
/// handlers registered. So each registration is numbered, and only the latest one counts.
fn startup() {
    let registration = next_registration();
    for (phase, moment) in [
        (Lifecycle::DidLaunch, Moment::Launch),
        (Lifecycle::WillEnterForeground, Moment::Foreground),
        (Lifecycle::DidEnterBackground, Moment::Background),
    ] {
        if day_core::lifecycle_supported(phase) {
            day_core::on_lifecycle(phase, move || hear_from(registration, moment));
        }
    }
}

fn next_registration() -> u64 {
    REGISTRATION.with(|latest| {
        latest.set(latest.get() + 1);
        latest.get()
    })
}

/// A moment reported to the handlers of `registration`. One an earlier registration left
/// behind reports it too, and is not counted again.
fn hear_from(registration: u64, moment: Moment) {
    if REGISTRATION.with(Cell::get) == registration {
        hear(moment);
    }
}

/// Take in one moment. This release keeps the count and does nothing else: it shows nothing and
/// makes no request, so adopting the module changes nothing about how an app starts.
fn hear(moment: Moment) {
    let signal = session_signal();
    let mut session = signal.get_untracked();
    match moment {
        Moment::Launch if session.launched => return,
        Moment::Launch => session.launched = true,
        Moment::Foreground => session.foregrounds += 1,
        Moment::Background => session.backgrounds += 1,
    }
    signal.set(session);
    log::debug!("App Fair module heard {moment:?} ({MARKER})");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_marker_names_the_crate_and_its_version() {
        assert_eq!(
            MARKER,
            format!("day-piece-appfair/{}", env!("CARGO_PKG_VERSION"))
        );
        // The marker is the stamp without its NUL, so the NUL follows it in the binary.
        assert_eq!(STAMP.as_ptr(), MARKER.as_ptr());
        assert_eq!(STAMP.as_bytes()[MARKER.len()], 0);
    }

    #[test]
    fn the_mark_is_a_png() {
        let mark = feed::from_checkout(&assets::mark_png).expect("the mark is in the crate");
        assert!(mark.starts_with(b"\x89PNG"));
    }

    #[test]
    fn the_provider_is_the_appfair_group() {
        assert_eq!(APP_FAIR.id, "appfair");
        assert!((APP_FAIR.available)());
        assert!(APP_FAIR.startup.is_some());
    }

    #[test]
    fn only_the_latest_registration_counts_a_moment() {
        let before = session_signal().get_untracked();
        let (first, second) = (next_registration(), next_registration());
        // Both registrations' handlers run for one return to the foreground.
        hear_from(first, Moment::Foreground);
        hear_from(second, Moment::Foreground);
        let after = session_signal().get_untracked();
        assert_eq!(after.foregrounds, before.foregrounds + 1);
    }

    #[test]
    fn the_links_are_https() {
        for url in [DONATE_URL, WEBSITE_URL, APPS_URL, FEED_URL] {
            assert!(url.starts_with("https://"), "{url}");
        }
        assert_eq!(DONATE_URL, "https://appfair.org/donate/");
    }
}
