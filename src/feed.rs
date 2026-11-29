// Copyright © The Daybrite Project
// SPDX-License-Identifier: GPL-2.0-or-later

//! The App Fair client feed (`https://appfair.net/api/v1/apps.json`): its model, the three
//! places a copy comes from, and the refresh the page asks for when it opens.
//!
//! A copy comes from, in order of preference: the app's cache directory (the last download),
//! the copy `day build` bundles with the app (`resource/assets/day-piece-appfair/`), and the
//! network. The page draws whichever is in memory and never waits: [`refresh`] downloads in the
//! background and swaps the new copy in when it differs.
//!
//! The request is a GET of a public file with the same `User-Agent` from every app, so it
//! identifies neither the user nor the app. It is only made while the App Fair page is on screen.

use std::cell::{OnceCell, RefCell};
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use day_part_http::{CacheValidators, Request};
use day_reactive::{Scope, Signal};
use day_spec::AssetName;
use serde_json::Value;

use crate::assets;

/// Where the feed is published. Schema 1 only ever gains optional keys; a change that removes
/// or renames one is published under `/api/v2/`.
pub const FEED_URL: &str = "https://appfair.net/api/v1/apps.json";

/// The feed schema this client reads.
const SCHEMA: u64 = 1;
/// The most a response may carry before the transfer is cancelled.
const MAX_FEED_BYTES: usize = 512 * 1024;
const MAX_ICON_BYTES: usize = 256 * 1024;
/// Bounds on what one feed can make the page draw.
const MAX_APPS: usize = 200;
const MAX_ANNOUNCEMENTS: usize = 10;
const MAX_LOCALES: usize = 64;
const MAX_TEXT_CHARS: usize = 240;
const MAX_URL_BYTES: usize = 2048;
const TIMEOUT: Duration = Duration::from_secs(20);
/// How long a successful refresh stands before the page asks again.
const REFRESH_INTERVAL: Duration = Duration::from_mins(15);

/// Localized text, by locale tag (`en`, `pt-BR`, `zh-CN`).
pub type Texts = BTreeMap<String, String>;

/// One store listing of an app.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Listing {
    /// The bundle identifier or package name, where the feed knows it.
    pub id: Option<String>,
    /// The store page.
    pub store: String,
}

/// One App Fair app.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct App {
    /// The registry token (`Fleet-Reader`): the app's stable identity in the feed.
    pub token: String,
    /// The app's default locale, the fallback for its texts.
    pub locale: String,
    pub name: Texts,
    pub summary: Texts,
    /// The thumbnail's address.
    pub icon: Option<String>,
    /// The app's page on appfair.net.
    pub page: Option<String>,
    pub ios: Option<Listing>,
    pub android: Option<Listing>,
}

/// A news item the App Fair publishes to every app.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Announcement {
    pub id: String,
    pub title: Texts,
    pub body: Texts,
    pub url: Option<String>,
    /// The platforms it is for; empty means all of them.
    pub platforms: Vec<String>,
    /// The first and last day it shows (`YYYY-MM-DD`, UTC), each optional.
    pub from: Option<String>,
    pub until: Option<String>,
}

/// One parsed feed.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Feed {
    pub apps: Vec<App>,
    pub announcements: Vec<Announcement>,
}

/// The platform family the page lists apps for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Platform {
    Ios,
    Android,
    /// A desktop, the web, HarmonyOS: no store of the feed's, so apps link to appfair.net.
    Other,
}

impl Platform {
    /// The platform this binary was built for.
    pub const HOST: Platform = if cfg!(target_os = "ios") {
        Platform::Ios
    } else if cfg!(target_os = "android") {
        Platform::Android
    } else {
        Platform::Other
    };

    /// The name an announcement's `platforms` list uses for this build.
    pub const HOST_NAME: &'static str = if cfg!(target_os = "ios") {
        "ios"
    } else if cfg!(target_os = "android") {
        "android"
    } else if cfg!(target_os = "macos") {
        "macos"
    } else if cfg!(target_os = "windows") {
        "windows"
    } else if cfg!(target_family = "wasm") {
        "web"
    } else if cfg!(target_env = "ohos") {
        "harmonyos"
    } else {
        "linux"
    };
}

// ---------------------------------------------------------------------------
// Parsing
// ---------------------------------------------------------------------------

impl Feed {
    /// Read a feed document. Entries that are malformed or carry nothing to show are skipped,
    /// so one bad entry cannot empty the page.
    ///
    /// # Errors
    ///
    /// A message when the bytes are not JSON, the schema is not one this client reads, or the
    /// document has no `apps` array.
    pub fn parse(bytes: &[u8]) -> Result<Feed, String> {
        let root: Value = serde_json::from_slice(bytes).map_err(|e| format!("not JSON: {e}"))?;
        match root.get("schema").and_then(Value::as_u64) {
            Some(SCHEMA) => {}
            other => return Err(format!("schema {other:?}, expected {SCHEMA}")),
        }
        let apps = root
            .get("apps")
            .and_then(Value::as_array)
            .ok_or("no apps array")?
            .iter()
            .filter_map(App::parse)
            .take(MAX_APPS)
            .collect();
        let announcements = root
            .get("announcements")
            .and_then(Value::as_array)
            .map_or_default(|list| {
                list.iter()
                    .filter_map(Announcement::parse)
                    .take(MAX_ANNOUNCEMENTS)
                    .collect()
            });
        Ok(Feed {
            apps,
            announcements,
        })
    }
}

impl App {
    fn parse(v: &Value) -> Option<App> {
        let token = text(v.get("token"))?;
        let name = texts(v.get("name"));
        if name.is_empty() {
            return None;
        }
        let app = App {
            token,
            locale: text(v.get("locale")).unwrap_or_else(|| "en".to_owned()),
            name,
            summary: texts(v.get("summary")),
            icon: https(v.get("icon")),
            page: https(v.get("page")),
            ios: Listing::parse(v.get("ios")),
            android: Listing::parse(v.get("android")),
        };
        // An entry with nowhere to go is not a row.
        (app.page.is_some() || app.ios.is_some() || app.android.is_some()).then_some(app)
    }

    /// Where a tap takes the user on `platform`: that platform's store, or the app's page on
    /// appfair.net where the feed lists no store for the platform family.
    pub fn link(&self, platform: Platform) -> Option<&str> {
        let ios = self.ios.as_ref().map(|l| l.store.as_str());
        let android = self.android.as_ref().map(|l| l.store.as_str());
        match platform {
            Platform::Ios => ios,
            Platform::Android => android,
            Platform::Other => self.page.as_deref().or(ios).or(android),
        }
    }

    /// Whether this entry is the app with the identifier `app_id`: a listing's id, or the
    /// id an App Fair app derives from its token (`org.appfair.app.<Token>`). Letters and
    /// digits decide: an app's bundle identifier and package name differ only in punctuation
    /// (`Faire-Games`, `Faire_Games`), and the build knows one id for both.
    pub fn is(&self, app_id: &str) -> bool {
        let plain = |id: &str| -> String {
            id.chars()
                .filter(char::is_ascii_alphanumeric)
                .map(|c| c.to_ascii_lowercase())
                .collect()
        };
        let want = plain(app_id);
        let derived = format!("org.appfair.app.{}", self.token);
        [&self.ios, &self.android]
            .into_iter()
            .filter_map(|l| l.as_ref()?.id.as_deref())
            .chain(std::iter::once(derived.as_str()))
            .any(|id| plain(id) == want)
    }
}

impl Listing {
    fn parse(v: Option<&Value>) -> Option<Listing> {
        let v = v?;
        Some(Listing {
            id: text(v.get("id")),
            store: https(v.get("store"))?,
        })
    }
}

impl Announcement {
    fn parse(v: &Value) -> Option<Announcement> {
        let title = texts(v.get("title"));
        if title.is_empty() {
            return None;
        }
        // A date that does not parse hides the item: showing it outside its window is the
        // worse mistake.
        let day = |key: &str| match v.get(key) {
            None | Some(Value::Null) => Some(None),
            Some(d) => text(Some(d)).filter(|d| is_day(d)).map(Some),
        };
        Some(Announcement {
            id: text(v.get("id"))?,
            title,
            body: texts(v.get("body")),
            url: https(v.get("url")),
            platforms: v
                .get("platforms")
                .and_then(Value::as_array)
                .map_or_default(|list| list.iter().filter_map(|p| text(Some(p))).collect()),
            from: day("from")?,
            until: day("until")?,
        })
    }

    /// Whether the item shows on the platform named `platform` on `today` (`YYYY-MM-DD`).
    pub fn shows(&self, platform: &str, today: &str) -> bool {
        (self.platforms.is_empty()
            || self
                .platforms
                .iter()
                .any(|p| p.eq_ignore_ascii_case(platform)))
            && self.from.as_deref().is_none_or(|from| from <= today)
            && self.until.as_deref().is_none_or(|until| today <= until)
    }
}

/// A non-empty string, trimmed and capped.
fn text(v: Option<&Value>) -> Option<String> {
    let s = v?.as_str()?.trim();
    (!s.is_empty()).then(|| s.chars().take(MAX_TEXT_CHARS).collect())
}

/// A map of locale tag to text.
fn texts(v: Option<&Value>) -> Texts {
    v.and_then(Value::as_object).map_or_default(|map| {
        map.iter()
            .filter_map(|(tag, value)| Some((tag.clone(), text(Some(value))?)))
            .take(MAX_LOCALES)
            .collect()
    })
}

/// An `https` address with a host and no credentials; anything else is dropped. The page only
/// ever hands these to the system's handler, and a feed never gets to name another scheme.
fn https(v: Option<&Value>) -> Option<String> {
    let url = v?.as_str()?;
    let rest = url.strip_prefix("https://")?;
    let authority = rest.split(['/', '?', '#']).next()?;
    let plain = url.len() <= MAX_URL_BYTES
        && !authority.is_empty()
        && !authority.contains('@')
        && url.chars().all(|c| !c.is_whitespace() && !c.is_control());
    plain.then(|| url.to_owned())
}

/// `YYYY-MM-DD`.
fn is_day(s: &str) -> bool {
    let b = s.as_bytes();
    b.len() == 10
        && b.iter().enumerate().all(|(i, c)| match i {
            4 | 7 => *c == b'-',
            _ => c.is_ascii_digit(),
        })
}

/// The text for `locale` out of a localized map: the exact tag, then the same language (`pt`
/// for `pt-BR`), then the entry's `default` locale, then English, then whatever is there.
pub fn pick<'a>(texts: &'a Texts, locale: &str, default: &str) -> Option<&'a str> {
    let language = |tag: &str| {
        tag.split(['-', '_'])
            .next()
            .unwrap_or_default()
            .to_ascii_lowercase()
    };
    let exact = |want: &str| {
        texts
            .iter()
            .find(|(tag, _)| tag.eq_ignore_ascii_case(want))
            .map(|(_, text)| text.as_str())
    };
    exact(locale)
        .or_else(|| {
            let want = language(locale);
            texts
                .iter()
                .find(|(tag, _)| !want.is_empty() && language(tag) == want)
                .map(|(_, text)| text.as_str())
        })
        .or_else(|| exact(default))
        .or_else(|| exact("en"))
        .or_else(|| texts.values().next().map(String::as_str))
}

/// Today's date in UTC as `YYYY-MM-DD`, from Day's wall clock (the browser's on the web, where
/// `std::time` has none).
pub fn today() -> String {
    day_of(day_spec::now_epoch_secs().max(0).cast_unsigned() / 86_400)
}

/// The civil date of a day count since 1970-01-01 (the proleptic Gregorian calendar).
fn day_of(days: u64) -> String {
    let z = days + 719_468;
    let era = z / 146_097;
    let doe = z % 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + u64::from(month <= 2);
    format!("{year:04}-{month:02}-{day:02}")
}

// ---------------------------------------------------------------------------
// The catalog: a feed and its thumbnails
// ---------------------------------------------------------------------------

/// A fetched thumbnail and the address it came from.
#[derive(Clone)]
struct Icon {
    url: String,
    bytes: Arc<Vec<u8>>,
}

/// What the page draws from: a feed, and the thumbnails in hand for it by app token.
#[derive(Clone, Default)]
pub struct Catalog {
    pub feed: Feed,
    icons: BTreeMap<String, Icon>,
    /// What the server said identifies `feed`, for the next request to revalidate against.
    /// Empty for the bundled copy and for a download the server gave no validators. They
    /// travel with the feed they describe: a 304 answers "the copy you named is current", and
    /// the copy to keep is this one.
    validators: CacheValidators,
}

impl Catalog {
    /// The apps to list on `platform`: the ones with somewhere to go there, without the app
    /// that is running.
    pub fn listed(&self, platform: Platform, app_id: &str) -> Vec<&App> {
        self.feed
            .apps
            .iter()
            .filter(|app| app.link(platform).is_some() && !app.is(app_id))
            .collect()
    }

    /// The news items to show on this build today.
    pub fn news(&self, today: &str) -> Vec<&Announcement> {
        self.feed
            .announcements
            .iter()
            .filter(|a| a.shows(Platform::HOST_NAME, today))
            .collect()
    }

    /// The thumbnail in hand for `app`.
    pub fn icon(&self, app: &App) -> Option<Arc<Vec<u8>>> {
        self.icons.get(&app.token).map(|icon| icon.bytes.clone())
    }

    /// Whether the page would draw `other` differently.
    fn differs(&self, other: &Catalog) -> bool {
        let addresses = |c: &Catalog| -> Vec<(String, String)> {
            c.icons
                .iter()
                .map(|(token, icon)| (token.clone(), icon.url.clone()))
                .collect()
        };
        self.feed != other.feed || addresses(self) != addresses(other)
    }

    /// The copy bundled with the app.
    fn bundled() -> Catalog {
        Catalog::bundled_with(&|name| day_core::resource(name.clone()).map(|r| r.to_vec()))
    }

    /// The bundled copy, read through `read`: the feed (`apps.json`) and one thumbnail per
    /// app (`icons/<token>.png`). Empty where the files are not in the bundle, which is a
    /// binary `day build` did not stage; the page then lists the apps after its first download.
    fn bundled_with(read: &dyn Fn(&AssetName) -> Option<Vec<u8>>) -> Catalog {
        let Some(bytes) = read(&assets::apps_json) else {
            log::debug!("App Fair: no bundled feed in this build");
            return Catalog::default();
        };
        let feed = Feed::parse(&bytes).unwrap_or_else(|e| {
            log::warn!("App Fair: the bundled feed does not parse: {e}");
            Feed::default()
        });
        let icons = feed
            .apps
            .iter()
            .filter_map(|app| {
                let name = assets::icons.join(&format!("{}.png", file_token(&app.token)?));
                Some((
                    app.token.clone(),
                    Icon {
                        url: app.icon.clone().unwrap_or_default(),
                        bytes: Arc::new(read(&name)?),
                    },
                ))
            })
            .collect();
        Catalog {
            feed,
            icons,
            validators: CacheValidators::default(),
        }
    }

    /// The last download, from `dir`: the feed, the thumbnails stored for it, and the
    /// validators stored with it. `None` when there is no feed there or it does not parse, and
    /// then its validators are not read either: they describe a copy this client cannot use.
    fn cached(dir: &Path) -> Option<Catalog> {
        let feed = Feed::parse(&std::fs::read(dir.join(FEED_FILE)).ok()?).ok()?;
        let icons = feed
            .apps
            .iter()
            .filter_map(|app| {
                let url = app.icon.as_ref()?;
                let bytes = std::fs::read(icon_path(dir, url)).ok()?;
                Some((
                    app.token.clone(),
                    Icon {
                        url: url.clone(),
                        bytes: Arc::new(bytes),
                    },
                ))
            })
            .collect();
        Some(Catalog {
            feed,
            icons,
            validators: read_validators(dir),
        })
    }
}

/// A registry token as a file name (`icons/<token>.png`): letters, digits, `.`, `_` and `-`,
/// starting with a letter or digit. The feed's tokens all are; one that is not names no file.
fn file_token(token: &str) -> Option<&str> {
    let plain = token.len() <= 64
        && token.starts_with(|c: char| c.is_ascii_alphanumeric())
        && token
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'));
    plain.then_some(token)
}

// ---------------------------------------------------------------------------
// The cache directory: <cache>/appfair/{apps.json, apps.validators, icons/<hash>}
// ---------------------------------------------------------------------------

const FEED_FILE: &str = "apps.json";
const VALIDATORS_FILE: &str = "apps.validators";
const ICONS_DIR: &str = "icons";

/// The module's folder in the app's cache directory, where the platform has one.
fn cache_dir() -> Option<PathBuf> {
    Some(day_process::storage::cache_dir()?.join("appfair"))
}

/// The cache file of the thumbnail at `url`: a name derived from the address, so a new
/// address is a new file and nothing the feed says becomes a path.
fn icon_path(dir: &Path, url: &str) -> PathBuf {
    dir.join(ICONS_DIR).join(format!("{:016x}", fnv1a(url)))
}

/// FNV-1a, 64 bits: a file name for an address, not a security boundary.
fn fnv1a(s: &str) -> u64 {
    s.bytes().fold(0xcbf2_9ce4_8422_2325, |hash, byte| {
        (hash ^ u64::from(byte)).wrapping_mul(0x0000_0100_0000_01b3)
    })
}

/// Write `bytes` to `path` whole or not at all: a temporary file beside it, then a rename.
fn store(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let tmp = path.with_extension("tmp");
    std::fs::write(&tmp, bytes)?;
    std::fs::rename(&tmp, path)
}

fn read_validators(dir: &Path) -> CacheValidators {
    let text = std::fs::read_to_string(dir.join(VALIDATORS_FILE)).unwrap_or_default();
    let mut lines = text.lines().map(|l| (!l.is_empty()).then(|| l.to_owned()));
    CacheValidators {
        etag: lines.next().flatten(),
        last_modified: lines.next().flatten(),
    }
}

fn write_validators(dir: &Path, validators: &CacheValidators) {
    let line = |v: &Option<String>| v.as_deref().unwrap_or_default().replace(['\r', '\n'], "");
    let text = format!(
        "{}\n{}\n",
        line(&validators.etag),
        line(&validators.last_modified)
    );
    if let Err(e) = store(&dir.join(VALIDATORS_FILE), text.as_bytes()) {
        log::debug!("App Fair: could not store the feed's validators: {e}");
    }
}

/// Remove cached thumbnails the feed no longer names, so the folder stays the size of one feed.
fn prune_icons(dir: &Path, feed: &Feed) {
    let keep: BTreeSet<PathBuf> = feed
        .apps
        .iter()
        .filter_map(|app| Some(icon_path(dir, app.icon.as_ref()?)))
        .collect();
    let Ok(entries) = std::fs::read_dir(dir.join(ICONS_DIR)) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if !keep.contains(&path) {
            let _ = std::fs::remove_file(path);
        }
    }
}

// ---------------------------------------------------------------------------
// The live state and the refresh
// ---------------------------------------------------------------------------

struct State {
    catalog: Rc<Catalog>,
    /// Bumped when a refresh replaces the catalog: what a page tracks.
    revision: Signal<u64>,
    refreshing: bool,
    /// When the last refresh succeeded, on Day's monotonic clock (`day_core::frame::now_secs`).
    refreshed: Option<f64>,
}

thread_local! {
    static STATE: RefCell<Option<State>> = const { RefCell::new(None) };
    /// The bundled copy, read from the bundle once.
    static BUNDLED: OnceCell<Rc<Catalog>> = const { OnceCell::new() };
}

fn bundled() -> Rc<Catalog> {
    BUNDLED.with(|b| b.get_or_init(|| Rc::new(Catalog::bundled())).clone())
}

fn with_state<R>(f: impl FnOnce(&mut State) -> R) -> R {
    STATE.with(|state| {
        let mut state = state.borrow_mut();
        let state = state.get_or_insert_with(|| State {
            catalog: initial(),
            revision: Scope::root().enter(|| Signal::global(0)),
            refreshing: false,
            refreshed: None,
        });
        f(state)
    })
}

/// The copy the page starts from: the last download when there is one, else the bundled one.
fn initial() -> Rc<Catalog> {
    if !driven()
        && let Some(catalog) = cache_dir().as_deref().and_then(Catalog::cached)
    {
        return Rc::new(catalog);
    }
    bundled()
}

/// Whether a dayscript (`day launch --script`) or an app test (`day test`) is driving the app.
/// The page then keeps to the bundled copy and makes no request, so walkthroughs, store
/// screenshots and tests see the same list on every run.
fn driven() -> bool {
    // `day::env`, not `std::env`: a browser has no process environment, and `day launch` hands
    // the page its values in the address.
    day::env("DAY_SCRIPT").is_some_and(|s| !s.is_empty())
        || day_core::conformance::active().is_some()
}

/// The catalog as it stands. A tracked read: a page that calls this is rebuilt when a refresh
/// replaces the catalog.
pub fn current() -> Rc<Catalog> {
    if driven() {
        return bundled();
    }
    let (revision, catalog) = with_state(|s| (s.revision, s.catalog.clone()));
    // Read for the subscription alone: the number says nothing, its changes do.
    let _ = revision.get();
    catalog
}

/// Download the feed if the copy in hand is due for it. Called when the App Fair page is built,
/// and from nowhere else: the module makes no request the user did not open the page for.
pub fn refresh() {
    if driven() {
        return;
    }
    let start = with_state(|s| {
        let now = day_core::frame::now_secs();
        let fresh = s
            .refreshed
            .is_some_and(|at| now - at < REFRESH_INTERVAL.as_secs_f64());
        if s.refreshing || fresh {
            return None;
        }
        s.refreshing = true;
        Some(s.catalog.clone())
    });
    let Some(have) = start else {
        return;
    };
    let app_id = day_process::storage::app_id();
    // In the root scope: the download outlives the page that asked for it.
    Scope::root().enter(|| {
        day_core::task(async move {
            let fetched = download(cache_dir(), &have, &app_id).await;
            finish(fetched);
        });
    });
}

/// Install a download's result and tell the page when it changed what the page draws.
fn finish(fetched: Option<Catalog>) {
    let revision = with_state(|s| {
        s.refreshing = false;
        let catalog = fetched?;
        s.refreshed = Some(day_core::frame::now_secs());
        if !s.catalog.differs(&catalog) {
            return None;
        }
        s.catalog = Rc::new(catalog);
        Some(s.revision)
    });
    // Outside the borrow: the write runs the page's rebuild, which reads the state again.
    if let Some(revision) = revision {
        revision.update(|r| *r += 1);
    }
}

fn request(url: &str) -> Request {
    Request::get(url)
        .header("User-Agent", crate::MARKER)
        .timeout(TIMEOUT)
}

/// The feed request for a client holding `have`: conditional on the validators of the feed in
/// hand, and unconditional when that feed has none (the bundled copy). A 304 has no body, so
/// it may only ever confirm the copy this client would keep showing.
fn feed_request(have: &Catalog) -> Request {
    let req = request(FEED_URL).header("Accept", "application/json");
    if have.validators.is_empty() {
        req
    } else {
        req.conditional(&have.validators)
    }
}

/// One refresh: the feed (revalidated against the copy in hand), then every thumbnail the page
/// will show that is not in hand. `None` when the feed could not be had; the page keeps what
/// it has and the next visit asks again.
async fn download(dir: Option<PathBuf>, have: &Catalog, app_id: &str) -> Option<Catalog> {
    let dir = dir.as_deref();
    let response =
        match day_part_http::fetch_limited_future(feed_request(have), MAX_FEED_BYTES).await {
            Ok(response) => response,
            Err(e) => {
                log::debug!("App Fair: the feed did not load: {e:?}");
                return None;
            }
        };
    let validators = have.validators.updated(&response);
    let feed = match response.status {
        200 => match Feed::parse(&response.body) {
            Ok(feed) => {
                if let Some(dir) = dir {
                    // The feed first: validators on disk never describe a newer copy than the
                    // feed beside them.
                    match store(&dir.join(FEED_FILE), &response.body) {
                        Ok(()) => write_validators(dir, &validators),
                        Err(e) => log::debug!("App Fair: could not cache the feed: {e}"),
                    }
                }
                feed
            }
            Err(e) => {
                log::warn!("App Fair: the feed does not parse: {e}");
                return None;
            }
        },
        // Only a conditional request is answered this way, and only a feed that parsed
        // carries the validators that make a request conditional.
        304 if !have.validators.is_empty() => have.feed.clone(),
        status => {
            log::debug!("App Fair: the feed answered {status}");
            return None;
        }
    };

    let mut icons = BTreeMap::new();
    for app in feed
        .apps
        .iter()
        .filter(|app| app.link(Platform::HOST).is_some() && !app.is(app_id))
    {
        let Some(url) = &app.icon else {
            continue;
        };
        let held = have.icons.get(&app.token);
        if let Some(icon) = held.filter(|icon| icon.url == *url) {
            icons.insert(app.token.clone(), icon.clone());
            continue;
        }
        let bytes = match dir.and_then(|d| std::fs::read(icon_path(d, url)).ok()) {
            Some(bytes) => Some(bytes),
            None => fetch_icon(dir, url).await,
        };
        match (bytes, held) {
            (Some(bytes), _) => {
                icons.insert(
                    app.token.clone(),
                    Icon {
                        url: url.clone(),
                        bytes: Arc::new(bytes),
                    },
                );
            }
            // The app's earlier picture is better than none; its old address makes the next
            // refresh ask again.
            (None, Some(icon)) => {
                icons.insert(app.token.clone(), icon.clone());
            }
            (None, None) => {}
        }
    }
    if let Some(dir) = dir {
        prune_icons(dir, &feed);
    }
    Some(Catalog {
        feed,
        icons,
        validators,
    })
}

async fn fetch_icon(dir: Option<&Path>, url: &str) -> Option<Vec<u8>> {
    let response = day_part_http::fetch_limited_future(request(url), MAX_ICON_BYTES)
        .await
        .ok()?;
    if response.status != 200 || response.body.is_empty() {
        return None;
    }
    if let Some(dir) = dir
        && let Err(e) = store(&icon_path(dir, url), &response.body)
    {
        log::debug!("App Fair: could not cache a thumbnail: {e}");
    }
    Some(response.body)
}

/// A bundled file read from this checkout by its generated name, for the tests: the names
/// `day build` stages the files under are their paths below `resource/assets/`.
#[cfg(test)]
pub(crate) fn from_checkout(name: &AssetName) -> Option<Vec<u8>> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("resource/assets");
    std::fs::read(root.join(name.as_str())).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = r#"{
      "schema": 1,
      "generated": "2026-11-27T10:00:00Z",
      "apps": [
        { "token": "Fleet-Reader", "locale": "en",
          "name": { "en": "Fleet Reader", "pt-BR": "Leitor Fleet" },
          "summary": { "en": "Feeds, quietly", "fr": "Des flux, en silence" },
          "icon": "https://appfair.net/api/v1/icons/Fleet-Reader-00.png",
          "page": "https://appfair.net/apps/fleet-reader/",
          "ios": { "id": "org.appfair.app.FleetReader", "store": "https://apps.apple.com/app/id1" },
          "android": { "id": "org.appfair.app.FleetReader",
                       "store": "https://play.google.com/store/apps/details?id=org.appfair.app.FleetReader" } },
        { "token": "Only-Android", "name": { "de": "Nur Android" },
          "android": { "store": "https://play.google.com/store/apps/details?id=x.y" } },
        { "token": "No-Links", "name": { "en": "Nowhere" } },
        { "token": "Bad-Link", "name": { "en": "Bad" }, "ios": { "store": "http://example.com/" } },
        { "name": { "en": "No token" }, "page": "https://appfair.net/x/" },
        "not an object"
      ],
      "announcements": [
        { "id": "all", "title": { "en": "Hello" }, "body": { "en": "World" } },
        { "id": "ios-only", "title": { "en": "iOS" }, "platforms": ["ios"],
          "url": "https://appfair.org/news/", "from": "2026-12-01", "until": "2026-12-31" },
        { "id": "bad-date", "title": { "en": "Bad" }, "from": "next week" },
        { "title": { "en": "No id" } }
      ],
      "a key from the future": true
    }"#;

    fn feed() -> Feed {
        Feed::parse(SAMPLE.as_bytes()).expect("the sample parses")
    }

    #[test]
    fn parse_keeps_usable_entries_and_skips_the_rest() {
        let feed = feed();
        let tokens: Vec<&str> = feed.apps.iter().map(|a| a.token.as_str()).collect();
        assert_eq!(tokens, ["Fleet-Reader", "Only-Android"]);
        assert_eq!(
            feed.apps[1].locale, "en",
            "the default locale defaults to English"
        );
        let ids: Vec<&str> = feed.announcements.iter().map(|a| a.id.as_str()).collect();
        assert_eq!(ids, ["all", "ios-only"]);
    }

    #[test]
    fn parse_rejects_other_schemas_and_non_feeds() {
        assert!(Feed::parse(br#"{"schema": 2, "apps": []}"#).is_err());
        assert!(Feed::parse(br#"{"apps": []}"#).is_err());
        assert!(Feed::parse(br#"{"schema": 1}"#).is_err());
        assert!(Feed::parse(b"<html>").is_err());
        assert_eq!(
            Feed::parse(br#"{"schema": 1, "apps": []}"#),
            Ok(Feed::default())
        );
    }

    #[test]
    fn only_plain_https_addresses_survive() {
        let url = |s: &str| https(Some(&Value::String(s.to_owned())));
        assert!(url("https://apps.apple.com/app/id1").is_some());
        assert!(url("http://apps.apple.com/app/id1").is_none());
        assert!(url("market://details?id=org.example").is_none());
        assert!(url("javascript:alert(1)").is_none());
        assert!(url("https://").is_none());
        assert!(url("https://user:pw@example.com/").is_none());
        assert!(url("https://example.com/a b").is_none());
        assert!(
            url(&format!(
                "https://example.com/{}",
                "a".repeat(MAX_URL_BYTES)
            ))
            .is_none()
        );
    }

    #[test]
    fn link_follows_the_platform() {
        let feed = feed();
        let (both, android) = (&feed.apps[0], &feed.apps[1]);
        assert_eq!(
            both.link(Platform::Ios),
            Some("https://apps.apple.com/app/id1")
        );
        assert!(
            both.link(Platform::Android)
                .is_some_and(|l| l.contains("play.google.com"))
        );
        assert_eq!(
            both.link(Platform::Other),
            Some("https://appfair.net/apps/fleet-reader/")
        );
        assert_eq!(android.link(Platform::Ios), None);
        assert!(
            android
                .link(Platform::Other)
                .is_some_and(|l| l.contains("play.google.com"))
        );
    }

    #[test]
    fn listed_leaves_out_the_running_app_and_the_unreachable() {
        let catalog = Catalog {
            feed: feed(),
            ..Catalog::default()
        };
        let names = |platform, id: &str| -> Vec<String> {
            catalog
                .listed(platform, id)
                .iter()
                .map(|a| a.token.clone())
                .collect()
        };
        assert_eq!(names(Platform::Ios, "org.example.other"), ["Fleet-Reader"]);
        assert_eq!(
            names(Platform::Android, "org.example.other"),
            ["Fleet-Reader", "Only-Android"]
        );
        assert_eq!(
            names(Platform::Android, "org.appfair.app.fleetreader"),
            ["Only-Android"]
        );
        // A bundle identifier and a package name differ in punctuation alone.
        assert_eq!(
            names(Platform::Android, "org.appfair.app.Fleet_Reader"),
            ["Only-Android"]
        );
        assert_eq!(
            names(Platform::Android, "org.appfair.app.Fleet-Reader"),
            ["Only-Android"]
        );
        // The derived id covers an entry whose listing names none.
        assert_eq!(
            names(Platform::Android, "org.appfair.app.OnlyAndroid"),
            ["Fleet-Reader"]
        );
    }

    #[test]
    fn pick_falls_back_through_language_default_and_english() {
        let feed = feed();
        let app = &feed.apps[0];
        assert_eq!(pick(&app.name, "pt-BR", "en"), Some("Leitor Fleet"));
        assert_eq!(pick(&app.name, "pt-PT", "en"), Some("Leitor Fleet"));
        assert_eq!(pick(&app.name, "PT_br", "en"), Some("Leitor Fleet"));
        assert_eq!(pick(&app.name, "ja", "en"), Some("Fleet Reader"));
        assert_eq!(
            pick(&app.summary, "fr-CA", "en"),
            Some("Des flux, en silence")
        );
        let other = &feed.apps[1];
        assert_eq!(pick(&other.name, "ja", &other.locale), Some("Nur Android"));
        assert_eq!(pick(&Texts::new(), "en", "en"), None);
    }

    #[test]
    fn announcements_follow_platform_and_dates() {
        let feed = feed();
        let (all, ios) = (&feed.announcements[0], &feed.announcements[1]);
        assert!(all.shows("android", "2026-01-01"));
        assert!(ios.shows("ios", "2026-12-01"));
        assert!(ios.shows("iOS", "2026-12-31"));
        assert!(!ios.shows("ios", "2026-11-30"));
        assert!(!ios.shows("ios", "2027-01-01"));
        assert!(!ios.shows("android", "2026-12-15"));
    }

    #[test]
    fn day_of_matches_the_calendar() {
        assert_eq!(day_of(0), "1970-01-01");
        assert_eq!(day_of(59), "1970-03-01");
        assert_eq!(day_of(11_016), "2000-02-29");
        assert_eq!(day_of(20_784), "2026-11-27");
        assert!(is_day(&today()));
    }

    #[test]
    fn the_bundled_copy_parses_and_every_app_has_its_thumbnail() {
        let catalog = Catalog::bundled_with(&from_checkout);
        assert!(!catalog.feed.apps.is_empty(), "the bundled feed lists apps");
        assert!(
            catalog.validators.is_empty(),
            "the bundled copy has nothing to revalidate against"
        );
        for app in &catalog.feed.apps {
            let icon = catalog.icon(app);
            assert!(
                icon.is_some_and(|bytes| bytes.starts_with(b"\x89PNG")),
                "{} has a bundled PNG thumbnail",
                app.token
            );
            assert!(app.icon.is_some(), "{} names its thumbnail", app.token);
            assert!(pick(&app.name, "en", &app.locale).is_some());
        }
        // Every thumbnail in the crate belongs to a listed app.
        let icons = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("resource/assets")
            .join(assets::icons.as_str());
        for entry in std::fs::read_dir(icons).expect("the thumbnails' folder") {
            let name = entry.expect("a thumbnail").file_name();
            let name = name.to_string_lossy();
            let token = name.strip_suffix(".png").expect("thumbnails are PNG files");
            assert!(
                catalog.feed.apps.iter().any(|a| a.token == token),
                "{name} belongs to a listed app"
            );
        }
    }

    #[test]
    fn a_build_without_the_bundle_lists_nothing_and_still_asks() {
        let catalog = Catalog::bundled_with(&|_| None);
        assert_eq!(catalog.feed, Feed::default());
        assert!(catalog.validators.is_empty());
    }

    #[test]
    fn only_a_plain_token_names_a_thumbnail_file() {
        assert_eq!(file_token("Fleet-Reader"), Some("Fleet-Reader"));
        assert_eq!(file_token("a.b_c-1"), Some("a.b_c-1"));
        assert_eq!(file_token("../etc"), None);
        assert_eq!(file_token("a/b"), None);
        assert_eq!(file_token(".hidden"), None);
        assert_eq!(file_token(""), None);
        assert_eq!(file_token(&"a".repeat(65)), None);
    }

    fn sent(request: &Request, name: &str) -> Option<String> {
        request
            .headers()
            .iter()
            .find(|(n, _)| n.eq_ignore_ascii_case(name))
            .map(|(_, value)| value.clone())
    }

    /// The reported case: a download succeeded, then the cached feed was damaged. The client
    /// falls back to the bundled copy, and must not name the cached copy's validators: the
    /// server would answer 304 and the bundled list would stand as current.
    #[test]
    fn a_damaged_cache_is_not_revalidated() {
        let dir =
            std::env::temp_dir().join(format!("day-piece-appfair-damaged-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let validators = CacheValidators {
            etag: Some("\"abc\"".to_owned()),
            last_modified: Some("Fri, 27 Nov 2026 10:00:00 GMT".to_owned()),
        };

        store(&dir.join(FEED_FILE), SAMPLE.as_bytes()).expect("store the feed");
        write_validators(&dir, &validators);
        let cached = Catalog::cached(&dir).expect("the cache reads back");
        assert_eq!(cached.validators, validators);
        let request = feed_request(&cached);
        assert_eq!(sent(&request, "If-None-Match").as_deref(), Some("\"abc\""));
        assert!(sent(&request, "If-Modified-Since").is_some());

        store(&dir.join(FEED_FILE), b"{ not a feed").expect("damage the feed");
        assert!(
            Catalog::cached(&dir).is_none(),
            "a feed that does not parse is no cache"
        );
        // What `initial()` falls back to, and the request made for it.
        let fallback = Catalog::bundled_with(&from_checkout);
        let request = feed_request(&fallback);
        assert_eq!(sent(&request, "If-None-Match"), None);
        assert_eq!(sent(&request, "If-Modified-Since"), None);
        assert_eq!(sent(&request, "User-Agent").as_deref(), Some(crate::MARKER));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_cache_round_trips_and_prunes() {
        let dir =
            std::env::temp_dir().join(format!("day-piece-appfair-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        assert!(Catalog::cached(&dir).is_none(), "no cache yet");

        let feed = feed();
        store(&dir.join(FEED_FILE), SAMPLE.as_bytes()).expect("store the feed");
        let url = feed.apps[0].icon.clone().expect("the sample names an icon");
        store(&icon_path(&dir, &url), b"\x89PNG fake").expect("store an icon");
        store(&icon_path(&dir, "https://appfair.net/gone.png"), b"old").expect("store a stray");
        write_validators(
            &dir,
            &CacheValidators {
                etag: Some("\"abc\"".to_owned()),
                last_modified: None,
            },
        );

        let cached = Catalog::cached(&dir).expect("the cache reads back");
        assert_eq!(cached.feed, feed);
        assert_eq!(
            cached.icon(&feed.apps[0]).as_deref().map(Vec::as_slice),
            Some(&b"\x89PNG fake"[..])
        );
        assert!(cached.icon(&feed.apps[1]).is_none());
        let validators = read_validators(&dir);
        assert_eq!(validators.etag.as_deref(), Some("\"abc\""));
        assert_eq!(validators.last_modified, None);

        prune_icons(&dir, &feed);
        assert!(icon_path(&dir, &url).is_file(), "a named thumbnail stays");
        assert!(
            !icon_path(&dir, "https://appfair.net/gone.png").exists(),
            "a stray goes"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn differs_sees_a_new_feed_or_a_new_thumbnail_address() {
        let base = Catalog {
            feed: feed(),
            ..Catalog::default()
        };
        assert!(!base.differs(&base.clone()));
        let mut renamed = base.clone();
        renamed.feed.apps[0]
            .name
            .insert("en".into(), "Fleet".into());
        assert!(base.differs(&renamed));
        let mut pictured = base.clone();
        pictured.icons.insert(
            "Fleet-Reader".into(),
            Icon {
                url: "https://appfair.net/a.png".into(),
                bytes: Arc::new(vec![1]),
            },
        );
        assert!(base.differs(&pictured));
    }
}
