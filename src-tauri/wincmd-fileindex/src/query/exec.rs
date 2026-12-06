// SPDX-License-Identifier: AGPL-3.0-or-later
//! Run a parsed query over one volume's name table.
use memchr::memmem::Finder;
use rayon::prelude::*;

use super::limits::Limits;
use super::parse::{Query, Term};
use super::score::{matches_pattern, pattern_anchor, recency, score, WordMatch, PRIOR_WEIGHT};
use crate::index::VolumeIndex;

/// Rows handed to one worker at a time.
const CHUNK_ROWS: usize = 1 << 16;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Hit {
    pub row: u32,
    pub score: i32,
    /// Breaks equal scores: shorter names first, or newer files for limit-only queries.
    pub tie: u32,
}

impl Hit {
    fn order(&self) -> (std::cmp::Reverse<i32>, std::cmp::Reverse<u32>, u32) {
        (
            std::cmp::Reverse(self.score),
            std::cmp::Reverse(self.tie),
            self.row,
        )
    }
}

#[derive(Debug, Default)]
pub struct Found {
    /// Every match, not just the ones returned.
    pub total: u64,
    pub hits: Vec<Hit>,
}

struct Word<'a> {
    text: &'a [u8],
    is_pattern: bool,
    bit: u8,
    finder: Finder<'a>,
}

struct Plan<'a> {
    index: &'a VolumeIndex,
    limits: Limits,
    words: Vec<Word<'a>>,
    /// Patterns with no plain text to scan for, e.g. `???`; checked row by row.
    loose_patterns: Vec<&'a [u8]>,
    all_bits: u8,
    text_bits: u8,
    limit: usize,
    now: u32,
}

/// Keep the best `limit` hits without sorting everything seen.
struct Best {
    hits: Vec<Hit>,
    total: u64,
    limit: usize,
}

impl Best {
    fn new(limit: usize) -> Self {
        Self {
            hits: Vec::new(),
            total: 0,
            limit,
        }
    }

    fn push(&mut self, hit: Hit) {
        self.total += 1;
        self.hits.push(hit);
        if self.hits.len() >= self.limit * 2 + 64 {
            self.trim();
        }
    }

    fn trim(&mut self) {
        if self.hits.len() > self.limit {
            self.hits.select_nth_unstable_by_key(self.limit, Hit::order);
            self.hits.truncate(self.limit);
        }
    }

    fn merge(mut self, other: Self) -> Self {
        self.total += other.total;
        self.hits.extend(other.hits);
        self.trim();
        self
    }
}

pub fn search(index: &VolumeIndex, query: &Query, limit: usize, now: u32) -> Found {
    let Some(limits) = Limits::new(index, query) else {
        return Found::default();
    };
    let mut plan = Plan {
        index,
        limits,
        words: Vec::new(),
        loose_patterns: Vec::new(),
        all_bits: 0,
        text_bits: 0,
        limit: limit.max(1),
        now,
    };
    for term in &query.terms {
        let (text, anchor, is_pattern) = match term {
            Term::Text(text) => (text.as_bytes(), text.as_bytes(), false),
            Term::Pattern(pattern) => {
                (pattern.as_bytes(), pattern_anchor(pattern).as_bytes(), true)
            }
        };
        if anchor.is_empty() {
            plan.loose_patterns.push(text);
            continue;
        }
        let bit = 1u8 << plan.words.len();
        plan.all_bits |= bit;
        if !is_pattern {
            plan.text_bits |= bit;
        }
        plan.words.push(Word {
            text,
            is_pattern,
            bit,
            finder: Finder::new(anchor),
        });
    }

    let best = if plan.words.is_empty() {
        if query.terms.is_empty() && !query.has_limits() {
            return Found::default();
        }
        plan.every_row()
    } else {
        plan.matching_rows()
    };
    let mut hits = best.hits;
    hits.sort_unstable_by_key(Hit::order);
    hits.truncate(limit);
    Found {
        total: best.total,
        hits,
    }
}

impl Plan<'_> {
    /// No words to look for: every row that passes the limits is a match.
    fn every_row(&self) -> Best {
        (0..self.index.len())
            .into_par_iter()
            .with_min_len(CHUNK_ROWS)
            .fold(
                || Best::new(self.limit),
                |mut best, row| {
                    let name = self.index.lower_name(row);
                    if row != 0
                        && self.limits.allow(self.index, row)
                        && self.loose_patterns.iter().all(|p| matches_pattern(p, name))
                    {
                        let modified = self.index.modified[row];
                        best.push(Hit {
                            row: row as u32,
                            score: self.index.prior[row] as i32 * PRIOR_WEIGHT
                                + recency(modified, self.now),
                            tie: modified,
                        });
                    }
                    best
                },
            )
            .reduce(|| Best::new(self.limit), Best::merge)
    }

    fn matching_rows(&self) -> Best {
        // Pass 1 notes, per row, which words its own name contains. Pass 2 needs
        // the finished notes of every folder, so the two cannot be fused.
        let mut seen = vec![0u8; self.index.len()];
        seen.par_chunks_mut(CHUNK_ROWS)
            .enumerate()
            .for_each(|(chunk, seen)| {
                for word in &self.words {
                    self.mark(word, chunk * CHUNK_ROWS, seen);
                }
            });
        seen.par_chunks(CHUNK_ROWS)
            .enumerate()
            .fold(
                || Best::new(self.limit),
                |mut best, (chunk, own)| {
                    for (offset, own) in own.iter().enumerate() {
                        if *own != 0 {
                            if let Some(hit) = self.judge(chunk * CHUNK_ROWS + offset, *own, &seen)
                            {
                                best.push(hit);
                            }
                        }
                    }
                    best
                },
            )
            .reduce(|| Best::new(self.limit), Best::merge)
    }

    fn mark(&self, word: &Word<'_>, first_row: usize, seen: &mut [u8]) {
        let ends = &self.index.lower_end[first_row..first_row + seen.len()];
        let start = self.index.lower_range(first_row).0;
        let haystack = &self.index.lower[start..ends[ends.len() - 1] as usize];
        let needle = word.finder.needle().len();
        let (mut row, mut from) = (0usize, 0usize);
        while let Some(found) = word.finder.find(&haystack[from..]) {
            let at = start + from + found;
            row += ends[row..].partition_point(|end| *end as usize <= at);
            let end = ends[row] as usize;
            // Names sit back to back, so a hit may straddle two of them.
            if at + needle <= end {
                seen[row] |= word.bit;
                from = end - start;
            } else {
                from = at - start + 1;
            }
        }
    }

    fn judge(&self, row: usize, own: u8, seen: &[u8]) -> Option<Hit> {
        if row == 0 {
            return None;
        }
        let index = self.index;
        let name = index.lower_name(row);
        for word in self.words.iter().filter(|word| word.is_pattern) {
            if own & word.bit == 0 || !matches_pattern(word.text, name) {
                return None;
            }
        }
        // Words missing from the name may be supplied by any folder above it,
        // so "invoices acme" finds acme.pdf inside Invoices.
        let mut missing = self.all_bits & !own;
        let mut at = row;
        while missing != 0 && at != 0 {
            at = index.parent[at] as usize;
            missing &= !(seen[at] & self.text_bits);
        }
        if missing != 0
            || !self.limits.allow(index, row)
            || !self
                .loose_patterns
                .iter()
                .all(|pattern| matches_pattern(pattern, name))
        {
            return None;
        }
        let words = self.words.iter().map(|word| WordMatch {
            text: word.text,
            is_pattern: word.is_pattern,
            is_in_name: own & word.bit != 0,
        });
        Some(Hit {
            row: row as u32,
            score: score(name, words, index.prior[row], index.modified[row], self.now),
            tie: u32::MAX - name.len() as u32,
        })
    }
}

#[cfg(test)]
#[path = "exec_tests.rs"]
mod tests;
