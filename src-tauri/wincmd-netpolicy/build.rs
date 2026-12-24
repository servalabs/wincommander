// SPDX-License-Identifier: AGPL-3.0-or-later
//! Copies only the blocklist DATA out of the Network panel's `blocklists-data.ps1` into OUT_DIR.
//!
//! The service needs the host names, not the PowerShell around them. Embedding the whole script put
//! protected backend plaintext into the release binary (`tools/check-backend-leakage.ps1` rejects that),
//! so the build keeps just the `'name' = @'` ... `'@` here-strings and their host lines.

use std::{env, fs, path::PathBuf};

fn main() {
    let manifest = PathBuf::from(env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR"));
    let source = manifest.join("../commander-free/scripts/modules/network/blocklists-data.ps1");
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed={}", source.display());
    let text = fs::read_to_string(&source).unwrap_or_else(|e| panic!("cannot read {}: {e}", source.display()));

    let mut out = String::new();
    let mut inside = false;
    for raw in text.lines() {
        let line = raw.trim();
        if !inside {
            // A list opens with `'name' = @'` on its own line.
            let opens = line
                .strip_prefix('\'')
                .and_then(|rest| rest.split_once('\''))
                .is_some_and(|(_, tail)| {
                    let tail = tail.trim_start();
                    tail.starts_with('=') && tail[1..].trim() == "@'"
                });
            if opens {
                inside = true;
                out.push_str(line);
                out.push('\n');
            }
        } else {
            out.push_str(line);
            out.push('\n');
            if line == "'@" {
                inside = false;
            }
        }
    }
    assert!(!out.is_empty(), "no blocklist here-strings found in {}", source.display());
    let dest = PathBuf::from(env::var("OUT_DIR").expect("OUT_DIR")).join("blocklists-data.txt");
    fs::write(&dest, out).unwrap_or_else(|e| panic!("cannot write {}: {e}", dest.display()));
}
