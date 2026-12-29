use crate::RBuffer;
use crate::rbytes::{Unmarshaler, UnmarshalerInto};
use log::trace;
use std::fmt::Debug;

/// Variable-length C-array slice (`T*`) read from a ROOT branch.
///
/// Use `Slice<T>` when the element count is not known at compile time and the
/// branch stores a variable-length C array (`T*`) whose basket framing carries
/// each entry's byte length.
///
/// # Choosing between `[T; N]`, [`SizedSlice<T>`], and `Slice<T>`
///
/// | Rust type | C++ / ROOT layout | Length known |
/// |---|---|---|
/// | `[T; N]` | Fixed-size array `T[N]` | At compile time |
/// | [`SizedSlice<T>`] | Array `T[n]` with runtime-known count `n` | At runtime (passed to [`SizedSlice::new`]) |
/// | `Slice<T>` | Variable-length pointer/array `T*` | From the basket entry size |
///
/// To read a branch with `int16_t*` values:
/// ```rust
/// use oxyroot::RootFile;
///
/// let s = "examples/from_uproot/data/small-evnt-tree-fullsplit.root";///
/// let mut f = RootFile::open(s).unwrap();
/// let tree = f.get_tree("tree").unwrap();
///
/// tree.branch("SliceI16")
///         .unwrap()
///         .as_iter::<oxyroot::Slice<i16>>().expect("wrong type")
///         .map(|a| a.unwrap().into_vec())
///         .enumerate()
///         .for_each(|(i, val)| {
///             assert_eq!(val.len(), i % 10);
///
///             val.into_iter()
///                 .map(|v| {
///                     assert_eq!(v, i as i16);
///                 })
///                 .for_each(drop) // Consume iterator
///         });
/// ```
///
#[derive(Default, Debug)]
pub struct Slice<T> {
    inner: Vec<T>,
}

impl<T> Slice<T> {
    pub fn into_vec(self) -> Vec<T> {
        self.inner
    }
    pub fn inner(&self) -> &Vec<T> {
        &self.inner
    }
    pub fn new(v: Vec<T>) -> Self {
        Slice { inner: v }
    }
}

impl<T> From<Slice<T>> for Vec<T> {
    fn from(slice: Slice<T>) -> Self {
        slice.into_vec()
    }
}

impl<T> Unmarshaler for Slice<T>
where
    T: UnmarshalerInto<Item = T> + Debug,
{
    fn unmarshal(&mut self, r: &mut RBuffer) -> crate::rbytes::Result<()> {
        let beg = r.pos();
        trace!("Slice<T>.unmarshal.{beg}.pos.beg.:{beg}");
        r.do_skip_header()?;
        trace!("Slice<T>.unmarshal.{beg}.pos.after_header.:{}", r.pos());
        // r.skip(1)?;

        let mut len = r.len().max(0) as usize;
        while len > 0 {
            let before = r.pos();
            self.inner.push(r.read_object_into::<T>()?);
            let after = r.pos();
            let consumed = usize::try_from(after - before).map_err(|_| {
                crate::rbytes::Error::Format(format!(
                    "Slice::unmarshal: element consumed a negative byte count ({})",
                    after - before
                ))
            })?;
            if consumed == 0 || consumed > len {
                return Err(crate::rbytes::Error::Format(format!(
                    "Slice::unmarshal: element consumed {consumed} bytes but only {len} remain"
                )));
            }
            len -= consumed;
        }

        Ok(())
    }

    fn class_name() -> Option<Vec<String>>
    where
        Self: Sized,
    {
        match T::classe_name() {
            None => None,
            Some(tys) => tys
                .iter()
                .map(|t| format!("{}[]", t))
                .collect::<Vec<String>>()
                .into(),
        }
    }
}

/// Runtime-sized array (`T[n]`) read from a ROOT branch via a custom
/// [`RBuffer`] reader or `#[derive(ReadFromTree)]` when the length `n` is only
/// known at runtime.
///
/// Unlike [`Slice<T>`] (which consumes all remaining bytes of a variable-length
/// `T*` entry), `SizedSlice<T>` reads exactly `n` elements as requested via
/// [`SizedSlice::new(n)`](Self::new). For compile-time fixed arrays `T[N]`,
/// prefer `[T; N]` directly.
#[derive(Default, Debug)]
pub struct SizedSlice<T> {
    inner: Vec<T>,
    n: usize,
}

impl<T> From<SizedSlice<T>> for Vec<T> {
    fn from(value: SizedSlice<T>) -> Self {
        value.inner
    }
}

impl<T> SizedSlice<T> {
    pub fn new(n: usize) -> Self {
        SizedSlice {
            inner: Vec::with_capacity(n),
            n,
        }
    }
    pub fn inner(&self) -> &Vec<T> {
        &self.inner
    }
}

impl<T> Unmarshaler for SizedSlice<T>
where
    T: UnmarshalerInto<Item = T>,
{
    fn unmarshal(&mut self, r: &mut RBuffer) -> crate::rbytes::Result<()> {
        for _i in 0..self.n {
            self.inner.push(r.read_object_into::<T>()?);
        }

        Ok(())
    }
}
#[cfg(test)]
mod tests {
    use super::{SizedSlice, Slice};
    use crate::rbytes::rbuffer::RBuffer;
    use crate::rbytes::wbuffer::WBuffer;
    use crate::rbytes::{Error, Unmarshaler};
    use anyhow::Result;

    /// A well-formed `Slice<i32>` (three i32 elements) round-trips.
    #[test]
    fn slice_roundtrip_ok() -> Result<()> {
        let mut w = WBuffer::new(0);
        for v in [1i32, 2, 3] {
            w.write_i32(v)?;
        }
        let bytes = w.buffer();
        let mut r = RBuffer::new(&bytes, 0);
        let mut s = Slice::<i32>::default();
        s.unmarshal(&mut r)?;
        assert_eq!(s.into_vec(), vec![1i32, 2, 3]);
        Ok(())
    }

    /// An element that consumes zero bytes must return `Err(Error::Format)`
    /// instead of looping forever or underflowing.
    #[test]
    fn slice_zero_progress_returns_error() {
        // An empty buffer: `len` is 0 so the loop does not run.
        let mut r = RBuffer::new(&[], 0);
        let mut s = Slice::<i32>::default();
        s.unmarshal(&mut r).unwrap();
        assert!(s.inner().is_empty());

        // A single zero byte: read_object_into::<i32> needs 4 bytes and
        // errors out (no infinite loop, no underflow).
        let mut r = RBuffer::new(&[0x00], 0);
        let mut s = Slice::<i32>::default();
        let err = s.unmarshal(&mut r).unwrap_err();
        assert!(
            matches!(err, Error::Format(_)),
            "expected Error::Format, got {err:?}"
        );
    }

    /// A truncated element stream returns `Err` instead of panicking.
    #[test]
    fn slice_truncated_returns_error() {
        let mut r = RBuffer::new(&[0, 0, 0], 0);
        let mut s = Slice::<i32>::default();
        let err = s.unmarshal(&mut r).unwrap_err();
        assert!(
            matches!(err, Error::Format(_)),
            "expected Error::Format, got {err:?}"
        );
    }

    /// A well-formed `SizedSlice<i32>` round-trips.
    #[test]
    fn sized_slice_roundtrip_ok() -> Result<()> {
        let mut w = WBuffer::new(0);
        for v in [7i32, 8] {
            w.write_i32(v)?;
        }
        let bytes = w.buffer();
        let mut r = RBuffer::new(&bytes, 0);
        let mut s = SizedSlice::<i32>::new(2);
        s.unmarshal(&mut r)?;
        assert_eq!(s.inner(), &vec![7i32, 8]);
        Ok(())
    }

    /// `SizedSlice::unmarshal` on a truncated stream returns `Err` instead of
    /// unwrapping.
    #[test]
    fn sized_slice_truncated_returns_error() {
        let mut r = RBuffer::new(&[0, 0], 0);
        let mut s = SizedSlice::<i32>::new(2);
        let err = s.unmarshal(&mut r).unwrap_err();
        assert!(
            matches!(err, Error::Format(_)),
            "expected Error::Format, got {err:?}"
        );
    }
}
