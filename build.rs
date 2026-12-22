// Copyright © The Daybrite Project
// SPDX-License-Identifier: GPL-2.0-or-later

//! Generated files:
//!
//! - `day_locales.rs`: the group's private Fluent catalog (`resource/locales/<lang>/app.ftl`),
//!   which `day_localization_ui::locales!()` turns into `res::str::<key>()`.
//! - `day_vectors.rs`: package-qualified vector names for the settings icons.
//! - `day_resources.rs`: a constant per file under `resource/assets/day-piece-appfair/`, the
//!   App Fair mark and the bundled copy of the feed with one thumbnail per app.
//!   `scripts/snapshot.py` refreshes the feed copy. `day build` stages the directory into the
//!   app's bundle under this crate's name (Cargo.toml, `[package.metadata.day.piece].assets`),
//!   so the constants' values are the names the files have there.

use std::path::PathBuf;

fn main() {
    day_build::generate_piece_vectors().expect("generate vector accessors");
    day_build::generate_locales().expect("day-build: private locales");
    resources().expect("day-build: resource constants");
}

/// The asset constants alone. The strings stay with the private catalog above: a `res::str`
/// generated here would read the host app's catalog.
fn resources() -> Result<(), String> {
    let root = PathBuf::from(env("CARGO_MANIFEST_DIR")?);
    let mut plan = day_build::plan_resources(&root)?;
    plan.strings.clear();
    plan.vectors.clear();
    plan.locales.clear();
    println!("cargo:rerun-if-changed=resource/assets");
    println!("cargo:rerun-if-changed=resource/assets/day-piece-appfair");
    println!("cargo:rerun-if-changed=resource/assets/day-piece-appfair/icons");
    std::fs::write(
        PathBuf::from(env("OUT_DIR")?).join("day_resources.rs"),
        day_build::render(&plan),
    )
    .map_err(|e| format!("writing day_resources.rs: {e}"))
}

fn env(name: &str) -> Result<String, String> {
    std::env::var(name).map_err(|_| format!("{name} is not set"))
}
