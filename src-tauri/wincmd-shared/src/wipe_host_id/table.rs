// SPDX-License-Identifier: AGPL-3.0-or-later
//! Firmware (SMBIOS) table parser for [`HostDeviceId`]: finds the system UUID
//! in the raw table and derives the identifier from it. Pure: bytes in.

use super::{HostDeviceId, HostIdError};

/// Upper bound on structures walked in a firmware table.
const MAX_STRUCTURES: usize = 4096;

impl HostDeviceId {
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
}

#[cfg(test)]
mod tests {
    use super::*;

    const UUID_TEXT: &str = "33221100-5544-7766-8899-aabbccddeeff";

    fn raw_bytes() -> [u8; 16] {
        // Field layout as stored in the firmware table.
        [
            0x00, 0x11, 0x22, 0x33, 0x44, 0x55, 0x66, 0x77, 0x88, 0x99, 0xaa, 0xbb, 0xcc, 0xdd,
            0xee, 0xff,
        ]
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
