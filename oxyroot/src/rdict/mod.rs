/// Mod rdict contains the definition of ROOT streamers and facilities
/// to generate new streamers meta data from user types.
use crate::rbytes::rbuffer::RBuffer;
use crate::rbytes::{RVersioner, Unmarshaler};
use std::cmp::Ordering;

use crate::{Marshaler, factory_fn_register_impl, rbase};
use log::trace;

use crate::rbytes;
use crate::rbytes::Error::Misc;
use crate::rbytes::wbuffer::{RefKey, WBuffer};
use crate::rcont;
use crate::rmeta;
use crate::rmeta::{ESTLType, Enum, EnumNamed};
use crate::root;
use crate::root::traits;
use crate::root::traits::Named;
use crate::root::traits::Object;
use crate::rtypes::factory::FactoryItemRead;
use crate::rvers;

#[derive(Debug, Clone)]
pub(crate) enum Streamer {
    String(StreamerString),
    STLstring(StreamerSTLstring),
    BasicType(StreamerBasicType),
    BasicPointer(StreamerBasicPointer),
    ObjectAny(StreamerObjectAny),
    ObjectAnyPointer(StreamerObjectAnyPointer),
    Stl(StreamerSTL),
    Base(StreamerBase),
    Object(StreamerObject),
    ObjectPointer(StreamerObjectPointer),
}

impl TryFrom<Box<dyn FactoryItemRead>> for Streamer {
    // TODO: change to rdict specific error
    type Error = crate::rbytes::Error;

    fn try_from(value: Box<dyn FactoryItemRead>) -> Result<Self, Self::Error> {
        // Capture the class name before the value is moved by the downcast so
        // the error message can report which factory object failed to
        // downcast (a class-name/variant mismatch would otherwise panic).
        let class = value.class().to_string();
        let ret = match value.class() {
            "TStreamerBasicType" => Streamer::BasicType(
                *value
                    .downcast::<StreamerBasicType>()
                    .map_err(|_| downcast_err(&class))?,
            ),
            "TStreamerString" => Streamer::String(
                *value
                    .downcast::<StreamerString>()
                    .map_err(|_| downcast_err(&class))?,
            ),
            "TStreamerSTL" => Streamer::Stl(
                *value
                    .downcast::<StreamerSTL>()
                    .map_err(|_| downcast_err(&class))?,
            ),
            "TStreamerBase" => Streamer::Base(
                *value
                    .downcast::<StreamerBase>()
                    .map_err(|_| downcast_err(&class))?,
            ),
            "TStreamerObject" => Streamer::Object(
                *value
                    .downcast::<StreamerObject>()
                    .map_err(|_| downcast_err(&class))?,
            ),
            "TStreamerObjectPointer" => Streamer::ObjectPointer(
                *value
                    .downcast::<StreamerObjectPointer>()
                    .map_err(|_| downcast_err(&class))?,
            ),
            "TStreamerSTLstring" => Streamer::STLstring(
                *value
                    .downcast::<StreamerSTLstring>()
                    .map_err(|_| downcast_err(&class))?,
            ),
            "TStreamerBasicPointer" => Streamer::BasicPointer(
                *value
                    .downcast::<StreamerBasicPointer>()
                    .map_err(|_| downcast_err(&class))?,
            ),
            "TStreamerObjectAny" => Streamer::ObjectAny(
                *value
                    .downcast::<StreamerObjectAny>()
                    .map_err(|_| downcast_err(&class))?,
            ),
            "TStreamerObjectAnyPointer" => Streamer::ObjectAnyPointer(
                *value
                    .downcast::<StreamerObjectAnyPointer>()
                    .map_err(|_| downcast_err(&class))?,
            ),
            _ => {
                return Err(Misc(format!(
                    "Unknow type or write code for {}",
                    value.class()
                )));
            }
        };
        Ok(ret)
    }
}

/// Error returned when a factory object reports a `TStreamer*` class name but
/// cannot be downcast to the matching oxyroot streamer variant.
fn downcast_err(class: &str) -> crate::rbytes::Error {
    Misc(format!("failed to downcast `{class}` factory object"))
}

impl Streamer {
    pub fn name(&self) -> &'_ str {
        match self {
            Streamer::String(a) => a.element.name(),
            Streamer::STLstring(a) => a.streamer_stl.element.name(),
            Streamer::BasicType(a) => a.element.name(),
            Streamer::BasicPointer(a) => a.element.name(),
            Streamer::ObjectAny(a) => a.element.name(),
            Streamer::ObjectAnyPointer(a) => a.element.name(),
            Streamer::Stl(a) => a.element.name(),
            Streamer::Base(a) => a.element.name(),
            Streamer::Object(a) => a.element.name(),
            Streamer::ObjectPointer(a) => a.element.name(),
        }
    }

    /// The streamer element of this `Streamer` (ROOT `TStreamerElement`),
    /// shared by every variant.
    pub fn element(&self) -> &StreamerElement {
        match self {
            Streamer::String(a) => &a.element,
            Streamer::STLstring(a) => &a.streamer_stl.element,
            Streamer::BasicType(a) => &a.element,
            Streamer::BasicPointer(a) => &a.element,
            Streamer::ObjectAny(a) => &a.element,
            Streamer::ObjectAnyPointer(a) => &a.element,
            Streamer::Stl(a) => &a.element,
            Streamer::Base(a) => &a.element,
            Streamer::Object(a) => &a.element,
            Streamer::ObjectPointer(a) => &a.element,
        }
    }

    pub fn item_type_name(&self) -> &str {
        self.element().ename.as_str()
    }
}

impl Marshaler for Streamer {
    fn marshal(&self, w: &mut WBuffer) -> crate::rbytes::Result<i64> {
        match self {
            Streamer::String(a) => a.marshal(w),
            Streamer::STLstring(a) => a.marshal(w),
            Streamer::BasicType(a) => a.marshal(w),
            Streamer::BasicPointer(a) => a.marshal(w),
            Streamer::ObjectAny(a) => a.marshal(w),
            Streamer::ObjectAnyPointer(a) => a.marshal(w),
            Streamer::Stl(a) => a.marshal(w),
            Streamer::Base(a) => a.marshal(w),
            Streamer::Object(a) => a.marshal(w),
            Streamer::ObjectPointer(a) => a.marshal(w),
        }
    }
}

impl Object for Streamer {
    fn class(&self) -> &'_ str {
        match self {
            Streamer::String(_) => "TStreamerString",
            Streamer::STLstring(_) => "TStreamerSTLstring",
            Streamer::BasicType(_) => "TStreamerBasicType",
            Streamer::BasicPointer(_) => "TStreamerBasicPointer",
            Streamer::ObjectAny(_) => "TStreamerObjectAny",
            Streamer::ObjectAnyPointer(_) => "TStreamerObjectAnyPointer",
            Streamer::Stl(_) => "TStreamerSTL",
            Streamer::Base(_) => "TStreamerBase",
            Streamer::Object(_) => "TStreamerObject",
            Streamer::ObjectPointer(_) => "TStreamerObjectPointer",
        }
    }
}

impl Named for Streamer {}

impl RVersioner for Streamer {
    /// ROOT `TStreamer*` class version of this streamer element.
    ///
    /// Mirrors ROOT 6.32.24: each `TStreamer*` subclass has its own
    /// `ClassDef` version (see `oxyroot/src/rvers.rs`). Note that
    /// `StreamerSTLstring` reports `rvers::STREAMER_STLSTRING` (the
    /// `TStreamerSTLstring` `ClassDef` version) and not the version of the
    /// wrapped `TStreamerSTL`.
    fn rversion(&self) -> i16 {
        match self {
            Streamer::String(a) => a.rversion(),
            // Deliberately NOT delegating to `StreamerSTL::rversion()`
            // (which reports the wrapped TStreamerSTL version 3): the
            // on-file version of a `TStreamerSTLstring` object is
            // `STREAMER_STLSTRING`.
            Streamer::STLstring(_) => rvers::STREAMER_STLSTRING,
            Streamer::BasicType(a) => a.rversion(),
            Streamer::BasicPointer(a) => a.rversion(),
            Streamer::ObjectAny(a) => a.rversion(),
            Streamer::ObjectAnyPointer(a) => a.rversion(),
            Streamer::Stl(a) => a.rversion(),
            Streamer::Base(a) => a.rversion(),
            Streamer::Object(a) => a.rversion(),
            Streamer::ObjectPointer(a) => a.rversion(),
        }
    }
}

#[derive(Default, Debug, Clone)]
pub struct Streamers {
    obj: rbase::Object,
    pub(crate) list: Vec<Streamer>,
    low: i32,
}

impl Object for Streamers {
    fn class(&self) -> &'_ str {
        "TObjArray"
    }
}

impl traits::Named for Streamers {
    fn name(&self) -> &'_ str {
        "TObjArray"
    }

    fn title(&self) -> &'_ str {
        "An array of objects"
    }
}

impl RVersioner for Streamers {
    fn rversion(&self) -> i16 {
        rvers::OBJ_ARRAY
    }
}

impl Marshaler for Streamers {
    fn marshal(&self, w: &mut WBuffer) -> crate::rbytes::Result<i64> {
        let len = w.len().saturating_sub(1);
        let beg = w.pos();
        trace!(";Streamers.marshal.a{beg}.beg:{}", beg);
        trace!(";Streamers.marshal.a{beg}.arr.len:{}", self.list.len());
        let hdr = w.write_header(self.class(), Self::rversion(self))?;
        w.write_object(&self.obj)?;

        w.write_string("")?;

        //trace!(";Streamers.marshal.buf.value:{:?}", w.p());

        w.write_i32(self.list.len().try_into()?)?;
        w.write_i32(self.low)?;
        //trace!(";Streamers.marshal.buf.value:{:?}", w.p());

        trace!(
            ";Streamers.marshal.before_write_array.buf.pos:{:?}",
            w.pos()
        );
        trace!(
            ";Streamers.marshal.before_write_array.buf.value:{:?}",
            &w.p()[len..]
        );

        for (i, obj) in self.list.iter().enumerate() {
            trace!(";Streamers.marshal.writing_array.buf.pos:{:?}", w.pos());
            trace!(
                ";Streamers.marshal.a{beg}.writing_array.{i}.pos:{}",
                w.pos()
            );
            w.write_object_any(obj, RefKey::Id(obj.element().id))?;
        }

        w.set_header(hdr)
    }
}

impl Streamers {
    pub fn push(&mut self, value: Streamer) {
        self.list.push(value);
    }

    pub fn get(&self, name: &str) -> Option<&Streamer> {
        self.list.iter().find(|&s| s.name() == name)
    }

    /// Return the streamer element stored at position `index`, or `None`
    /// when `index` is out of range.
    ///
    /// ROOT indexes streamer elements positionally by their serial number in
    /// the owning `TStreamerInfo` (`TStreamerInfo::GetElement(index)`, see
    /// `TStreamerElement.h` and `TBranchElement.cxx`). Unlike direct slice
    /// indexing, this never panics on an out-of-range index.
    pub(crate) fn get_by_index(&self, index: usize) -> Option<&Streamer> {
        self.list.get(index)
    }
}

#[derive(Default, Debug)]
pub struct StreamerInfo {
    named: rbase::Named,
    chksum: u32,
    clsver: i32,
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
            return Err(crate::rbytes::Error::VersionTooHigh {
                class: self.class().into(),
                version_read: hdr.vers,
                max_expected: rvers::STREAMER_INFO_MAX_READ,
            });
        }

        r.read_object(&mut self.named)?;

        self.chksum = r.read_u32()?;
        self.clsver = r.read_i32()?;

        let objs: Box<dyn FactoryItemRead> = r.read_object_any_into()?.ok_or_else(|| {
            Misc(format!(
                "TStreamerInfo `{}` has null fElements",
                self.named.name()
            ))
        })?;

        let objarr = *objs
            .downcast::<rcont::objarray::ReaderObjArray>()
            .map_err(|_| {
                Misc(format!(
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

pub(crate) struct Visitor<F>
where
    F: FnMut(i32, &Streamer),
{
    visited: Vec<usize>,
    f: F,
}

impl<F> Visitor<F>
where
    F: FnMut(i32, &Streamer),
{
    pub(crate) fn new(f: F) -> Self {
        Visitor {
            visited: Vec::new(),
            f,
        }
    }

    pub(crate) fn run(&mut self, depth: i32, si: &StreamerInfo) -> Result<(), Error> {
        if si.name() == "TArray" {
            trace!("dep");
        }
        trace!(";StreamerInfo.run.si.name:{} depth={} ", si.name(), depth,);
        for s in si.elems.list.iter() {
            trace!(
                ";StreamerInfo.run.for_loop.{}.name:{} depth={} ",
                si.name(),
                s.name(),
                depth,
            );

            self.visit(depth, s)?
        }
        Ok(())
    }

    pub(crate) fn visit(&mut self, depth: i32, se: &Streamer) -> Result<(), Error> {
        if depth >= 10 {
            return Err(Error::Unsupported(format!(
                "streamer visitor recursion depth limit ({depth}) exceeded for `{}`",
                se.name()
            )));
        }
        trace!(";StreamerInfo.visit.se.name:{} depth={} ", se.name(), depth,);
        if se.name() == "TArray" {
            trace!("de");
        }

        if self.visited.contains(&se.element().id) {
            trace!(
                ";StreamerInfo.visit.se.name:{} depth={}=visited",
                se.name(),
                depth,
            );

            return Ok(());
        }

        self.visited.push(se.element().id);

        (self.f)(depth, se);

        let name = se.name().to_string();
        let tname = se.element().ename.clone();
        if tname == "TVirtualIndex" || tname == "TVirtualIndex*" {
            return Ok(());
        }

        //

        match se {
            Streamer::String(_) => {}
            Streamer::STLstring(_) => {}
            Streamer::BasicType(_) => {}
            Streamer::BasicPointer(_) => {}
            Streamer::ObjectAny(se) => {
                let tname = &se.element.ename;
                // Lot 6a: a `TStreamerObjectAny` references a nested class
                // that may be user-defined and absent from the generated
                // streamer database. The tree writer registers every record
                // of a nested struct explicitly (see
                // `make_all_streamer_infos_for_marshaler_type`), and
                // `RootFile::find_deep_streamer` resolves ObjectAny
                // references on its own (with a graceful fallback), so the
                // visitor must not panic on an unknown class here: stop the
                // recursion instead.
                let si = match crate::rdict::streamers::db::try_streamer_info(tname, -1) {
                    Ok(si) => si,
                    Err(_) => return Ok(()),
                };
                self.run(depth + 1, &si)?
                // itt.push(Box::new(X));
            }
            Streamer::ObjectAnyPointer(se) => {
                let tname = se.element.ename.trim_end_matches('*');
                let si = match crate::rdict::streamers::db::try_streamer_info(tname, -1) {
                    Ok(si) => si,
                    Err(_) => return Ok(()),
                };
                self.run(depth + 1, &si)?
            }
            Streamer::Stl(stl) => {
                match &stl.vtype {
                    ESTLType::STLvector => {
                        let etn = se.item_type_name();
                        trace!(";StreamerInfo.visit.se.etn:{} {}", etn, depth);
                        // itt.push(Box::new(empty::<StreamerInfo>()));
                        // todo!("Streamer::Stl");
                    }
                    _ => {
                        return Err(Error::Unsupported(format!(
                            "unsupported STL container type {:?} in streamer `{}`",
                            stl.vtype,
                            se.name()
                        )));
                    }
                }
            }
            Streamer::Base(_se) => {
                // visited.push(name.to_string());
                let si = streamer_info(&name, -1)?;
                self.run(depth + 1, &si)?;
                // itt.push(Box::new());
            }
            Streamer::Object(se) => {
                let tname = &se.element.ename;
                // visited.push(tname.to_string());
                let si = streamer_info(tname, -1)?;
                self.run(depth + 1, &si)?;
                // itt.push(Box::new());
            }
            Streamer::ObjectPointer(se) => {
                let tname = se.element.ename.trim_end_matches('*');
                // visited.push(tname.to_string());
                let si = streamer_info(tname, -1)?;
                self.run(depth + 1, &si)?;
                // itt.push(Box::new());
            }
        }

        Ok(())
        // Ok(itt.into_iter().flatten())
    }
}

#[derive(Default, Debug)]
pub(crate) struct StreamerElement {
    pub(crate) named: rbase::Named,
    etype: rmeta::Enum,
    // element type
    /// size of element
    esize: i32,
    /// cumulative size of all array dims
    arr_len: i32,
    /// number of array dimensions
    arr_dim: i32,
    /// maximum array index for array dimension "dim"
    max_idx: [i32; 5],
    /// element offset in class
    _offset: i32,
    /// data type name of data member
    pub(crate) ename: String,
    /// minimum of data member if a range is specified [xmin.xmax.nbits]
    xmin: f64,
    /// maximum of data member if a range is specified [xmin.xmax.nbits]
    xmax: f64,
    /// conversion factor if a range is specified. factor = (1<<nbits/(xmax-xmin))
    factor: f64,
    id: usize,
}

impl Clone for StreamerElement {
    fn clone(&self) -> Self {
        StreamerElement {
            named: self.named.clone(),
            etype: self.etype.clone(),
            esize: self.esize,
            arr_len: self.arr_len,
            arr_dim: self.arr_dim,
            max_idx: self.max_idx,
            ename: self.ename.clone(),
            xmin: self.xmin,
            xmax: self.xmax,
            factor: self.factor,
            id: ID.fetch_add(1, std::sync::atomic::Ordering::SeqCst),
            ..Default::default()
        }
    }
}

impl StreamerElement {
    pub fn etype(&self) -> &rmeta::Enum {
        &self.etype
    }
    pub(crate) fn new(name: &str, etype: Enum, esize: i32, id: usize) -> Self {
        trace!(";StreamerElement.new.{}:call", name);
        //trace!(";StreamerElement.new.{}.etype:{:?}", name, etype);
        let mut s = StreamerElement::default();
        s.named = s.named.with_name(name.to_string());
        s.etype = etype;
        s.esize = esize;
        s.id = id;
        s
    }
}

impl traits::Object for StreamerElement {
    fn class(&self) -> &'_ str {
        "TStreamerElement"
    }
}

impl root::traits::Named for StreamerElement {
    fn name(&self) -> &'_ str {
        self.named.name()
    }

    fn title(&self) -> &'_ str {
        self.named.title()
    }
}

impl Unmarshaler for StreamerElement {
    fn unmarshal(&mut self, r: &mut RBuffer) -> crate::rbytes::Result<()> {
        let hdr = r.read_header(self.class())?;

        if hdr.vers > rvers::STREAMER_ELEMENT {
            return Err(crate::rbytes::Error::VersionTooHigh {
                class: self.class().into(),
                version_read: hdr.vers,
                max_expected: rvers::STREAMER_ELEMENT,
            });
        }

        r.read_object(&mut self.named)?;

        // = Enum::from_i32();

        // self.etype = num::FromPrimitive::from_i32(r.read_i32()?).unwrap();
        self.etype = Enum::from_i32(r.read_i32()?);

        self.esize = r.read_i32()?;
        self.arr_len = r.read_i32()?;
        self.arr_dim = r.read_i32()?;

        if hdr.vers == 1 {
            return Err(Misc(
                "TStreamerElement version 1 is not supported".to_string(),
            ));
        } else {
            r.read_array_i32(&mut self.max_idx)?;
        }

        self.ename = r.read_string()?.to_string();

        if let Enum::Named(EnumNamed::UChar) = &self.etype
            && (self.ename == "Bool_t" || self.ename == "bool")
        {
            self.etype = Enum::Named(EnumNamed::Bool);
        }

        match hdr.vers.cmp(&3) {
            Ordering::Less => {
                self.xmin = 0.;
                self.xmax = 0.;
                self.factor = 0.;
            }
            Ordering::Equal => {
                // ROOT 6.40.06 `TStreamerElement::Streamer` (`R__v == 3`,
                // core/meta/src/TStreamerElement.cxx): three consecutive
                // f64 values fXmin, fXmax, fFactor.
                self.xmin = r.read_f64()?;
                self.xmax = r.read_f64()?;
                self.factor = r.read_f64()?;
            }
            Ordering::Greater => {
                (self.xmin, self.xmax, self.factor) = streamer_types::get_range(self.title());
            }
        }

        r.check_header(&hdr)?;

        Ok(())

        // todo!()
    }
}

impl Marshaler for StreamerElement {
    fn marshal(&self, w: &mut WBuffer) -> rbytes::Result<i64> {
        let len = w.len().saturating_sub(1);
        let beg = w.pos();

        let etype_i32 = match self.etype {
            Enum::Named(EnumNamed::TNamed) => 0,
            Enum::Named(EnumNamed::TObject) => 0,
            _ => self.etype.to_i32(),
        };

        trace!(";StreamerElement.marshal.a{}.beg:{}", beg, beg);
        trace!(";StreamerElement.marshal.a{}.etype:{:?}", beg, self.etype);
        trace!(
            ";StreamerElement.marshal.a{}.etype_i32:{:?}",
            beg, etype_i32
        );
        trace!(";StreamerElement.marshal.a{}.ename:{:?}", beg, self.ename);
        trace!(
            ";StreamerElement.marshal.a{}.named.name:{:?}",
            beg,
            self.named.name()
        );
        trace!(
            ";StreamerElement.marshal.a{}.named.title:{:?}",
            beg,
            self.named.title()
        );
        trace!(
            ";StreamerElement.marshal.a{beg}.buf.value:{:?}",
            &w.p()[len..]
        );
        let hdr = w.write_header(self.class(), Self::rversion(self))?;
        trace!(
            ";StreamerElement.marshal.a{beg}.buf.len_after_hdr:{:?}",
            w.p()[len..].len()
        );
        trace!(
            ";StreamerElement.marshal.a{beg}.buf.value:{:?}",
            &w.p()[len..]
        );
        w.write_object(&self.named)?;
        trace!(
            ";StreamerElement.marshal.a{beg}.buf.len_after_named:{:?}",
            w.p()[len..].len()
        );
        trace!(
            ";StreamerElement.marshal.a{beg}.buf.value:{:?}",
            &w.p()[len..]
        );

        w.write_i32(etype_i32)?;
        w.write_i32(self.esize)?;
        trace!(
            ";StreamerElement.marshal.a{beg}.buf.value:{:?}",
            &w.p()[len..]
        );
        w.write_i32(self.arr_len)?;
        w.write_i32(self.arr_dim)?;
        trace!(
            ";StreamerElement.marshal.a{beg}.buf.value:{:?}",
            &w.p()[len..]
        );
        w.write_array_i32(&self.max_idx)?;
        trace!(
            ";StreamerElement.marshal.a{beg}.buf.value:{:?}",
            &w.p()[len..]
        );
        w.write_string(&self.ename)?;

        match self.rversion().cmp(&3) {
            Ordering::Less => {}
            Ordering::Equal => {
                w.write_f64(self.xmin)?;
                w.write_f64(self.xmax)?;
                w.write_f64(self.factor)?;
            }
            Ordering::Greater => {}
        }

        trace!(
            ";StreamerElement.marshal.a{beg}.buf.len_end:{:?}",
            w.p()[len..].len()
        );
        w.set_header(hdr)
    }
}

impl RVersioner for StreamerElement {
    fn rversion(&self) -> i16 {
        rvers::STREAMER_ELEMENT
    }
}

pub mod streamers;

mod checksum;
pub(crate) use checksum::set_streamer_info_checksum;

mod error;

use crate::rdict::streamers::db::{ID, streamer_info};
pub use error::Error;
use streamers::streamer_types;
use streamers::streamer_types::{
    StreamerBase, StreamerBasicPointer, StreamerBasicType, StreamerObject, StreamerObjectAny,
    StreamerObjectAnyPointer, StreamerObjectPointer, StreamerSTL, StreamerSTLstring,
    StreamerString,
};

#[cfg(test)]
mod tests {
    use crate::rbytes::RVersioner;
    use crate::rdict::streamers::streamer_types::{
        StreamerBase, StreamerBasicPointer, StreamerBasicType, StreamerObject, StreamerObjectAny,
        StreamerObjectPointer, StreamerSTL, StreamerSTLstring, StreamerString,
    };
    use crate::rdict::{Streamer, StreamerElement, StreamerInfo};
    use crate::rmeta::{Enum, EnumNamed};
    use crate::rvers;

    /// Build a `StreamerElement` for a streamer-variant test: name + type.
    fn element(name: &str, etype: Enum, esize: i32) -> StreamerElement {
        let mut element = StreamerElement::new(name, etype, esize, 0);
        element.ename = "x".to_string();
        element
    }

    /// `Streamer::rversion()` must return the exact `rvers::STREAMER_*`
    /// `ClassDef` version for every one of the 9 `Streamer` enum variants,
    /// without panicking. In particular `STLstring` reports
    /// `rvers::STREAMER_STLSTRING` (2) directly and NOT the version of the
    /// wrapped `TStreamerSTL` (3), which is the `TStreamerSTLstring`
    /// `ClassDef` version.
    #[test]
    fn rversion_matches_root_classdef_versions() {
        let string = Streamer::String(StreamerString {
            element: element("fS", Enum::Named(EnumNamed::TString), 4),
        });
        assert_eq!(string.rversion(), rvers::STREAMER_STRING);

        let stlstring = Streamer::STLstring(StreamerSTLstring {
            streamer_stl: StreamerSTL {
                element: element("v", Enum::Named(EnumNamed::Stl), 24),
                vtype: crate::rmeta::ESTLType::STLvector,
                ctype: Enum::Named(EnumNamed::Object),
            },
        });
        assert_eq!(stlstring.rversion(), rvers::STREAMER_STLSTRING);
        assert_ne!(stlstring.rversion(), rvers::STREAMER_STL);

        let basic = Streamer::BasicType(StreamerBasicType {
            element: element("fB", Enum::Named(EnumNamed::Int), 4),
        });
        assert_eq!(basic.rversion(), rvers::STREAMER_BASIC_TYPE);

        let basic_pointer = Streamer::BasicPointer(StreamerBasicPointer {
            element: element("fP", Enum::Named(EnumNamed::Counter), 4),
            cvers: 1,
            cname: "n".to_string(),
            ccls: "T".to_string(),
        });
        assert_eq!(basic_pointer.rversion(), rvers::STREAMER_BASIC_POINTER);

        let object_any = Streamer::ObjectAny(StreamerObjectAny {
            element: element("fA", Enum::Named(EnumNamed::Any), 8),
        });
        assert_eq!(object_any.rversion(), rvers::STREAMER_OBJECT_ANY);

        let stl = Streamer::Stl(StreamerSTL {
            element: element("v", Enum::Named(EnumNamed::Stl), 24),
            vtype: crate::rmeta::ESTLType::STLvector,
            ctype: Enum::Named(EnumNamed::Object),
        });
        assert_eq!(stl.rversion(), rvers::STREAMER_STL);

        let base = Streamer::Base(StreamerBase {
            element: element("TObject", Enum::Named(EnumNamed::Base), 0),
            vbase: 1,
        });
        assert_eq!(base.rversion(), rvers::STREAMER_BASE);

        let object = Streamer::Object(StreamerObject {
            element: element("fO", Enum::Named(EnumNamed::Object), 8),
        });
        assert_eq!(object.rversion(), rvers::STREAMER_OBJECT);

        let object_pointer = Streamer::ObjectPointer(StreamerObjectPointer {
            element: element("fOP", Enum::Named(EnumNamed::ObjectP), 8),
        });
        assert_eq!(object_pointer.rversion(), rvers::STREAMER_OBJECT_POINTER);
    }

    /// The 9 `rvers` constants are pairwise distinct except where ROOT
    /// reuses a version (STREAMER_BASE == STREAMER_STL == 3; the version-2
    /// family is intentionally shared by ROOT's `ClassDef` versions).
    #[test]
    fn stl_and_stlstring_versions_differ() {
        assert_eq!(rvers::STREAMER_BASE, 3);
        assert_eq!(rvers::STREAMER_STL, 3);
        assert_eq!(rvers::STREAMER_STLSTRING, 2);
        assert_eq!(rvers::STREAMER_STRING, 2);
        assert_ne!(rvers::STREAMER_STLSTRING, rvers::STREAMER_STL);
    }

    /// Write the on-disk `TStreamerInfo` payload (everything after the
    /// version header: TNamed, fCheckSum, fClassVersion, fElements) with the
    /// oxyroot writer, then patch the 2-byte version field at offset 6 to
    /// `vers` and return the full buffer. The byte count written by
    /// `set_header` covers the payload only, exactly like ROOT's
    /// `TBufferFile::WriteVersion` + `SetByteCount`.
    fn streamer_info_record(vers: i16) -> Vec<u8> {
        use crate::rbytes::Marshaler;

        let mut w = crate::rbytes::wbuffer::WBuffer::new(0);
        // Version header: 4 bytes of (patched-later) byte count + 2 bytes
        // of version. `marshal` writes the header itself; overwrite the
        // version bytes afterwards.
        let mut si = StreamerInfo::new("vector<int>", 9976712, 6);
        // Distinct, non-colliding ids: `StreamerInfo::marshal` registers the
        // fElements array under `RefKey::Id(self.id)` and `Streamers::marshal`
        // writes each element under `RefKey::Id(element.id)`; if both were 0
        // the element write would hit the `refs_p` entry of the array itself
        // and emit a forward reference instead of a new-class record (the
        // production path avoids this by assigning ids from the global atomic
        // `db::ID`, see `rdict/streamers/db.rs`).
        si.id = crate::rdict::streamers::db::ID.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        let mut elem = element("This", Enum::Named(EnumNamed::Stl), 24);
        elem.id = crate::rdict::streamers::db::ID.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        si.elems.push(Streamer::Stl(StreamerSTL {
            element: elem,
            vtype: crate::rmeta::ESTLType::STLvector,
            ctype: Enum::Named(EnumNamed::Object),
        }));
        si.marshal(&mut w).unwrap();
        let mut buf = w.buffer();
        // Bytes 4..6 hold the version (bytes 0..4 hold the byte count).
        buf[4..6].copy_from_slice(&(vers as u16).to_be_bytes());
        buf
    }

    /// `StreamerInfo::unmarshal` must accept version 9 (ROOT 6.32.24,
    /// `ClassDefOverride(TStreamerInfo, 9)`) and version 10 (ROOT 6.40.06,
    /// `ClassDefOverride(TStreamerInfo, 10)`), which share the exact same
    /// on-disk layout (TNamed, fCheckSum, fClassVersion, fElements — see
    /// `TStreamerInfo::Streamer` in both ROOT sources), and must validate
    /// the header byte count (`r.check_header`).
    #[test]
    fn streamer_info_unmarshal_accepts_v9_and_v10() {
        for vers in [rvers::STREAMER_INFO, rvers::STREAMER_INFO_MAX_READ] {
            let buf = streamer_info_record(vers);
            let mut r = crate::rbytes::rbuffer::RBuffer::new(&buf, 0);
            let mut si = StreamerInfo::default();
            crate::rbytes::Unmarshaler::unmarshal(&mut si, &mut r).unwrap();
            use crate::root::traits::Named;
            assert_eq!(si.name(), "vector<int>");
            assert_eq!(si.clsver(), 6);
            assert_eq!(si.chksum(), 9976712);
            assert_eq!(si.elems.list.len(), 1, "one streamer element");
            assert_eq!(r.pos() as usize, buf.len(), "all bytes consumed");
        }
    }

    /// A `TStreamerInfo` record at version 11 (beyond
    /// `rvers::STREAMER_INFO_MAX_READ`) must be rejected with
    /// `VersionTooHigh`, never silently misparsed.
    #[test]
    fn streamer_info_unmarshal_rejects_v11() {
        let buf = streamer_info_record(rvers::STREAMER_INFO_MAX_READ + 1);
        let mut r = crate::rbytes::rbuffer::RBuffer::new(&buf, 0);
        let mut si = StreamerInfo::default();
        let err = crate::rbytes::Unmarshaler::unmarshal(&mut si, &mut r).unwrap_err();
        match err {
            crate::rbytes::Error::VersionTooHigh {
                class,
                version_read,
                max_expected,
            } => {
                assert_eq!(class, "TStreamerInfo");
                assert_eq!(version_read, 11);
                assert_eq!(max_expected, rvers::STREAMER_INFO_MAX_READ);
            }
            other => panic!("expected VersionTooHigh, got {other:?}"),
        }
    }

    /// `StreamerInfo::marshal` must keep writing version 9
    /// (`rvers::STREAMER_INFO`), the ROOT 6.32.24 `ClassDef` version, so
    /// files written by oxyroot stay readable by ROOT 6.26-6.32 (and 6.40.06
    /// reads v9 cleanly too: the on-disk layout is unchanged since v2).
    #[test]
    fn streamer_info_marshal_writes_v9() {
        use crate::rbytes::Marshaler;

        let mut w = crate::rbytes::wbuffer::WBuffer::new(0);
        let si = StreamerInfo::new("vector<int>", 9976712, 6);
        si.marshal(&mut w).unwrap();
        let buf = w.buffer();
        assert_eq!(
            u16::from_be_bytes([buf[4], buf[5]]),
            rvers::STREAMER_INFO as u16,
            "written TStreamerInfo version must stay 9"
        );
    }

    /// `Streamer::try_from` must return `Err(rbytes::Error::Misc)` for a
    /// factory object whose class is not a `TStreamer*` variant (here a
    /// `TNamed`), never panic: the unknown-class arm reports the class name.
    #[test]
    fn streamer_try_from_unknown_class_returns_error() {
        let named: Box<dyn crate::rtypes::factory::FactoryItemRead> =
            Box::new(crate::rbase::Named::default());
        let err = Streamer::try_from(named).unwrap_err();
        match err {
            crate::rbytes::Error::Misc(msg) => {
                assert!(
                    msg.contains("TNamed"),
                    "error must report the unknown class, got `{msg}`"
                );
            }
            other => panic!("expected Misc error, got {other:?}"),
        }
    }

    /// A `TStreamerInfo` payload whose `fElements` object-any slot is a null
    /// pointer (`kNullTag`) must be rejected with `Err(rbytes::Error::Misc)`
    /// instead of panicking on the former `.expect("something is wrong")`.
    #[test]
    fn streamer_info_unmarshal_null_elements_returns_error() {
        use crate::root::traits::Object;

        // Write only the TStreamerInfo payload up to (and excluding)
        // fElements, then append a null-object-any tag (kNullTag = 0 with the
        // high byte count bit set, exactly what RBuffer::write_object_nil
        // emits for an object-any slot).
        let mut w = crate::rbytes::wbuffer::WBuffer::new(0);
        let mut si = StreamerInfo::new("Bad", 0, 0);
        si.id = crate::rdict::streamers::db::ID.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        let hdr = w
            .write_header(
                si.class(),
                <StreamerInfo as crate::rbytes::RVersioner>::rversion(&si),
            )
            .unwrap();
        w.write_object(&si.named).unwrap();
        w.write_u32(si.chksum).unwrap();
        w.write_i32(si.clsver).unwrap();
        w.write_object_nil().unwrap();
        w.set_header(hdr).unwrap();
        let buf = w.buffer();

        let mut r = crate::rbytes::rbuffer::RBuffer::new(&buf, 0);
        let mut si = StreamerInfo::default();
        let err = crate::rbytes::Unmarshaler::unmarshal(&mut si, &mut r).unwrap_err();
        match err {
            crate::rbytes::Error::Misc(msg) => {
                assert!(
                    msg.contains("null fElements"),
                    "error must report the null fElements, got `{msg}`"
                );
            }
            other => panic!("expected Misc error, got {other:?}"),
        }
    }

    /// `Visitor::visit` must return `Err(rdict::Error::Unsupported)` — never
    /// panic — both when the recursion depth limit is reached and when a
    /// `Streamer::Stl` carries a non-vector STL container type (`STLmap`).
    #[test]
    fn visitor_depth_limit_and_unsupported_stl_return_error() {
        // Depth limit: visit at depth == 10 must return Unsupported.
        let stl = Streamer::Stl(StreamerSTL {
            element: element("v", Enum::Named(EnumNamed::Stl), 24),
            vtype: crate::rmeta::ESTLType::STLvector,
            ctype: Enum::Named(EnumNamed::Object),
        });
        let mut visitor = crate::rdict::Visitor::new(|_depth, _se| {});
        let err = visitor.visit(10, &stl).unwrap_err();
        assert!(
            matches!(err, crate::rdict::Error::Unsupported(_)),
            "expected Unsupported at the depth limit, got {err:?}"
        );
        assert!(err.to_string().contains("depth limit"));

        // Unsupported STL container type: STLmap must return Unsupported.
        let stl_map = Streamer::Stl(StreamerSTL {
            element: element("m", Enum::Named(EnumNamed::Stl), 48),
            vtype: crate::rmeta::ESTLType::STLmap,
            ctype: Enum::Named(EnumNamed::Object),
        });
        let mut visitor = crate::rdict::Visitor::new(|_depth, _se| {});
        let err = visitor.visit(0, &stl_map).unwrap_err();
        assert!(
            matches!(err, crate::rdict::Error::Unsupported(_)),
            "expected Unsupported for STLmap, got {err:?}"
        );
        assert!(err.to_string().contains("STLmap"));
    }

    /// A `TStreamerElement` record at version 1 must be rejected with
    /// `Err(rbytes::Error::Misc)` (ROOT v1 uses `ReadStaticArray` for
    /// `fMaxIndex`, a different on-disk encoding) instead of panicking.
    #[test]
    fn streamer_element_unmarshal_v1_returns_error() {
        use crate::rbytes::Marshaler;

        // Marshal a version-4 element, then patch the version field to 1.
        let mut w = crate::rbytes::wbuffer::WBuffer::new(0);
        let elem = element("fI", Enum::Named(EnumNamed::Int), 4);
        elem.marshal(&mut w).unwrap();
        let mut buf = w.buffer();
        // Bytes 4..6 hold the version.
        buf[4..6].copy_from_slice(&1u16.to_be_bytes());

        let mut r = crate::rbytes::rbuffer::RBuffer::new(&buf, 0);
        let mut decoded = StreamerElement::default();
        let err = crate::rbytes::Unmarshaler::unmarshal(&mut decoded, &mut r).unwrap_err();
        match err {
            crate::rbytes::Error::Misc(msg) => {
                assert!(
                    msg.contains("version 1"),
                    "error must report the unsupported version 1, got `{msg}`"
                );
            }
            other => panic!("expected Misc error, got {other:?}"),
        }
    }

    /// A `TStreamerElement` record at version 3 must round-trip its
    /// `fXmin`/`fXmax`/`fFactor` range (three consecutive f64 values, see
    /// ROOT 6.40.06 `TStreamerElement::Streamer`), the unmarshal side being
    /// the exact inverse of the marshal side.
    #[test]
    fn streamer_element_unmarshal_v3_roundtrip() {
        use crate::rbytes::Marshaler;

        // Marshal at the default version (rvers::STREAMER_ELEMENT == 4),
        // which writes no range; patch the version down to 3 and append the
        // three f64 range values the v3 reader expects. The header byte
        // count (bytes 0..4, big-endian payload length) must be updated to
        // include the 24 appended bytes or `check_header` rejects the
        // truncated record.
        let mut w = crate::rbytes::wbuffer::WBuffer::new(0);
        let mut elem = element("fR", Enum::Named(EnumNamed::Float), 4);
        elem.named = elem.named.with_title(String::new());
        elem.marshal(&mut w).unwrap();
        let mut buf = w.buffer();
        buf[4..6].copy_from_slice(&3u16.to_be_bytes());
        let payload_len = u32::from_be_bytes([buf[0], buf[1], buf[2], buf[3]]) as usize + 24;
        buf[0..4].copy_from_slice(&(payload_len as u32).to_be_bytes());
        for v in [1.5f64, 9.25, 32.0] {
            buf.extend_from_slice(&v.to_be_bytes());
        }

        let mut r = crate::rbytes::rbuffer::RBuffer::new(&buf, 0);
        let mut decoded = StreamerElement::default();
        crate::rbytes::Unmarshaler::unmarshal(&mut decoded, &mut r).unwrap();
        assert_eq!(decoded.xmin, 1.5);
        assert_eq!(decoded.xmax, 9.25);
        assert_eq!(decoded.factor, 32.0);
        assert_eq!(r.pos() as usize, buf.len(), "all bytes consumed");
    }
}
