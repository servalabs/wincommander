// SPDX-License-Identifier: AGPL-3.0-or-later
// Reads the licence key file. The key is held in a zeroizing string and is never logged.

use super::ports::KeyFile;

pub const MAX_FILE_BYTES: usize = 4096;
const MAX_KEY_CHARS: usize = 256;

pub fn parse_key_bytes(bytes: &[u8]) -> KeyFile {
    if bytes.len() > MAX_FILE_BYTES {
        return KeyFile::Unusable;
    }
    let Ok(text) = std::str::from_utf8(bytes) else { return KeyFile::Unusable };
    let key = text.trim_start_matches('\u{feff}').trim();
    if key.is_empty() || key.chars().count() > MAX_KEY_CHARS || key.chars().any(char::is_control) {
        return KeyFile::Unusable;
    }
    KeyFile::Key(zeroize::Zeroizing::new(key.to_string()))
}

pub fn read_key_file(path: &std::path::Path) -> KeyFile {
    match std::fs::read(path) {
        Ok(bytes) => parse_key_bytes(&bytes),
        Err(_) => KeyFile::Missing,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(bytes: &[u8]) -> Option<String> {
        match parse_key_bytes(bytes) {
            KeyFile::Key(k) => Some(k.to_string()),
            _ => None,
        }
    }

    #[test]
    fn trailing_newline_and_bom_are_stripped() {
        assert_eq!(key(b"WC-ABCD-1234\r\n").as_deref(), Some("WC-ABCD-1234"));
        assert_eq!(key("\u{feff}WC-ABCD".as_bytes()).as_deref(), Some("WC-ABCD"));
    }

    #[test]
    fn empty_multiline_binary_and_huge_files_are_unusable() {
        for bytes in [&b""[..], b"  \r\n", b"line one\nline two", b"\xff\xfe\x00\x01", &[b'a'; 5000][..]] {
            assert!(matches!(parse_key_bytes(bytes), KeyFile::Unusable));
        }
        assert!(matches!(parse_key_bytes("k".repeat(257).as_bytes()), KeyFile::Unusable));
    }

    #[test]
    fn a_missing_file_is_missing_not_unusable() {
        assert!(matches!(read_key_file(std::path::Path::new("Z:\\no\\such\\license.key")), KeyFile::Missing));
    }
}
