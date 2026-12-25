mod core;
mod primitives;
mod strings;

#[cfg(test)]
mod tests;

use crate::rbytes::Result;
use crate::rbytes::consts::{K_MAX_MAP_COUNT, kByteCountMask};
use crate::rbytes::error::Error;
use std::collections::HashMap;

#[derive(Default, Debug)]
pub(crate) struct Wbuff {
    pub(crate) p: Vec<u8>,
    pub(crate) c: usize,
}

impl Wbuff {
    #[inline]
    fn write_array_u8(&mut self, p0: &[u8]) -> Result<()> {
        self.p.extend_from_slice(p0);
        self.c += p0.len();
        Ok(())
    }

    fn write_in_place(&mut self, p0: &[u8], pos: usize) -> Result<()> {
        assert!(pos + p0.len() <= self.p.len());
        self.p[pos..pos + p0.len()].copy_from_slice(p0);
        Ok(())
    }
}

/// Typed key for object reference tracking, separating the two distinct
/// numeric key domains so they can never collide silently:
/// - [`RefKey::Ptr`]: raw memory addresses of objects on the heap
///   (`std::ptr::addr_of!(..) as usize`), used by tree/branch/IO writing.
/// - [`RefKey::Id`]: synthetic atomic IDs from `rdict::streamers::db::ID`
///   (`AtomicUsize`), used when serializing streamers.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum RefKey {
    Ptr(usize),
    Id(usize),
}

#[derive(Debug)]
pub struct WBuffer {
    pub(crate) w: Wbuff,
    pub(crate) offset: u32,
    refs_p: HashMap<RefKey, i64>, // refs: HashMap<i64, crate::rbytes::rbuffer::RBufferRefsItem>,
    refs_s: HashMap<String, i64>, // refs: HashMap<i64, crate::rbytes::rbuffer::RBufferRefsItem>,
}

/// Encode a byte count the ROOT 6.32.24 way: `(cnt as u32) | kByteCountMask`,
/// refusing any count ROOT itself would refuse.
///
/// ROOT 6.32.24's `TBufferFile::SetByteCount` (`io/io/src/TBufferFile.cxx`)
/// writes `cnt | kByteCountMask` but raises an error when
/// `cnt >= kMaxMapCount` (`0x3FFFFFFE`, TBufferFile.cxx:53 and :352), because
/// the 30-bit count field would otherwise overflow into the `kByteCountMask`
/// bit and silently corrupt the header. This pure helper makes that rejection
/// explicit so no oversized record can ever be written.
pub(crate) fn encode_byte_count(cnt: usize) -> Result<u32> {
    if cnt >= K_MAX_MAP_COUNT {
        return Err(Error::Format(format!(
            "encode_byte_count: byte count {cnt} >= K_MAX_MAP_COUNT {:?} (ROOT TBufferFile::SetByteCount kMaxMapCount bound)",
            K_MAX_MAP_COUNT
        )));
    }
    Ok((cnt as u32) | kByteCountMask as u32)
}

impl WBuffer {
    pub fn new(offset: u32) -> Self {
        WBuffer {
            w: Wbuff::default(),
            offset,
            refs_p: HashMap::new(),
            refs_s: HashMap::new(),
        }
    }

    pub fn with_size(offset: u32, size: usize) -> Self {
        let mut w = WBuffer {
            w: Wbuff {
                p: Vec::with_capacity(size),
                c: 0,
            },
            offset,
            refs_p: HashMap::new(),
            refs_s: HashMap::new(),
        };
        w.w.p.resize(size, 0);
        w
    }

    pub fn buffer(self) -> Vec<u8> {
        self.w.p
    }
    pub(crate) fn p(&self) -> &Vec<u8> {
        &self.w.p
    }

    #[inline]
    pub fn pos(&self) -> i64 {
        self.w.c as i64 + self.offset as i64
    }
}
