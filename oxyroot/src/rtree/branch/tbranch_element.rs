use crate::rbytes::wbuffer::WBuffer;
use crate::rbytes::{ensure_maximum_supported_version, RVersioner};
use crate::rdict::Streamer;
use crate::rmeta::EReadWrite;
use crate::root::traits::Named;
use crate::root::traits::Object as TraitObject;
use crate::rtree::basket::{Basket, BasketData};
use crate::rtree::branch::tbranch_props::TBranchProps;
use crate::rtree::branch::{BranchChunks, TBranch};
use crate::rtree::leaf::Leaf;
use crate::rtree::streamer_type;
use crate::rtree::streamer_type::{_from_leaftype_to_str, clean_type_name};
use crate::{factory_fn_register_impl, Marshaler, RBuffer, Unmarshaler};
use itertools::izip;
use log::trace;
use regex::Regex;
use std::iter::once;
use std::sync::LazyLock;

#[derive(Default, Debug)]
pub struct TBranchElement {
    pub(crate) branch: TBranch,

    class_name: String,
    // class name of referenced object
    parent: String,
    // name of parent class
    clones: String,
    // named of class in TClonesArray (if any)
    chksum: i32,
    // checksum of class
    clsver: i16,
    // version number of class
    id: i32,
    // element serial number in fInfo
    btype: i32,
    // branch type
    /// branch streamer type
    stype: i32,

    max: i32,
    // maximum entries for a TClonesArray or variable array
    // bcount1: *tbranchElement // pointer to primary branchcount branch
    // bcount2: *tbranchElement // pointer to secondary branchcount branch
    pub(crate) props: TBranchProps,
}

impl Named for TBranchElement {
    fn name(&self) -> &'_ str {
        self.branch.name()
    }
}

impl TBranchElement {
    pub fn new(class_name: String, tbranch: TBranch) -> Self {
        TBranchElement {
            class_name,
            branch: tbranch,
            stype: -1,
            id: -1,
            ..Default::default()
        }
    }

    pub fn streamer_type(&self) -> i32 {
        self.stype
    }

    pub fn class_name(&self) -> &str {
        &self.class_name
    }

    pub fn is_top_level(&self) -> Option<bool> {
        self.props.is_top_level
        // let props = self.props.take();
        // let ret = props.is_top_level;
        // self.props.set(props);
        // ret
    }

    pub fn set_is_top_level(&mut self, v: Option<bool>) {
        self.props.is_top_level = v;

        // let mut props = self.props.take();
        // props.is_top_level = v;
        // self.props.set(props);
    }

    pub(crate) fn streamer(&self) -> Option<&Streamer> {
        let streamer = self.branch.sinfos.as_ref().unwrap().get(self.class_name());

        let element = match streamer {
            None => None,
            Some(streamer) => streamer.get(self.clean_name()),
        };

        element
    }

    pub fn item_type_name(&self) -> String {
        self._item_type_name()
        // if self.props.borrow().item_type_name.is_none() {
        //     self.props.borrow_mut().item_type_name = Some(self._item_type_name());
        // }
        //
        // self.props.borrow().item_type_name.unwrap()
    }

    fn _item_type_name(&self) -> String {
        if !self.branch.branches().is_empty() {
            if let Some(true) = self.is_top_level() {
                if !self.class_name.is_empty() {
                    return self.class_name.to_string();
                } else {
                    todo!()
                }
            } else {
                match self.streamer() {
                    None => {
                        todo!()
                    }
                    Some(streamer) => {
                        return streamer.name().into();
                        // trace!("current streamer = {:?}", streamer);
                    }
                }
            }
        } else if self.branch.leaves.len() == 1 {
            let leave = self.branch.leaves.first().unwrap();
            trace!("leave = {:?}", leave);
            static RE_TITLE_HAS_DIMS: LazyLock<Regex> =
                LazyLock::new(|| Regex::new(r"^([^\[\]]*)(\[[^\[\]]+\])+").unwrap());
            static RE_ITEM_DIM_PATTERN: LazyLock<Regex> =
                LazyLock::new(|| Regex::new(r"\[([1-9][0-9]*)\]").unwrap());

            let m = RE_TITLE_HAS_DIMS.captures(leave.title());
            trace!("RE_TITLE_HAS_DIMS = {:?}", m);

            let dim = if m.is_some() {
                if let Some(m) = RE_ITEM_DIM_PATTERN.captures(leave.title()) {
                    trace!("m = {:?}", m);
                    let dim: &str = m.get(1).unwrap().as_str();
                    Some(dim.parse::<i32>().unwrap())
                } else {
                    Some(0)
                }
            } else {
                None
            };

            return match leave.type_name() {
                Some(t) => t.into(),
                None => match leave {
                    Leaf::Base(_) => {
                        todo!()
                    }
                    Leaf::Element(leave) => {
                        let leaftype = leave.ltype;
                        if let Some(s) = _from_leaftype_to_str(leaftype) {
                            trace!("dim = {:?}", dim);
                            match dim {
                                None => {}
                                Some(dim) => {
                                    if dim > 0 {
                                        return format!("{}[{}]", s, dim);
                                    } else {
                                        return format!("{}[]", s);
                                    }
                                }
                            }
                            return s.into();
                        }

                        if self.streamer_type() == EReadWrite::TString.to_i32() {
                            return "TString".to_string();
                        }

                        if self.streamer_type() == EReadWrite::Stl || self.streamer_type() == -1 {
                            match self.streamer() {
                                None => {
                                    return clean_type_name(self.class_name());
                                }
                                Some(s) => {
                                    return clean_type_name(s.item_type_name());
                                }
                            }
                        }

                        todo!()
                    }
                    _ => {
                        panic!("Impossible to leaf like that");
                    }
                },
            };
        }

        self.branch.item_type_name()
    }

    fn clean_name(&self) -> &str {
        static RE: LazyLock<Regex> =
            LazyLock::new(|| Regex::new(r"(.*\.)*([^\.\[\]]*)(\[.*\])*").unwrap());

        RE.captures(self.name()).unwrap().get(2).unwrap().as_str()
    }

    pub(crate) fn get_baskets_buffer(&self) -> Box<dyn Iterator<Item = BranchChunks> + '_> {
        trace!(";TBranchElement.get_baskets_buffer.call:{:?}", true);
        let mut size_leaves = self
            .branch
            .leaves
            .iter()
            .map(|e| e.etype())
            .collect::<Vec<_>>();

        trace!(
            ";TBranchElement.get_baskets_buffer.size_leaves:{:?}",
            size_leaves
        );

        if size_leaves.len() != self.branch.basket_seek.len() {
            for _i in 1..self.branch.basket_seek.len() {
                size_leaves.push(size_leaves[0]);
            }
        }

        trace!(
            ";TBranchElement.get_baskets_buffer.size_leaves:{:?}",
            size_leaves
        );

        let leaves = if self.branch.leaves.len() == 1 {
            let mut v = Vec::new();
            for _ in 0..self.branch.basket_seek.len() {
                v.push(&self.branch.leaves[0]);
            }
            v
        } else if self.branch.leaves.len() == self.branch.basket_seek.len() {
            let mut v = Vec::new();
            for l in self.branch.leaves.iter() {
                v.push(l);
            }
            v
        } else {
            unimplemented!();
        };

        trace!(
            ";TBranchElement.get_baskets_buffer.size_leaves:{:?}",
            size_leaves
        );

        let embedded_basket = if !self.branch.baskets.is_empty() {
            assert_eq!(self.branch.baskets.len(), 1);

            let element = self.streamer();

            let header_bytes = streamer_type::header_bytes_from_type(
                self.streamer_type(),
                element,
                self.class_name(),
            );

            trace!("header_bytes = {}", header_bytes);

            Some(self.branch.baskets.iter().map(move |b| {
                let key_lenght = b.key().key_len();
                let buf = b.key().buffer();

                let n = buf.len() as i32;

                let offsets = b.offsets().iter().chain(once(&n));
                // let offsets = std::iter::once(&key_lenght).chain(offsets);

                // let byte_offsets = offsets.iter().zip(offsets.iter().skip(1));
                let byte_offsets = offsets.clone().zip(offsets.skip(1));
                // .collect();
                // trace!("byte_offsets = {:?}", byte_offsets);
                // trace!("buf = {:?}", buf);

                trace!(
                    ";TBranchElement.get_baskets_buffer.embedded_basket.byte_offsets: {:?}",
                    byte_offsets.clone().collect::<Vec<_>>()
                );

                let data: Vec<_> = byte_offsets
                    .map(|(start, stop)| {
                        let b = &buf[*start as usize..*stop as usize];
                        b.to_vec()
                    })
                    .collect();

                trace!(
                    ";TBranchElement.get_baskets_buffer.embedded_basket.buf.len: {}",
                    buf.len()
                );
                trace!(
                    ";TBranchElement.get_baskets_buffer.embedded_basket.data.len: {}",
                    data.len()
                );

                trace!(
                    ";TBranchElement.get_baskets_buffer.embedded_basket.data.value: {:?}",
                    data
                );

                trace!(
                    ";TBranchElement.get_baskets_buffer.embedded_basket.buf.key_lenght: {}",
                    key_lenght
                );

                BranchChunks::IrregularSized((0, data, header_bytes))
            }))
        } else {
            None
        };

        trace!(
            ";TBranchElement.get_baskets_buffer.before_zip.basket_seek:{:?}",
            self.branch.basket_seek
        );
        trace!(
            ";TBranchElement.get_baskets_buffer.before_zip.basket_bytes:{:?}",
            self.branch.basket_bytes
        );
        trace!(
            ";TBranchElement.get_baskets_buffer.before_zip.leaves:{:?}",
            leaves
        );

        let ret = izip!(
            &self.branch.basket_seek,
            &self.branch.basket_bytes,
            size_leaves,
            leaves
        )
        .filter(|(_start, len, _chunk_size, _leave)| **len > 0)
        .map(|(start, len, mut chunk_size, leave)| {
            let mut reader = self.branch.reader().as_ref().unwrap().clone();
            let buf = reader.read_at(*start as u64, *len as u64).unwrap();
            let mut r = RBuffer::new(&buf, 0);
            let b = r.read_object_into::<Basket>().unwrap();

            trace!(
                "chunk_size = {}, b.entry_size() = {}",
                chunk_size,
                b.entry_size()
            );

            match leave {
                // In case of string, we have to use n
                Leaf::C(_) | Leaf::Element(_) => {
                    chunk_size = b.entry_size();
                }
                _ => {}
            }
            trace!(
                "chunk_size = {}, b.entry_size() = {}",
                chunk_size,
                b.entry_size()
            );
            trace!(
                "classname = {} streamer_type = {}",
                self.class_name(),
                self.streamer_type(),
            );

            match b.raw_data(&mut reader) {
                BasketData::TrustNEntries((n, buf)) => {
                    trace!("send ({n},{chunk_size},{:?})", buf);
                    BranchChunks::RegularSized((n, chunk_size, buf))
                }
                BasketData::UnTrustNEntries((n, buf, byte_offsets)) => match leave {
                    // In case of string, we have to use n
                    Leaf::C(_) => {
                        trace!("send ({n},{chunk_size},{:?})", buf);
                        BranchChunks::RegularSized((n, chunk_size, buf))
                    }
                    Leaf::Element(_) => {
                        let element = self.streamer();

                        trace!(
                            ";TBranchElement.get_baskets_buffer.UnTrustNEntries.element:{:?}",
                            element
                        );
                        trace!(
                            ";TBranchElement.get_baskets_buffer.UnTrustNEntries.streamer_type:{:?}",
                            self.streamer_type()
                        );

                        let header_bytes = streamer_type::header_bytes_from_type(
                            self.streamer_type(),
                            element,
                            self.class_name(),
                        );

                        trace!(";TBranchElement.get_baskets_buffer.UnTrustNEntries.header_bytes:{}", header_bytes);
                        // trace!("buf = {:?}", buf);

                        let byte_offsets = byte_offsets.iter().zip(byte_offsets.iter().skip(1));
                        // .collect();
                        // trace!("byte_offsets = {:?}", byte_offsets);
                        // trace!("buf = {:?}", buf);

                        let data: Vec<_> = byte_offsets
                            .map(|(start, stop)| {
                                let b = &buf[*start as usize..*stop as usize];
                                b.to_vec()
                            })
                            .collect();

                        trace!(
                            ";TBranchElement.get_baskets_buffer.UnTrustNEntries.data.value:{:?}",
                            data
                        );                        trace!(
                            ";TBranchElement.get_baskets_buffer.UnTrustNEntries.data.len:{:?}",
                            data.len()
                        );



                        // trace!("data = {:?}", data);

                        trace!("send ({n},{chunk_size},{:?})", data);
                        BranchChunks::IrregularSized((n, data, header_bytes))
                    }
                    _ => {
                        let n = buf.len() / chunk_size as usize;
                        trace!("send ({n},{chunk_size},{:?})", buf);
                        BranchChunks::RegularSized((n as i32, chunk_size, buf))
                    }
                },
            }
        });
        match embedded_basket {
            None => Box::new(ret),
            Some(before) => Box::new(before.chain(ret)),
        }
    }
}

impl Unmarshaler for TBranchElement {
    fn unmarshal(&mut self, r: &mut RBuffer) -> crate::rbytes::Result<()> {
        let beg = r.pos();
        trace!(";TBranchElement.unmarshal.{beg}.call:{:?}", true);
        let hdr = r.read_header(self.class())?;

        ensure_maximum_supported_version(hdr.vers, crate::rvers::BRANCH_ELEMENT, self.class())?;

        trace!(
            ";TBranchElement.unmarshal.{beg}.pos.before.branch:{:?}",
            r.pos()
        );
        r.read_object(&mut self.branch)?;

        if self.branch.write_basket as usize >= self.branch.max_baskets as usize {
            return Err(crate::rbytes::Error::Misc(format!(
                ";TBranchElement.unmarshal.{beg}: write_basket ({}) >= max_baskets ({})",
                self.branch.write_basket, self.branch.max_baskets
            )));
        }

        self.class_name = r.read_string()?.to_string();
        trace!(";TBranchElement.unmarshal.class_name:{:?}", self.class_name);

        // trace!("class = {}", self.class);

        if hdr.vers > 1 {
            self.parent = r.read_string()?.to_string();
            self.clones = r.read_string()?.to_string();
            self.chksum = r.read_i32()?;
        }
        if hdr.vers >= 10 {
            self.clsver = r.read_i16()?;
        } else {
            self.clsver = r.read_u32()? as i16;
        }

        trace!(";TBranchElement.unmarshal.hdr.vers:{:?}", hdr.vers);

        self.id = r.read_i32()?;
        self.btype = r.read_i32()?;
        self.stype = r.read_i32()?;

        trace!(";TBranchElement.unmarshal.id:{:?}", self.id);
        trace!(";TBranchElement.unmarshal.btype:{:?}", self.btype);
        trace!(";TBranchElement.unmarshal.stype:{:?}", self.stype);

        if hdr.vers > 1 {
            self.max = r.read_i32()?;

            let _bcount1 = r.read_object_any_into()?;
            if _bcount1.is_some() {
                return Err(crate::rbytes::Error::Misc(format!(
                    ";TBranchElement.unmarshal.{beg}: unexpected non-null fBranchCount object"
                )));
            }
            let _bcount2 = r.read_object_any_into()?;
            if _bcount2.is_some() {
                return Err(crate::rbytes::Error::Misc(format!(
                    ";TBranchElement.unmarshal.{beg}: unexpected non-null fBranchCount2 object"
                )));
            }

            // bcount1 := r.ReadObjectAny()
            // if bcount1 != nil {
            //     b.bcount1 = bcount1.(*tbranchElement)
            // }

            // bcount2 := r.ReadObjectAny()
            // if bcount2 != nil {
            //     b.bcount2 = bcount2.(*tbranchElement)
            // }
        }

        // todo!();
        Ok(())
    }
}

impl Marshaler for TBranchElement {
    fn marshal(&self, w: &mut WBuffer) -> crate::rbytes::Result<i64> {
        let beg = w.pos();
        let hdr = w.write_header(self.class(), Self::rversion(self))?;
        trace!(
            ";TBranchElement.marshal.{beg}.pos.before.branch:{:?}",
            w.pos()
        );
        w.write_object(&self.branch)?;
        w.write_string(&self.class_name)?;
        trace!(";TBranchElement.marshal.{beg}.class:{:?}", self.class());
        trace!(";TBranchElement.marshal.class_name:{:?}", self.class_name);
        trace!(";TBranchElement.marshal.chksum:{:?}", self.chksum);
        trace!(";TBranchElement.marshal.id:{:?}", self.id);
        trace!(";TBranchElement.marshal.btype:{:?}", self.btype);
        trace!(";TBranchElement.marshal.stype:{:?}", self.stype);
        w.write_string(&self.parent)?;
        w.write_string(&self.clones)?;
        w.write_i32(self.chksum)?;
        w.write_u16(self.clsver as u16)?;
        w.write_i32(self.id)?;
        w.write_i32(self.btype)?;
        w.write_i32(self.stype)?;
        w.write_i32(self.max)?;
        // w.write_object_any(&obj)?;
        // w.write_object_any(&obj)?;
        w.write_object_nil()?;
        w.write_object_nil()?;
        w.set_header(hdr)?;
        Ok(w.pos() - beg)
    }
}

impl RVersioner for TBranchElement {
    fn rversion(&self) -> i16 {
        crate::rvers::BRANCH_ELEMENT
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Truncated or malformed input to `TBranchElement::unmarshal` must
    /// return `Err`, never panic.
    #[test]
    fn tbranch_element_unmarshal_truncated_returns_error() {
        // empty buffer: read_header fails with Err
        let mut r = RBuffer::new(&[], 0);
        let mut tbe = TBranchElement::new("TObject".to_string(), TBranch::default());
        let err = tbe.unmarshal(&mut r).unwrap_err();
        assert!(
            matches!(err, crate::rbytes::Error::Misc(_)),
            "expected Error::Misc, got {err:?}"
        );

        // a few bytes only: the inner TBranch read must fail with Err
        let buf = [0_u8; 8];
        let mut r = RBuffer::new(&buf, 0);
        let err = TBranchElement::new("TObject".to_string(), TBranch::default())
            .unmarshal(&mut r)
            .unwrap_err();
        assert!(
            matches!(err, crate::rbytes::Error::Misc(_)),
            "expected Error::Misc, got {err:?}"
        );
    }

    /// A malformed inner TBranch declaring `write_basket >= max_baskets`
    /// (which used to cause out-of-range slice indexing panics in the
    /// basket-array reads) must return `Err` instead of panicking.
    #[test]
    fn tbranch_element_unmarshal_invalid_basket_counts_returns_error() {
        // Hand-craft a minimal TBranch (vers 10) with max_baskets = 0 and
        // write_basket = 0 so that `write_basket >= max_baskets` holds, then
        // wrap it in a TBranchElement payload.
        //
        // Layout mirrors TBranch::unmarshal (hdr.vers == 10 path):
        // header, TNamed, AttFill, compress, basket_size, entry_offset_len,
        // write_basket, entry_number(i64), offset, max_baskets, split_level,
        // entries, tot_bytes, zip_bytes, then the object arrays.
        fn object_bytes() -> Vec<u8> {
            // rbase::Object: skip_version("") reads u16 (0 -> accepted since
            // class is empty), then id (u32) + bits (u32, no
            // K_IS_REFERENCED bit set).
            let mut v = Vec::new();
            v.extend_from_slice(&0u16.to_be_bytes()); // version placeholder
            v.extend_from_slice(&0u32.to_be_bytes()); // id
            v.extend_from_slice(&0x0300_0000u32.to_be_bytes()); // bits
            v
        }

        let mut payload = Vec::new();
        // TBranchElement::unmarshal starts with its own header (bcnt + vers),
        // then reads the inner TBranch (which has its own header, vers = 10).
        // TBranchElement header: bcnt with kByteCountMask set + vers = 10
        payload.extend_from_slice(&0x4000_0000u32.to_be_bytes());
        payload.extend_from_slice(&10u16.to_be_bytes());
        // inner TBranch header: bcnt with kByteCountMask set + vers = 10
        payload.extend_from_slice(&0x4000_0000u32.to_be_bytes());
        payload.extend_from_slice(&10u16.to_be_bytes());
        // TNamed: header (bcnt=0 + vers=1) + Object + name + title
        payload.extend_from_slice(&0u32.to_be_bytes());
        payload.extend_from_slice(&1u16.to_be_bytes());
        payload.extend_from_slice(&object_bytes());
        payload.push(0u8); // name string len = 0
        payload.push(0u8); // title string len = 0
                           // AttFill: header (bcnt=0 + vers=1) + color(i16) + style(i16)
        payload.extend_from_slice(&0u32.to_be_bytes());
        payload.extend_from_slice(&1u16.to_be_bytes());
        payload.extend_from_slice(&0i16.to_be_bytes()); // color
        payload.extend_from_slice(&1i16.to_be_bytes()); // style
                                                        // scalars
        payload.extend_from_slice(&0i32.to_be_bytes()); // compress
        payload.extend_from_slice(&1000i32.to_be_bytes()); // basket_size
        payload.extend_from_slice(&1i32.to_be_bytes()); // entry_offset_len
        payload.extend_from_slice(&0i32.to_be_bytes()); // write_basket = 0
        payload.extend_from_slice(&0i64.to_be_bytes()); // entry_number (i64, vers >= 10)
                                                        // vers == 10 < 13: iobits skipped
        payload.extend_from_slice(&0i32.to_be_bytes()); // offset
        payload.extend_from_slice(&0i32.to_be_bytes()); // max_baskets = 0
        payload.extend_from_slice(&0i32.to_be_bytes()); // split_level
        payload.extend_from_slice(&0i64.to_be_bytes()); // entries
                                                        // vers == 10 < 11: first_entry skipped
        payload.extend_from_slice(&0i64.to_be_bytes()); // tot_bytes
        payload.extend_from_slice(&0i64.to_be_bytes()); // zip_bytes

        // TBranchElement payload: TBranch + class_name(string)
        payload.push(0u8); // empty class_name

        let mut r = RBuffer::new(&payload, 0);
        let err = TBranchElement::new("TObject".to_string(), TBranch::default())
            .unmarshal(&mut r)
            .unwrap_err();
        assert!(
            matches!(err, crate::rbytes::Error::Misc(_)),
            "expected Error::Misc, got {err:?}"
        );
        assert!(
            err.to_string().contains("write_basket"),
            "unexpected error: {err}"
        );
    }

    /// A non-null `fBranchCount` / `fBranchCount2` object (instead of the
    /// expected null tag) must make `unmarshal` return `Err`, never panic
    /// on an `assert!`.
    #[test]
    fn tbranch_element_unmarshal_non_null_bcount_returns_error() {
        // Same minimal TBranch (vers 10) payload as
        // tbranch_element_unmarshal_invalid_basket_counts_returns_error,
        // but with a non-null `fBranchCount` serialized as a kNewClassTag
        // object of a factory-registered class ("TObjArray"). This makes
        // `read_object_any_into` return `Ok(Some(...))`, which used to trip
        // the `assert!(_bcount1.is_none())` in `TBranchElement::unmarshal`.
        fn object_bytes() -> Vec<u8> {
            let mut v = Vec::new();
            v.extend_from_slice(&0u16.to_be_bytes()); // version placeholder
            v.extend_from_slice(&0u32.to_be_bytes()); // id
            v.extend_from_slice(&0x0300_0000u32.to_be_bytes()); // bits
            v
        }

        // Helper: a vers-0-only header (2 bytes). RBuffer::read_header
        // consumes exactly these 2 bytes when the leading u32 has no
        // kByteCountMask bit set (it rewinds and reads a u16).
        fn vers0_header(vers: u16) -> Vec<u8> {
            vers.to_be_bytes().to_vec()
        }

        let mut payload = Vec::new();
        // TBranchElement header: bcnt with kByteCountMask set + vers = 10
        payload.extend_from_slice(&0x4000_0000u32.to_be_bytes());
        payload.extend_from_slice(&10u16.to_be_bytes());
        // inner TBranch header: bcnt with kByteCountMask set + vers = 10
        payload.extend_from_slice(&0x4000_0000u32.to_be_bytes());
        payload.extend_from_slice(&10u16.to_be_bytes());
        // TNamed: vers-0 header + Object + name + title
        payload.extend_from_slice(&vers0_header(1));
        payload.extend_from_slice(&object_bytes());
        payload.push(0u8); // name string len = 0
        payload.push(0u8); // title string len = 0
                           // AttFill: vers-0 header + color(i16) + style(i16)
        payload.extend_from_slice(&vers0_header(1));
        payload.extend_from_slice(&0i16.to_be_bytes()); // color
        payload.extend_from_slice(&1i16.to_be_bytes()); // style
                                                        // scalars
        payload.extend_from_slice(&0i32.to_be_bytes()); // compress
        payload.extend_from_slice(&1000i32.to_be_bytes()); // basket_size
        payload.extend_from_slice(&1i32.to_be_bytes()); // entry_offset_len
        payload.extend_from_slice(&0i32.to_be_bytes()); // write_basket = 0
        payload.extend_from_slice(&0i64.to_be_bytes()); // entry_number (i64, vers >= 10)
        payload.extend_from_slice(&0i32.to_be_bytes()); // offset
        payload.extend_from_slice(&1i32.to_be_bytes()); // max_baskets = 1
        payload.extend_from_slice(&0i32.to_be_bytes()); // split_level
        payload.extend_from_slice(&0i64.to_be_bytes()); // entries
        payload.extend_from_slice(&0i64.to_be_bytes()); // tot_bytes
        payload.extend_from_slice(&0i64.to_be_bytes()); // zip_bytes
                                                        // 3 empty TObjArrays: branches, leaves, baskets
                                                        // (vers 0: no Object field, no name field)
        for _ in 0..3 {
            payload.extend_from_slice(&vers0_header(0));
            payload.extend_from_slice(&0i32.to_be_bytes()); // nobjs = 0
            payload.extend_from_slice(&0i32.to_be_bytes()); // low = 0
        }
        // basket_bytes / basket_entry / basket_seek: i8 + arrays of
        // max_baskets (1) entries each
        payload.push(1u8); // basket_bytes i8
        payload.extend_from_slice(&0i32.to_be_bytes()); // 1 x i32
        payload.push(1u8); // basket_entry i8
        payload.extend_from_slice(&0i64.to_be_bytes()); // 1 x i64
        payload.push(1u8); // basket_seek i8
        payload.extend_from_slice(&0i64.to_be_bytes()); // 1 x i64
                                                        // fname (string)
        payload.push(0u8);

        // TBranchElement payload: TBranch + class_name(string)
        payload.push(0u8); // empty class_name
                           // hdr.vers > 1 path: parent, clones, chksum, clsver(vers>=10)
        payload.push(0u8); // parent string len = 0
        payload.push(0u8); // clones string len = 0
        payload.extend_from_slice(&0i32.to_be_bytes()); // chksum
        payload.extend_from_slice(&0i16.to_be_bytes()); // clsver (vers >= 10)
        payload.extend_from_slice(&0i32.to_be_bytes()); // id
        payload.extend_from_slice(&0i32.to_be_bytes()); // btype
        payload.extend_from_slice(&0i32.to_be_bytes()); // stype
        payload.extend_from_slice(&0i32.to_be_bytes()); // max

        // fBranchCount: masked byte-count word (kByteCountMask set, len 0)
        // so read_object_any_into takes the vers > 0 path, then the
        // kNewClassTag tag + "TObjArray" + object payload (vers-0 header +
        // nobjs=0 + low=0) -> read_object_any_into returns Ok(Some(obj)),
        // which used to trip the assert! in unmarshal.
        payload.extend_from_slice(&0x4000_0000u32.to_be_bytes()); // bcnt + kByteCountMask
        payload.extend_from_slice(&0xFFFF_FFFFu32.to_be_bytes()); // kNewClassTag
        payload.extend_from_slice(b"TObjArray\0");
        payload.extend_from_slice(&vers0_header(0));
        payload.extend_from_slice(&0i32.to_be_bytes()); // nobjs = 0
        payload.extend_from_slice(&0i32.to_be_bytes()); // low = 0
                                                        // fBranchCount2: null tag (kNullTag) is fine
        payload.extend_from_slice(&0u32.to_be_bytes());

        let mut r = RBuffer::new(&payload, 0);
        let err = TBranchElement::new("TObject".to_string(), TBranch::default())
            .unmarshal(&mut r)
            .unwrap_err();
        assert!(
            matches!(err, crate::rbytes::Error::Misc(_)),
            "expected Error::Misc, got {err:?}"
        );
        assert!(
            err.to_string().contains("fBranchCount"),
            "unexpected error: {err}"
        );
    }
}

factory_fn_register_impl!(TBranchElement, "TBranchElement");
