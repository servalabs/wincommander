// SPDX-License-Identifier: AGPL-3.0-or-later
//! Turn what a person typed into words to find and limits to apply.
use super::dates::{range_for, Clock};

pub const MAX_TERMS: usize = 8;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Term {
    /// Lower-cased text that must appear somewhere in a name.
    Text(String),
    /// Lower-cased `*`/`?` pattern that must match a whole name.
    Pattern(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Kind {
    #[default]
    Any,
    Files,
    Folders,
}

/// Which matches survive when there are more than the caller asked for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Order {
    #[default]
    Relevance,
    ModifiedDesc,
    SizeDesc,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Query {
    pub terms: Vec<Term>,
    pub kind: Kind,
    /// Lower-cased, without the dot. Empty means any.
    pub extensions: Vec<String>,
    pub min_size: Option<u64>,
    pub max_size: Option<u64>,
    /// Seconds since 1970, inclusive start and exclusive end.
    pub modified_from: Option<u32>,
    pub modified_before: Option<u32>,
    /// Folder the results must be inside.
    pub scope: Option<String>,
    pub order: Order,
    /// Absolute folder paths whose contents (and the folders themselves) never match,
    /// whatever `scope` says. Set by the caller, never parsed from text.
    pub excluded_folders: Vec<String>,
}

impl Query {
    pub fn has_limits(&self) -> bool {
        self.kind != Kind::Any
            || !self.extensions.is_empty()
            || self.min_size.is_some()
            || self.max_size.is_some()
            || self.modified_from.is_some()
            || self.modified_before.is_some()
            || self.scope.is_some()
    }
}

struct Token {
    text: String,
    /// A fully quoted token is literal text: no `ext:` meaning, no wildcards.
    is_literal: bool,
}

fn tokenize(input: &str) -> Vec<Token> {
    let mut tokens = Vec::new();
    let mut text = String::new();
    let (mut in_quotes, mut started_quoted, mut has_content) = (false, false, false);
    for character in input.chars() {
        match character {
            '"' => {
                if !has_content {
                    started_quoted = true;
                }
                in_quotes = !in_quotes;
                has_content = true;
            }
            c if c.is_whitespace() && !in_quotes => {
                if !text.is_empty() {
                    tokens.push(Token {
                        text: std::mem::take(&mut text),
                        is_literal: started_quoted,
                    });
                }
                (started_quoted, has_content) = (false, false);
            }
            c => {
                text.push(c);
                has_content = true;
            }
        }
    }
    if !text.is_empty() {
        tokens.push(Token {
            text,
            is_literal: started_quoted,
        });
    }
    tokens
}

fn parse_bytes(text: &str) -> Result<u64, String> {
    let lower = text.trim().to_ascii_lowercase();
    let digits_end = lower
        .find(|c: char| !c.is_ascii_digit() && c != '.')
        .unwrap_or(lower.len());
    let number: f64 = lower[..digits_end]
        .parse()
        .map_err(|_| format!("Size '{text}' is not a number."))?;
    let unit = match &lower[digits_end..] {
        "" | "b" => 1u64,
        "k" | "kb" => 1 << 10,
        "m" | "mb" => 1 << 20,
        "g" | "gb" => 1 << 30,
        "t" | "tb" => 1 << 40,
        other => {
            return Err(format!(
                "Size unit '{other}' is not known. Use kb, mb or gb."
            ))
        }
    };
    Ok((number * unit as f64) as u64)
}

fn apply_size(query: &mut Query, value: &str) -> Result<(), String> {
    if let Some((low, high)) = value.split_once("..") {
        query.min_size = Some(parse_bytes(low)?);
        query.max_size = Some(parse_bytes(high)?);
    } else if let Some(rest) = value.strip_prefix(">=") {
        query.min_size = Some(parse_bytes(rest)?);
    } else if let Some(rest) = value.strip_prefix("<=") {
        query.max_size = Some(parse_bytes(rest)?);
    } else if let Some(rest) = value.strip_prefix('>') {
        query.min_size = Some(parse_bytes(rest)?.saturating_add(1));
    } else if let Some(rest) = value.strip_prefix('<') {
        query.max_size = Some(parse_bytes(rest)?.saturating_sub(1));
    } else {
        let exact = parse_bytes(value)?;
        (query.min_size, query.max_size) = (Some(exact), Some(exact));
    }
    Ok(())
}

fn push_words(query: &mut Query, text: &str, is_literal: bool) {
    let lower = text.to_lowercase();
    if is_literal {
        query.terms.push(Term::Text(lower));
        return;
    }
    // A typed path fragment means "this name, under that folder".
    for word in lower.split(['\\', '/']).filter(|word| !word.is_empty()) {
        query.terms.push(if word.contains(['*', '?']) {
            Term::Pattern(word.to_owned())
        } else {
            Term::Text(word.to_owned())
        });
    }
}

pub fn parse(input: &str, clock: Clock) -> Result<Query, String> {
    let mut query = Query::default();
    for token in tokenize(input) {
        if token.is_literal {
            push_words(&mut query, &token.text, true);
            continue;
        }
        let (key, value) = match token.text.split_once(':') {
            Some((key, value)) => (key.to_ascii_lowercase(), value),
            None => (String::new(), token.text.as_str()),
        };
        match key.as_str() {
            "file" | "files" => {
                query.kind = Kind::Files;
                push_words(&mut query, value, false);
            }
            "folder" | "folders" => {
                query.kind = Kind::Folders;
                push_words(&mut query, value, false);
            }
            "ext" => query.extensions.extend(
                value
                    .split([';', ','])
                    .map(|extension| extension.trim_start_matches('.').to_lowercase())
                    .filter(|extension| !extension.is_empty()),
            ),
            "size" => apply_size(&mut query, value)?,
            "dm" => {
                let (from, before) = range_for(value, clock)
                    .ok_or_else(|| format!("Date '{value}' is not known. Use today, yesterday, thisweek, thismonth or thisyear."))?;
                (query.modified_from, query.modified_before) = (Some(from), before);
            }
            "in" => query.scope = Some(value.trim_end_matches(['\\', '/']).to_owned()),
            _ => push_words(&mut query, &token.text, false),
        }
    }
    if query.terms.len() > MAX_TERMS {
        return Err(format!("Too many words. Use {MAX_TERMS} or fewer."));
    }
    Ok(query)
}

#[cfg(test)]
#[path = "parse_tests.rs"]
mod tests;
