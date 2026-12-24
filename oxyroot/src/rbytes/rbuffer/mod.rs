mod headers;
mod objects;
mod primitives;
mod strings;

#[cfg(test)]
mod tests;

use crate::rbytes::Error;
use crate::rbytes::Result;
use crate::rbytes::StreamerInfoContext;
use crate::rtypes::factory::FactoryBuilderValue;
use std::cmp::min;
use std::collections::HashMap;
use std::io::Read;

#[derive(Default, Debug)]
pub(crate) struct Rbuff<'a> {
    pub(crate) p: &'a [u8],
    pub(crate) c: usize,
}

impl<'a> Rbuff<'a> {
    // fn extract_as_array_ref<const N: usize>(&mut self) -> Result<&'_ [u8; N]> {
    //     let buf: &[u8; N] = &self.p[self.c..(self.c + N)].try_into()?;
    //     self.c += N;
    //     Ok(buf)
    // }

    /// Returns an `Err(Error::Format)` instead of panicking when fewer
    /// than `n` bytes remain in the buffer (truncated/malformed input).
    fn check_extract_n(&self, n: usize) -> Result<()> {
        if self.c.checked_add(n).is_none_or(|end| end > self.p.len()) {
            return Err(Error::Format(format!(
                "rbuffer: unexpected end of buffer: requested {} bytes at offset {}, only {} available",
                n,
                self.c,
                self.p.len().saturating_sub(self.c)
            )));
        }
        Ok(())
    }

    fn extract_const_n<const N: usize>(&mut self) -> Result<&[u8]> {
        self.check_extract_n(N)?;
        let buf = &self.p[self.c..(self.c + N)];
        self.c += N;
        Ok(buf)
    }

    fn extract_as_array<const N: usize>(&mut self) -> Result<[u8; N]> {
        self.check_extract_n(N)?;
        let buf: [u8; N] = self.p[self.c..(self.c + N)].as_ref().try_into()?;
        self.c += N;
        Ok(buf)
    }

    fn extract_n(&mut self, n: usize) -> Result<&[u8]> {
        self.check_extract_n(n)?;
        let buf = &self.p[self.c..(self.c + n)];
        self.c += n;
        Ok(buf)
    }

    fn extract_until<F>(&mut self, n: usize, pred: F) -> Result<&'a [u8]>
    where
        F: FnMut(&u8) -> bool,
    {
        let m = min(self.c + n, self.p.len());
        let buf = &self.p[self.c..m];
        let mut iter = buf.split(pred);
        if let Some(buf) = iter.next() {
            self.c += buf.len() + 1;
            return Ok(buf);
        }
        Ok(buf)
    }

    // pub fn visible_buffer(&self) -> &'_ [u8] {
    //     &self.p[self.c..]
    // }
}

impl<'a> Read for Rbuff<'a> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        if self.c >= self.p.len() {
            return Ok(0);
        }

        buf.copy_from_slice(&self.p[self.c..self.c + buf.len()]);
        self.c += buf.len();
        Ok(buf.len())

        // fn copy_slice(dst: &mut [u8], src: &[u8]) -> usize {
        //     let mut c = 0;
        //     for (d, s) in dst.iter_mut().zip(src.iter()) {
        //         *d = *s;
        //         c += 1;
        //     }
        //     c
        // }
        //
        // let n = copy_slice(buf, &self.p[self.c..]);
        // self.c += n;
        // Ok(n)
    }
}

#[derive(Debug)]
pub(crate) enum RBufferRefsItem {
    Func(FactoryBuilderValue),
    SkippedClass(String),
    // Obj(&'a Box<dyn FactoryItem>),
}

/// Helper struct to parse data read in file
///
/// Provided by [crate::Branch::get_basket] as argument in lambda function.
#[derive(Default, Debug)]
pub struct RBuffer<'a> {
    pub(crate) r: Rbuff<'a>,
    pub(crate) offset: u32,
    // sictx: Option<&'a dyn StreamerInfoContext>,
    pub(crate) refs: Option<HashMap<i64, RBufferRefsItem>>,
    skip_header: Option<i32>,
}

impl<'a> RBuffer<'a> {
    #[inline]
    pub fn new(data: &[u8], offset: u32) -> RBuffer<'_> {
        RBuffer {
            r: Rbuff { p: data, c: 0 },
            offset,

            ..Default::default()
        }
    }

    pub(crate) fn with_info_context(self, _ctx: Option<&'a dyn StreamerInfoContext>) -> Self {
        // self.sictx = ctx;
        self
    }

    pub fn len(&self) -> i64 {
        self.r.p.len() as i64 - self.r.c as i64
    }

    pub fn is_empty(&self) -> bool {
        self.len() <= 0
    }

    #[inline]
    pub fn pos(&self) -> i64 {
        self.r.c as i64 + self.offset as i64
    }

    #[inline]
    pub fn set_pos(&mut self, pos: i64) {
        let pos = pos - self.offset as i64;
        assert!(pos >= 0);
        self.r.c = pos as usize;
    }

    pub fn skip(&mut self, s: i64) -> Result<()> {
        self.set_pos(self.pos() + s);
        Ok(())
    }

    pub fn rewind(&mut self, s: i64) -> Result<()> {
        self.set_pos(self.pos() - s);
        Ok(())
    }

    /// `true` when this buffer has accumulated at least one reference entry.
    #[inline]
    pub(crate) fn has_refs(&self) -> bool {
        self.refs.is_some()
    }

    /// Exchange the reference table with an owned `Option`, avoiding both a
    /// `HashMap::new()` and a `Drop` walk when neither side has references.
    #[inline]
    pub(crate) fn swap_refs(&mut self, refs: &mut Option<HashMap<i64, RBufferRefsItem>>) {
        std::mem::swap(&mut self.refs, refs);
    }

    pub fn set_skip_header(&mut self, skip_header: Option<i32>) {
        self.skip_header = skip_header;
    }
    pub fn skip_header(&self) -> Option<i32> {
        self.skip_header
    }

    pub fn do_skip_header(&mut self) -> Result<()> {
        if let Some(s) = self.skip_header() {
            if self.len() < s as i64 {
                return Ok(());
            }

            if self.len() > 1 && s > 1 {
                let mut hdr = [0; 1];
                self.read_array_u8_into(&mut hdr)?;
                self.rewind(1)?;

                if hdr != [64] {
                    return Ok(());
                }
            }

            // let _hdr = self.r.extract_n(s as usize)?;
            //
            self.skip(s.into())?;
        }
        Ok(())
    }
}
