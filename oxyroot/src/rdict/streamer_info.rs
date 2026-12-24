use crate::error::VersionTooHighError;
use crate::rbase;
use crate::rbytes::rbuffer::RBuffer;
use crate::rbytes::wbuffer::{RefKey, WBuffer};
use crate::rbytes::{self, Error};
use crate::rbytes::{RVersioner, Unmarshaler};
use crate::rcont;
use crate::rdict::Streamers;
use crate::rdict::set_streamer_info_checksum;
use crate::rdict::streamer::Streamer;
use crate::rdict::streamers::db::ID;
use crate::root::traits::{Named, Object};
use crate::rtypes::factory::FactoryItemRead;
use crate::rvers;
use crate::{Marshaler, factory_fn_register_impl};
use log::trace;

#[derive(Default, Debug)]
pub struct StreamerInfo {
    pub(crate) named: rbase::Named,
    pub(crate) chksum: u32,
    pub(crate) clsver: i32,
    // objarr: rcont::objarray::ObjArray,
    // wobjs: WriterObjArray,
    pub(crate) elems: Streamers,
    pub(crate) id: usize,
}

impl Clone for StreamerInfo {
    fn clone(&self) -> Self {
        StreamerInfo {
            named: self.named.clone(),
            chksum: self.chksum,
            clsver: self.clsver,
            elems: self.elems.clone(),
            id: ID.fetch_add(1, std::sync::atomic::Ordering::SeqCst),
        }
    }
}

impl StreamerInfo {
    pub(crate) fn get(&self, name: &str) -> Option<&Streamer> {
        self.elems.get(name)
    }
    /// Return the streamer element whose serial number in this
    /// `TStreamerInfo` is `id`, or `None` when `id` is out of range.
    ///
    /// ROOT indexes streamer elements positionally by their serial number in
    /// the owning `TStreamerInfo` (`TStreamerInfo::GetElement(index)`, see
    /// `TBranchElement.cxx::GetStreamerElement` and the `fID >= 0 &&
    /// GetInfoImp()->GetElement(fID)` guards in `TBranchElement.cxx`).
    /// Callers must only pass a non-negative `id` (ROOT's `fID`); a negative
    /// id is ROOT's "top-level object" sentinel and has no element.
    pub(crate) fn element_by_id(&self, id: usize) -> Option<&Streamer> {
        self.elems.get_by_index(id)
    }
    pub(crate) fn new(name: &str, chksum: u32, clsver: i32) -> Self {
        trace!(";StreamerInfo.new.name:{}", name);
        trace!(";StreamerInfo.new.chksum:{}", chksum);
        trace!(";StreamerInfo.new.clsver:{}", clsver);
        let mut s = StreamerInfo::default();
        s.named = s.named.with_name(name.to_string());
        s.chksum = chksum;
        s.clsver = clsver;
        s
    }
    pub(crate) fn clsver(&self) -> i32 {
        self.clsver
    }

    /// The ROOT-computed `fCheckSum` carried by this `StreamerInfo`
    /// (`TStreamerInfo::GetCheckSum`).
    pub(crate) fn chksum(&self) -> u32 {
        self.chksum
    }

    pub(crate) fn new_from_streamerq(name: String, elems: Vec<Streamer>) -> Self {
        let mut s = StreamerInfo::default();
        s.named = s.named.with_name(name.clone());
        s.elems.list = elems;
        // Compute the ROOT 6.32.24-faithful fCheckSum (TStreamerInfo::
        // GetCheckSum streamer-element recomputation) instead of leaving the
        // Default-derived 0, so dynamically generated StreamerInfos carry the
        // checksum ROOT expects when reading the file back.
        set_streamer_info_checksum(&mut s, &name);
        s
    }

    /// Same as [`StreamerInfo::new_from_streamerq`] but with an explicit
    /// `fClassVersion` (`clsver`) instead of the `Default`-derived `0`.
    ///
    /// ROOT (6.32.24 and 6.40.06, on both `libstdc++` and `libc++`) writes
    /// STL collection-proxy `TStreamerInfo` records (e.g. `vector<int>`)
    /// with `fClassVersion = 6`; a record carrying `0` is rejected by
    /// `TFile::ReadStreamerInfo` with `illegal uid=-2` (see
    /// `io/io/src/TFile.cxx`), so dynamically generated STL streamers must
    /// carry the class version ROOT expects.
    pub(crate) fn new_from_streamerq_with_clsver(
        name: String,
        elems: Vec<Streamer>,
        clsver: i32,
    ) -> Self {
        let mut s = StreamerInfo::new_from_streamerq(name, elems);
        s.clsver = clsver;
        s
    }
}

impl Named for StreamerInfo {
    fn name(&self) -> &'_ str {
        self.named.name()
    }
}

impl rbytes::RVersioner for StreamerInfo {
    fn rversion(&self) -> i16 {
        rvers::STREAMER_INFO
    }
}

impl Unmarshaler for StreamerInfo {
    fn unmarshal(&mut self, r: &mut RBuffer) -> crate::rbytes::Result<()> {
        let hdr = r.read_header(self.class())?;

        // ROOT 6.40.06 writes TStreamerInfo records at version 10 with the
        // exact same on-disk layout as version 9 (TNamed, fCheckSum,
        // fClassVersion, fElements), so reading accepts up to
        // rvers::STREAMER_INFO_MAX_READ. Versions above that remain
        // unsupported and are rejected.
        if hdr.vers > rvers::STREAMER_INFO_MAX_READ {
            return Err(crate::rbytes::Error::VersionTooHigh(Box::new(
                VersionTooHighError {
                    class: self.class().into(),
                    version_read: hdr.vers,
                    max_expected: rvers::STREAMER_INFO_MAX_READ,
                },
            )));
        }

        r.read_object(&mut self.named)?;

        self.chksum = r.read_u32()?;
        self.clsver = r.read_i32()?;

        let objs: Box<dyn FactoryItemRead> = r.read_object_any_into()?.ok_or_else(|| {
            Error::Format(format!(
                "TStreamerInfo `{}` has null fElements",
                self.named.name()
            ))
        })?;

        let objarr = *objs
            .downcast::<rcont::objarray::ReaderObjArray>()
            .map_err(|_| {
                Error::Format(format!(
                    "TStreamerInfo `{}` fElements is not a TObjArray",
                    self.named.name()
                ))
            })?;
        //
        // let objarr = r.read_object_into::<rcont::objarray::ObjArray>()?;

        for elem in objarr.objs {
            self.elems.push(elem.try_into()?);
        }

        // self.elems.append(&mut self.objarr.objs);

        r.check_header(&hdr)?;

        Ok(())

        // todo!()
    }
}

impl Marshaler for StreamerInfo {
    fn marshal(&self, w: &mut WBuffer) -> crate::rbytes::Result<i64> {
        let len = w.len().saturating_sub(1);
        let beg = w.pos();
        trace!(";StreamerInfo.marshal.a{beg}.beg:{}", beg);

        let hdr = w.write_header(self.class(), Self::rversion(self))?;
        // trace!(";StreamerInfo.marshal.buf.value:{:?}", &w.p()[len..]);

        trace!(";StreamerInfo.marshal.a{beg}.clsver:{}", self.clsver);
        trace!(";StreamerInfo.marshal.a{beg}.chksum:{}", self.chksum);

        w.write_object(&self.named)?;
        w.write_u32(self.chksum)?;
        w.write_i32(self.clsver)?;
        trace!(
            ";StreamerInfo.marshal.a{}.before_array.buf.value:{:?}",
            beg,
            &w.p()[len..]
        );
        trace!(
            ";StreamerInfo.marshal.a{}.before_array.buf.pos:{:?}",
            beg,
            w.pos()
        );
        trace!(
            ";StreamerInfo.marshal.a{}.before_array.buf.len:{:?}",
            beg,
            w.p()[len..].len()
        );
        w.write_object_any(&self.elems, RefKey::Id(self.id))?;
        trace!(
            ";StreamerInfo.marshal.a{}.after_array.buf.len:{:?}",
            beg,
            w.p()[len..].len()
        );

        w.set_header(hdr)
    }
}

factory_fn_register_impl!(StreamerInfo, "TStreamerInfo");
