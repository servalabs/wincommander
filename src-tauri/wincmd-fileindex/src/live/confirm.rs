// SPDX-License-Identifier: AGPL-3.0-or-later
//! Check rows the journal pointed at against the disk, which is the truth.
use rayon::prelude::*;

use super::apply::Table;
use crate::disk::{Disk, Stat};

/// Paths to ask about, taken while the table is locked so the asking can happen outside it.
pub(crate) fn plan(table: &Table, rows: &[u32]) -> Vec<(u32, String)> {
    rows.iter()
        .filter(|&&row| !table.index.is_dead(row as usize))
        .filter_map(|&row| Some((row, table.index.path_checked(row as usize)?)))
        .collect()
}

pub(crate) fn ask(disk: &dyn Disk, plan: Vec<(u32, String)>) -> Vec<(u32, Stat)> {
    plan.into_par_iter()
        .map(|(row, path)| (row, disk.stat(&path)))
        .collect()
}

/// Found: take the disk's size, date and attributes. Not found: the name is gone.
/// Any other failure proves nothing, so the row stays exactly as it was.
pub(crate) fn settle(table: &mut Table, answers: &[(u32, Stat)]) {
    for (row, stat) in answers {
        match stat {
            Stat::Found(info) => {
                table
                    .index
                    .refresh_row(*row as usize, info.size, info.modified, info.attributes)
            }
            Stat::NotFound => table.index.kill(*row as usize),
            Stat::Failed => {}
        }
    }
}
