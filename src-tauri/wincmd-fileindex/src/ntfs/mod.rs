// SPDX-License-Identifier: AGPL-3.0-or-later
//! Read every file record of an NTFS volume in one sequential pass.
pub mod journal;
pub mod record;
#[cfg(windows)]
mod volume;

pub use record::{Batch, RecordMeta, RecordName};

/// Everything one volume scan produced.
#[derive(Debug, Default)]
pub struct Scan {
    pub batches: Vec<Batch>,
    /// Number of record slots in the file table, used or not.
    pub record_slots: u64,
}

#[cfg(windows)]
mod scan {
    use super::record::{parse_record, Batch};
    use super::volume::{geometry, open_volume, read_at, table_extents, Geometry};
    use super::Scan;
    use rayon::prelude::*;
    use std::io;
    use std::sync::mpsc;

    const PIECE_BYTES: u64 = 8 * 1024 * 1024;
    /// Pieces read but not yet parsed; bounds memory to a few buffers.
    const READ_AHEAD: usize = 4;

    struct Piece {
        order: usize,
        disk_offset: u64,
        bytes: usize,
        first_record: u64,
    }

    fn plan(drive: char, geometry: Geometry) -> io::Result<Vec<Piece>> {
        let mut pieces = Vec::new();
        let mut table_offset = 0u64;
        for extent in table_extents(drive)? {
            let mut disk_offset = extent.first_cluster * geometry.bytes_per_cluster;
            let mut left = extent.clusters * geometry.bytes_per_cluster;
            while left > 0 && table_offset < geometry.table_bytes {
                let bytes = left
                    .min(PIECE_BYTES)
                    .min(geometry.table_bytes - table_offset);
                pieces.push(Piece {
                    order: pieces.len(),
                    disk_offset,
                    bytes: bytes as usize,
                    first_record: table_offset / geometry.record_size as u64,
                });
                disk_offset += bytes;
                table_offset += bytes;
                left -= bytes;
            }
        }
        Ok(pieces)
    }

    /// Needs a token that may open the volume for reading (administrator or SYSTEM).
    pub fn scan_volume(drive: char) -> io::Result<Scan> {
        let volume = open_volume(drive)?;
        let geometry = geometry(&volume)?;
        let pieces = plan(drive, geometry)?;
        let cluster = geometry.bytes_per_cluster as usize;

        // One thread reads the disk in order while the others parse. Measured on
        // NVMe: 16 concurrent readers were six times slower than one.
        let (filled, to_parse) = mpsc::sync_channel::<io::Result<(&Piece, Vec<u8>)>>(READ_AHEAD);
        let (emptied, to_refill) = mpsc::channel::<Vec<u8>>();
        let (pieces, volume) = (&pieces, &volume);
        let mut parsed = std::thread::scope(|scope| {
            scope.spawn(move || {
                for piece in pieces {
                    let mut buffer = to_refill.try_recv().unwrap_or_default();
                    // Volume reads must cover whole clusters; only whole records are parsed.
                    buffer.resize(piece.bytes.div_ceil(cluster) * cluster, 0);
                    let read = read_at(volume, piece.disk_offset, &mut buffer);
                    let failed = read.is_err();
                    if filled.send(read.map(|()| (piece, buffer))).is_err() || failed {
                        break;
                    }
                }
                drop(filled);
            });
            to_parse
                .into_iter()
                .par_bridge()
                .map(|read| {
                    let (piece, mut buffer) = read?;
                    let mut batch = Batch::default();
                    let records = buffer[..piece.bytes].chunks_exact_mut(geometry.record_size);
                    for (index, record) in records.enumerate() {
                        parse_record(record, piece.first_record + index as u64, &mut batch);
                    }
                    let _ = emptied.send(buffer);
                    Ok((piece.order, batch))
                })
                .collect::<io::Result<Vec<(usize, Batch)>>>()
        })?;
        // Parsing finishes out of order; the table build must not depend on timing.
        parsed.sort_unstable_by_key(|(order, _)| *order);
        Ok(Scan {
            batches: parsed.into_iter().map(|(_, batch)| batch).collect(),
            record_slots: geometry.table_bytes / geometry.record_size as u64,
        })
    }
}

#[cfg(windows)]
pub use scan::scan_volume;
