// SPDX-License-Identifier: AGPL-3.0-or-later
//! Query language, matching and ranking for the name table.
mod dates;
mod exec;
mod limits;
mod parse;
mod score;

pub use dates::Clock;
pub use exec::{search, Found, Hit};
pub use parse::{parse, Kind, Order, Query, Term, MAX_TERMS};

#[cfg(test)]
mod live_table_tests;
