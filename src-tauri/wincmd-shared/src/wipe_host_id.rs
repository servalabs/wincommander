// SPDX-License-Identifier: AGPL-3.0-or-later
//! Host-derived device identifier for the USB wipe token.
//!
//! A wipe token names the machine it may wipe. That name must come from the
//! machine itself, not from a value the USB (or a settings file) supplies, so a
//! token cannot be pointed at another host by editing a file. This module turns
//! the firmware's system UUID (SMBIOS type 1) into the identifier carried in the
//! token. It is pure: bytes or text in, identifier out. Reading the firmware
//! table from the operating system is left to the caller.
//!
//! # Derivation
//!
//! ```text
//! device_id = "wch1-" || lowercase_hex(SHA-256(DOMAIN || canonical_uuid_text))
//! DOMAIN    = b"wincommander/wipe-host-id/v1" || 0x00
//! canonical_uuid_text = 36 lowercase characters, 8-4-4-4-12, as printed by the
//!                       operating system (e.g. `/sys/class/dmi/id/product_uuid`)
//! ```
//!
//! A shell verifier reproduces it with:
//!
//! ```sh
//! { printf 'wincommander/wipe-host-id/v1\0'; printf '%s' "$uuid"; } | sha256sum
//! ```
//!
//! # Byte order
//!
//! From SMBIOS 2.6 the first three UUID fields are stored little-endian; the
//! text form is the byte-swapped one. Earlier versions store the bytes as
//! printed. [`HostDeviceId::from_smbios_uuid_bytes`] applies the rule by
//! version.
//!
//! Placeholder values (all zero, all one byte, and a few well-known duplicated
//! vendor defaults) are refused, since they do not identify a machine.

use sha2::{Digest, Sha256};

/// Prefix of every derived identifier; also its version.
const ID_PREFIX: &str = "wch1-";
/// Domain separation for the hash (the trailing NUL is part of it).
const DOMAIN: &[u8] = b"wincommander/wipe-host-id/v1\0";
/// Vendor defaults that many unrelated machines share.
const KNOWN_PLACEHOLDERS: [&str; 2] = [
    "03000200-0400-0500-0006-000700080009",
    "00020003-0004-0005-0006-000700080009",
];
/// Upper bound on structures walked in a firmware table.
const MAX_STRUCTURES: usize = 4096;

/// Why a host identifier could not be derived.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HostIdError {
    /// The input is not a UUID, or the firmware table is cut off or inconsistent.
    Malformed,
    /// The firmware reports a value shared by many machines.
    Placeholder,
    /// The firmware table has no system UUID.
    NotFound,
}

impl std::fmt::Display for HostIdError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            HostIdError::Malformed => "firmware identifier is malformed",
            HostIdError::Placeholder => "firmware identifier is a shared placeholder value",
            HostIdError::NotFound => "firmware reports no system identifier",
        })
    }
}

impl std::error::Error for HostIdError {}

/// The identifier a wipe token must name. It can only be built from firmware
/// data, so callers cannot substitute a free-form string.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HostDeviceId(String);

impl HostDeviceId {
    /// Derive from the textual system UUID (surrounding whitespace and one pair
    /// of braces are ignored; case is ignored).
    pub fn from_smbios_uuid_text(text: &str) -> Result<Self, HostIdError> {
        let trimmed = text.trim_matches(|c: char| c.is_ascii_whitespace());
        let inner = match (trimmed.strip_prefix('{'), trimmed.ends_with('}')) {
            (Some(rest), true) => rest.strip_suffix('}').unwrap_or(rest),
            (Some(_), false) => return Err(HostIdError::Malformed),
            (None, true) => return Err(HostIdError::Malformed),
            (None, false) => trimmed,
        };
        let canonical = canonical_uuid_text(inner)?;
        let bytes = uuid_text_to_bytes(&canonical);
        let first = bytes[0];
        if bytes.iter().all(|b| *b == first) || KNOWN_PLACEHOLDERS.contains(&canonical.as_str()) {
            return Err(HostIdError::Placeholder);
        }
        let mut hasher = Sha256::new();
        hasher.update(DOMAIN);
        hasher.update(canonical.as_bytes());
        let digest = hasher.finalize();
        let mut id = String::with_capacity(ID_PREFIX.len() + 64);
        id.push_str(ID_PREFIX);
        for byte in digest {
            id.push_str(&format!("{byte:02x}"));
        }
        Ok(Self(id))
    }

    /// Derive from the 16 firmware bytes and the SMBIOS version that stored them.
    pub fn from_smbios_uuid_bytes(
        raw: &[u8; 16],
        smbios_major: u8,
        smbios_minor: u8,
    ) -> Result<Self, HostIdError> {
        let mut b = *raw;
        if (smbios_major, smbios_minor) >= (2, 6) {
            b[0..4].reverse();
            b[4..6].reverse();
            b[6..8].reverse();
        }
        let hex: Vec<String> = b.iter().map(|x| format!("{x:02x}")).collect();
        let text = format!(
            "{}-{}-{}-{}-{}",
            hex[0..4].concat(),
            hex[4..6].concat(),
            hex[6..8].concat(),
            hex[8..10].concat(),
            hex[10..16].concat()
        );
        Self::from_smbios_uuid_text(&text)
    }

    /// Derive from a raw firmware table as returned by the operating system:
    /// an 8-byte header (calling method, major, minor, revision, u32 length)
    /// followed by SMBIOS structures. The first system-information structure
    /// (type 1) supplies the UUID. Every length is checked against the buffer.
    pub fn from_smbios_table(raw: &[u8]) -> Result<Self, HostIdError> {
        if raw.len() < 8 {
            return Err(HostIdError::Malformed);
        }
        let (major, minor) = (raw[1], raw[2]);
        let declared = u32::from_le_bytes([raw[4], raw[5], raw[6], raw[7]]) as usize;
        let data = &raw[8..];
        let limit = declared.min(data.len());
        let mut pos = 0usize;
        for _ in 0..MAX_STRUCTURES {
            if pos + 4 > limit {
                return Err(HostIdError::NotFound);
            }
            let kind = data[pos];
            let formatted = data[pos + 1] as usize;
            if formatted < 4 || pos + formatted > limit {
                return Err(HostIdError::Malformed);
            }
            if kind == 127 {
                return Err(HostIdError::NotFound);
            }
            if kind == 1 {
                if formatted < 0x19 {
                    return Err(HostIdError::NotFound);
                }
                let mut uuid = [0u8; 16];
                uuid.copy_from_slice(&data[pos + 8..pos + 24]);
                return Self::from_smbios_uuid_bytes(&uuid, major, minor);
            }
            // The string area ends at the first pair of NUL bytes.
            let mut cursor = pos + formatted;
            loop {
                if cursor + 2 > limit {
                    return Err(HostIdError::Malformed);
                }
                if data[cursor] == 0 && data[cursor + 1] == 0 {
                    pos = cursor + 2;
                    break;
                }
                cursor += 1;
            }
        }
        Err(HostIdError::Malformed)
    }

    /// The identifier carried in the token.
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// Lowercase the text and require the 8-4-4-4-12 hexadecimal shape.
fn canonical_uuid_text(text: &str) -> Result<String, HostIdError> {
    let bytes = text.as_bytes();
    if bytes.len() != 36 {
        return Err(HostIdError::Malformed);
    }
    for (i, b) in bytes.iter().enumerate() {
        let ok = if matches!(i, 8 | 13 | 18 | 23) {
            *b == b'-'
        } else {
            b.is_ascii_hexdigit()
        };
        if !ok {
            return Err(HostIdError::Malformed);
        }
    }
    Ok(text.to_ascii_lowercase())
}

/// Bytes of a canonical (already validated) UUID text, in printed order.
fn uuid_text_to_bytes(canonical: &str) -> [u8; 16] {
    let hex: Vec<u8> = canonical
        .bytes()
        .filter(|b| *b != b'-')
        .map(|b| (b as char).to_digit(16).unwrap_or(0) as u8)
        .collect();
    let mut out = [0u8; 16];
    for (i, byte) in out.iter_mut().enumerate() {
        *byte = (hex[2 * i] << 4) | hex[2 * i + 1];
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const UUID_TEXT: &str = "33221100-5544-7766-8899-aabbccddeeff";
    // SHA-256 over b"wincommander/wipe-host-id/v1" || 0x00 || UUID_TEXT,
    // computed with an independent tool.
    const UUID_DERIVED_HEX: &str =
        "ca68c9f511583625b6979a8e6fc16c63ce5fd30b8bfe5ed2236019768fc1dcf8";

    fn raw_bytes() -> [u8; 16] {
        // Field layout as stored in the firmware table.
        [
            0x00, 0x11, 0x22, 0x33, 0x44, 0x55, 0x66, 0x77, 0x88, 0x99, 0xaa, 0xbb, 0xcc, 0xdd,
            0xee, 0xff,
        ]
    }

    #[test]
    fn derived_id_is_a_domain_separated_hash_not_the_raw_value() {
        let id = HostDeviceId::from_smbios_uuid_text(UUID_TEXT).unwrap();
        assert_eq!(id.as_str(), format!("wch1-{UUID_DERIVED_HEX}"));
        assert!(!id.as_str().contains("33221100"));
    }

    #[test]
    fn text_forms_normalize_to_the_same_id() {
        let a = HostDeviceId::from_smbios_uuid_text(UUID_TEXT).unwrap();
        let b = HostDeviceId::from_smbios_uuid_text(&UUID_TEXT.to_uppercase()).unwrap();
        let c = HostDeviceId::from_smbios_uuid_text(&format!(" {{{UUID_TEXT}}}\r\n")).unwrap();
        assert_eq!(a, b);
        assert_eq!(a, c);
    }

    #[test]
    fn malformed_text_is_refused() {
        for bad in [
            "",
            "33221100554477668899aabbccddeeff",
            "33221100-5544-7766-8899-aabbccddeef",
            "33221100-5544-7766-8899-aabbccddeeff0",
            "3322110g-5544-7766-8899-aabbccddeeff",
            "33221100_5544_7766_8899_aabbccddeeff",
            "{33221100-5544-7766-8899-aabbccddeeff",
            "{{33221100-5544-7766-8899-aabbccddeeff}}",
            "33221100-5544-7766-8899-aabbccddeeff;x",
        ] {
            assert_eq!(
                HostDeviceId::from_smbios_uuid_text(bad),
                Err(HostIdError::Malformed),
                "{bad:?}"
            );
        }
    }

    #[test]
    fn placeholder_values_are_refused() {
        for bad in [
            "00000000-0000-0000-0000-000000000000",
            "ffffffff-ffff-ffff-ffff-ffffffffffff",
            "03000200-0400-0500-0006-000700080009",
            "11111111-1111-1111-1111-111111111111",
        ] {
            assert_eq!(
                HostDeviceId::from_smbios_uuid_text(bad),
                Err(HostIdError::Placeholder),
                "{bad}"
            );
        }
    }

    #[test]
    fn firmware_bytes_follow_the_smbios_version_byte_order() {
        // 2.6 and later store the first three fields little-endian.
        let modern = HostDeviceId::from_smbios_uuid_bytes(&raw_bytes(), 3, 4).unwrap();
        assert_eq!(
            modern,
            HostDeviceId::from_smbios_uuid_text(UUID_TEXT).unwrap()
        );
        let boundary = HostDeviceId::from_smbios_uuid_bytes(&raw_bytes(), 2, 6).unwrap();
        assert_eq!(boundary, modern);
        // Before 2.6 the bytes are printed in order.
        let old = HostDeviceId::from_smbios_uuid_bytes(&raw_bytes(), 2, 5).unwrap();
        assert_eq!(
            old,
            HostDeviceId::from_smbios_uuid_text("00112233-4455-6677-8899-aabbccddeeff").unwrap()
        );
        assert_ne!(old, modern);
    }

    #[test]
    fn firmware_placeholder_bytes_are_refused() {
        assert_eq!(
            HostDeviceId::from_smbios_uuid_bytes(&[0; 16], 3, 4),
            Err(HostIdError::Placeholder)
        );
        assert_eq!(
            HostDeviceId::from_smbios_uuid_bytes(&[0xff; 16], 3, 4),
            Err(HostIdError::Placeholder)
        );
    }

    /// One raw firmware table in the shape returned by the OS: an 8-byte
    /// header (method, major, minor, revision, u32 length) then structures.
    fn raw_table(major: u8, minor: u8, structures: &[u8]) -> Vec<u8> {
        let mut out = vec![0, major, minor, 0];
        out.extend_from_slice(&(structures.len() as u32).to_le_bytes());
        out.extend_from_slice(structures);
        out
    }

    fn structure(kind: u8, formatted_len: u8, handle: u16, body: &[u8], strings: &[u8]) -> Vec<u8> {
        let mut s = vec![kind, formatted_len];
        s.extend_from_slice(&handle.to_le_bytes());
        let mut formatted = body.to_vec();
        formatted.resize(formatted_len as usize - 4, 0);
        s.extend_from_slice(&formatted);
        s.extend_from_slice(strings);
        s
    }

    fn system_structure(uuid: &[u8; 16]) -> Vec<u8> {
        let mut body = vec![1, 2, 3, 4]; // manufacturer, product, version, serial
        body.extend_from_slice(uuid);
        structure(1, 0x1b, 1, &body, b"A\0B\0\0")
    }

    #[test]
    fn table_parser_finds_the_system_uuid_after_other_structures() {
        let mut structures = structure(0, 0x18, 0, &[1, 2], b"Vendor\0Ver\0\0");
        structures.extend(system_structure(&raw_bytes()));
        structures.extend(structure(127, 4, 9, &[], b"\0\0"));
        let table = raw_table(3, 4, &structures);
        let id = HostDeviceId::from_smbios_table(&table).unwrap();
        assert_eq!(id, HostDeviceId::from_smbios_uuid_text(UUID_TEXT).unwrap());
    }

    #[test]
    fn table_parser_refuses_missing_short_or_hostile_tables() {
        assert!(HostDeviceId::from_smbios_table(&[]).is_err());
        assert!(HostDeviceId::from_smbios_table(&[0; 7]).is_err());
        // No system structure.
        let no_system = raw_table(3, 4, &structure(127, 4, 9, &[], b"\0\0"));
        assert_eq!(
            HostDeviceId::from_smbios_table(&no_system),
            Err(HostIdError::NotFound)
        );
        // Declared length larger than the buffer.
        let mut lying = raw_table(3, 4, &system_structure(&raw_bytes()));
        lying[4..8].copy_from_slice(&u32::MAX.to_le_bytes());
        assert!(HostDeviceId::from_smbios_table(&lying).is_ok());
        // A structure whose formatted length is shorter than its header.
        let tiny = raw_table(3, 4, &[1, 2, 0, 0, 0, 0]);
        assert!(HostDeviceId::from_smbios_table(&tiny).is_err());
        // Every truncation of a valid table is handled without a panic.
        let mut structures = system_structure(&raw_bytes());
        structures.extend(structure(127, 4, 9, &[], b"\0\0"));
        let full = raw_table(3, 4, &structures);
        for cut in 0..full.len() {
            let _ = HostDeviceId::from_smbios_table(&full[..cut]);
        }
    }

    #[test]
    fn table_parser_refuses_a_placeholder_system_uuid() {
        let table = raw_table(3, 4, &system_structure(&[0; 16]));
        assert_eq!(
            HostDeviceId::from_smbios_table(&table),
            Err(HostIdError::Placeholder)
        );
    }
}
