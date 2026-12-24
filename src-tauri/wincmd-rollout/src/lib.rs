// SPDX-License-Identifier: AGPL-3.0-or-later
//! The shared contract for the WinCommander 3.7.0 Active Directory rollout.
//!
//! Frozen by Lane 0. Every lane builds against these names; a lane that needs a
//! change asks the owner of this crate (Lane 0 / the integrator), it does not
//! edit it in passing. Prose version: `wincommander-pro/docs/rollout/INTERFACES.md`.

pub mod admin;
pub mod enrol;
pub mod licence;
pub mod policy;
pub mod provision;
pub mod status;

pub use admin::*;
pub use enrol::*;
pub use licence::*;
pub use policy::*;
pub use provision::*;
pub use status::*;

/// Folder under `%ProgramData%` that holds every rollout file below.
/// Created by SYSTEM/Administrators only; ordinary users may read `status`
/// files but never write anything here.
pub const ROLLOUT_DIR: &str = "WinCommander\\rollout";
