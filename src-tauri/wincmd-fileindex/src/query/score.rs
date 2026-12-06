// SPDX-License-Identifier: AGPL-3.0-or-later
//! Order matches so the file a person most likely means comes first.
use memchr::memmem;

const WHOLE_NAME: i32 = 100;
const NAME_START: i32 = 60;
const WORD_START: i32 = 40;
const INSIDE_WORD: i32 = 20;
const PATTERN: i32 = 30;
const FOLDER_ONLY: i32 = 8;
/// Sized so a folder's standing can outweigh one step of match quality but not two:
/// a personal file beats a system file with a slightly better name match, yet an
/// exact system file name still beats a personal file that only contains the word.
pub const PRIOR_WEIGHT: i32 = 12;
const DAY: u32 = 86_400;

/// Whole-name pattern match on bytes: `*` is any run, `?` is any one byte.
pub fn matches_pattern(pattern: &[u8], name: &[u8]) -> bool {
    let (mut p, mut n) = (0, 0);
    let mut retry: Option<(usize, usize)> = None;
    while n < name.len() {
        if p < pattern.len() && (pattern[p] == b'?' || pattern[p] == name[n]) {
            p += 1;
            n += 1;
        } else if p < pattern.len() && pattern[p] == b'*' {
            retry = Some((p, n));
            p += 1;
        } else if let Some((star, matched)) = retry {
            p = star + 1;
            n = matched + 1;
            retry = Some((star, matched + 1));
        } else {
            return false;
        }
    }
    pattern[p..].iter().all(|byte| *byte == b'*')
}

/// Longest stretch of plain text in a pattern; the scan looks for this first.
pub fn pattern_anchor(pattern: &str) -> &str {
    pattern
        .split(['*', '?'])
        .max_by_key(|piece| piece.len())
        .unwrap_or("")
}

fn stem(name: &[u8]) -> &[u8] {
    match name.iter().rposition(|byte| *byte == b'.') {
        Some(dot) if dot > 0 => &name[..dot],
        _ => name,
    }
}

/// How well one word sits in a name: the whole name, its start, the start of
/// a word inside it, or the middle of a word.
pub fn text_quality(name: &[u8], word: &[u8]) -> i32 {
    if name == word || stem(name) == word {
        return WHOLE_NAME;
    }
    let mut best = 0;
    for at in memmem::find_iter(name, word) {
        let quality = if at == 0 {
            NAME_START
        } else if !name[at - 1].is_ascii_alphanumeric() && name[at - 1] < 0x80 {
            WORD_START
        } else {
            INSIDE_WORD
        };
        best = best.max(quality);
        if best >= NAME_START {
            break;
        }
    }
    best
}

pub fn recency(modified: u32, now: u32) -> i32 {
    match now.saturating_sub(modified) / DAY {
        _ if modified == 0 => 0,
        0 => 60,
        1..=6 => 45,
        7..=29 => 30,
        30..=364 => 15,
        _ => 0,
    }
}

/// What the scorer needs to know about one word of the query.
#[derive(Clone, Copy)]
pub struct WordMatch<'a> {
    pub text: &'a [u8],
    pub is_pattern: bool,
    /// False when only a parent folder's name matched this word.
    pub is_in_name: bool,
}

pub fn score<'a>(
    name: &[u8],
    words: impl Iterator<Item = WordMatch<'a>>,
    prior: i8,
    modified: u32,
    now: u32,
) -> i32 {
    let mut quality = 0;
    let mut covered = 0usize;
    let mut count = 0;
    for word in words {
        count += 1;
        quality += match (word.is_in_name, word.is_pattern) {
            (false, _) => FOLDER_ONLY,
            (true, true) => PATTERN,
            (true, false) => {
                covered += word.text.len();
                text_quality(name, word.text)
            }
        };
    }
    let words_count = count.max(1);
    let coverage = (covered * 100 / stem(name).len().max(1)).min(100) as i32;
    quality * 10 / words_count + coverage + prior as i32 * PRIOR_WEIGHT + recency(modified, now)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pattern_matches_whole_names_only() {
        assert!(matches_pattern(b"*.pdf", b"report.pdf"));
        assert!(!matches_pattern(b"*.pdf", b"report.pdf.bak"));
        assert!(matches_pattern(b"inv?ice*", b"invoice-2026.xlsx"));
        assert!(!matches_pattern(b"inv?ice", b"invoice-2026.xlsx"));
        assert!(matches_pattern(b"*a*b*", b"xxaxxbxx"));
        assert!(!matches_pattern(b"*a*b*", b"xxbxxaxx"));
        assert!(matches_pattern(b"*", b""));
        assert!(!matches_pattern(b"?", b""));
        assert!(matches_pattern(b"a**", b"a"));
    }

    #[test]
    fn anchor_is_the_longest_plain_piece() {
        assert_eq!(pattern_anchor("*.pdf"), ".pdf");
        assert_eq!(pattern_anchor("re*port?final"), "final");
        assert_eq!(pattern_anchor("*?*"), "");
    }

    #[test]
    fn whole_name_beats_start_beats_word_start_beats_middle() {
        let whole = text_quality(b"report.pdf", b"report");
        let start = text_quality(b"report-final.pdf", b"report");
        let word = text_quality(b"annual_report.pdf", b"report");
        let middle = text_quality(b"prereported.pdf", b"report");
        assert!(whole > start && start > word && word > middle && middle > 0);
        assert_eq!(text_quality(b"notes.txt", b"report"), 0);
    }

    #[test]
    fn a_later_word_start_is_preferred_over_an_earlier_mid_word_hit() {
        assert_eq!(text_quality(b"preport report.txt", b"report"), WORD_START);
    }

    #[test]
    fn name_match_outranks_a_match_only_in_a_parent_folder() {
        let in_name = [WordMatch {
            text: b"tax",
            is_pattern: false,
            is_in_name: true,
        }];
        let in_folder = [WordMatch {
            text: b"tax",
            is_pattern: false,
            is_in_name: false,
        }];
        assert!(
            score(b"tax.pdf", in_name.into_iter(), 0, 0, 0)
                > score(b"scan.pdf", in_folder.into_iter(), 0, 0, 0)
        );
    }

    #[test]
    fn personal_recent_file_outranks_the_same_name_in_a_system_folder() {
        let words = [WordMatch {
            text: b"notes",
            is_pattern: false,
            is_in_name: true,
        }];
        let now = 1_800_000_000;
        let personal = score(b"notes.txt", words.into_iter(), 20, now - 3600, now);
        let system = score(b"notes.txt", words.into_iter(), -40, now - 400 * DAY, now);
        assert!(personal > system);
    }

    #[test]
    fn recency_steps_down_with_age_and_ignores_missing_dates() {
        let now = 1_800_000_000;
        let ages = [0, 3, 20, 200, 800].map(|days| recency(now - days * DAY, now));
        assert!(ages.windows(2).all(|pair| pair[0] > pair[1]));
        assert_eq!(recency(0, now), 0);
    }
}
