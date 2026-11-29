// Copyright © The Daybrite Project
// SPDX-License-Identifier: GPL-2.0-or-later

//! Distribution checks for optional app features. Call on the Day UI thread.

/// The channels that may offer a feature in a release build. Restrictions apply only on
/// their respective platforms. Debug builds enable every gate by default.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum FeatureGate {
    #[default]
    Everywhere,
    /// On iOS, require a confirmed alternative marketplace installation.
    OutsideAppStore,
    /// On Android, require a successful installer lookup indicating a non-Play installation.
    OutsideGooglePlay,
    /// Apply both mobile store restrictions.
    IndependentDistribution,
}

impl FeatureGate {
    /// Reads the current installation's channel. A Day view or effect that reads this
    /// on iOS updates when the asynchronous marketplace check finishes.
    /// A mobile debug launch with `APPFAIR_STORE_SCREENSHOTS=1` evaluates the gate for
    /// the platform's store, so a simulator or sideload can capture its listing.
    pub fn is_enabled(self) -> bool {
        #[cfg(all(debug_assertions, any(target_os = "ios", target_os = "android")))]
        {
            static STORE_SCREENSHOTS: std::sync::LazyLock<bool> = std::sync::LazyLock::new(|| {
                day::env("APPFAIR_STORE_SCREENSHOTS").as_deref() == Some("1")
            });
            if *STORE_SCREENSHOTS {
                return self.allows(if cfg!(target_os = "ios") {
                    Distribution::IosStandardOrUnknown
                } else {
                    Distribution::GooglePlay
                });
            }
        }
        self == Self::Everywhere || cfg!(debug_assertions) || self.allows(Distribution::current())
    }

    /// Evaluate the release policy for a given installation, independent of the build profile.
    pub const fn allows(self, distribution: Distribution) -> bool {
        match distribution {
            Distribution::IosStandardOrUnknown => {
                !matches!(self, Self::OutsideAppStore | Self::IndependentDistribution)
            }
            Distribution::GooglePlay | Distribution::AndroidUnknown => !matches!(
                self,
                Self::OutsideGooglePlay | Self::IndependentDistribution
            ),
            Distribution::IosMarketplace
            | Distribution::AndroidOutsidePlay
            | Distribution::OtherPlatform => true,
        }
    }
}

/// Installation source as reported by the local platform. This is a catalog signal,
/// unsuitable for authenticating a purchase or granting an entitlement.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum Distribution {
    /// App Store, `TestFlight`, other iOS distribution, or no confirmed marketplace yet.
    IosStandardOrUnknown,
    IosMarketplace,
    GooglePlay,
    /// A third-party installer or a sideload with no installer of record.
    AndroidOutsidePlay,
    /// Android could not read the install record.
    AndroidUnknown,
    OtherPlatform,
}

impl Distribution {
    /// Look up the installation source on the Day UI thread. Independent of debug mode.
    pub fn current() -> Self {
        #[cfg(target_os = "ios")]
        {
            ios::current()
        }
        #[cfg(target_os = "android")]
        {
            android::current()
        }
        #[cfg(not(any(target_os = "ios", target_os = "android")))]
        {
            Self::OtherPlatform
        }
    }
}

#[cfg(target_os = "ios")]
mod ios {
    use super::Distribution;
    use day_reactive::Signal;
    use std::cell::OnceCell;

    thread_local! {
        static CHANNEL: OnceCell<Signal<Distribution>> = const { OnceCell::new() };
    }

    unsafe extern "C" {
        fn day_appfair_check_marketplace(confirmed: extern "C" fn());
    }

    extern "C" fn marketplace_confirmed() {
        CHANNEL.with(|cell| {
            if let Some(channel) = cell.get() {
                channel.set_if_changed(Distribution::IosMarketplace);
            }
        });
    }

    pub(super) fn current() -> Distribution {
        CHANNEL.with(|cell| {
            if let Some(channel) = cell.get() {
                return channel.get();
            }
            let channel = Signal::global(Distribution::IosStandardOrUnknown);
            cell.set(channel)
                .expect("first channel lookup on the UI thread");
            // SAFETY: the Swift bridge takes a static C function and calls it on the main actor.
            unsafe { day_appfair_check_marketplace(marketplace_confirmed) };
            channel.get()
        })
    }
}

#[cfg(target_os = "android")]
mod android {
    use super::Distribution;
    use std::sync::OnceLock;

    day_platform_android::java_class! {
        AppFairDistribution => dev.daybrite.day.bridge.AppFairDistribution,
        methods { static fn installChannel() -> jint, },
    }

    pub(super) fn current() -> Distribution {
        static CHANNEL: OnceLock<Distribution> = OnceLock::new();
        *CHANNEL.get_or_init(|| {
            match day_platform_android::java(|env| AppFairDistribution::installChannel(env)) {
                Some(1) => Distribution::GooglePlay,
                Some(2) => Distribution::AndroidOutsidePlay,
                _ => Distribution::AndroidUnknown,
            }
        })
    }
}

#[cfg(test)]
mod tests {
    use super::{Distribution::*, FeatureGate::*};

    #[test]
    fn release_policy_matrix() {
        for (source, ios, android) in [
            (IosStandardOrUnknown, false, true),
            (IosMarketplace, true, true),
            (GooglePlay, true, false),
            (AndroidOutsidePlay, true, true),
            (AndroidUnknown, true, false),
            (OtherPlatform, true, true),
        ] {
            assert!(Everywhere.allows(source));
            assert_eq!(OutsideAppStore.allows(source), ios);
            assert_eq!(OutsideGooglePlay.allows(source), android);
            assert_eq!(IndependentDistribution.allows(source), ios && android);
        }
    }
}
