use crate::rbase;
use crate::rbytes::rbuffer::RBuffer;
use crate::rbytes::wbuffer::{RefKey, WBuffer};
use crate::rbytes::{
    Marshaler, RVersioner, Unmarshaler, ensure_maximum_supported_version,
    ensure_minimum_supported_version,
};
use crate::root::traits;
use crate::root::traits::Object;
use crate::rvers;
use log::trace;

use crate::rtypes::factory::{Factory, FactoryBuilder, FactoryItemRead, FactoryItemWrite};

#[derive(Default)]
pub struct ReaderList {
    name: Option<String>,
    obj: rbase::Object,
    objs: Vec<Box<dyn FactoryItemRead>>,
}

#[derive(Default, Debug)]
pub struct WriterList<'a> {
    name: Option<String>,
    obj: rbase::Object,
    objs: Vec<(&'a dyn FactoryItemWrite, RefKey)>,
}

impl<'a> WriterList<'a> {
    pub fn new() -> Self {
        Self {
            objs: Vec::new(),
            ..Default::default()
        }
    }

    pub(crate) fn push(&mut self, obj: &'a dyn FactoryItemWrite, key: RefKey) {
        self.objs.push((obj, key));
    }
}

impl ReaderList {
    pub fn new() -> Self {
        Self {
            objs: Vec::new(),
            ..Default::default()
        }
    }

    pub fn len(&self) -> usize {
        self.objs.len()
    }

    pub fn is_empty(&self) -> bool {
        self.objs.is_empty()
    }

    pub fn remove(&mut self, i: usize) -> Box<dyn FactoryItemRead> {
        self.objs.remove(i)
    }

    /// Return the item at index `i`, downcast to `T`, or `None` when `i` is
    /// out of bounds or the item is not a `T`.
    pub fn get<T: 'static>(&self, i: usize) -> Option<&T> {
        self.objs.get(i).and_then(|o| o.downcast_ref::<T>().ok())
    }

    /// Return the item at index `i`, downcast to `T`.
    ///
    /// Prefer [`get`](#method.get) when the index or the item type may not
    /// match; this method is the panicking counterpart.
    ///
    /// # Panics
    ///
    /// Panics when `i` is out of bounds or the item at `i` is not a `T`;
    /// use [`get`](#method.get) for the non-panicking variant.
    #[cfg_attr(
        not(test),
        expect(
            clippy::expect_used,
            reason = "legacy panicking wrapper for ReaderList::at"
        )
    )]
    pub fn at<T: 'static>(&self, i: usize) -> &T {
        self.get(i)
            .expect("ReaderList::at: index out of bounds or item is not the requested type")
    }

    /// Unmarshal a `TList` while skipping any item whose class is not
    /// registered in `FACTORY` (e.g. `TF1` or `TPaveStats` inside `TH1::fFunctions`).
    pub(crate) fn unmarshal_tolerant(&mut self, r: &mut RBuffer) -> crate::rbytes::Result<()> {
        self.unmarshal_list_body(r, true)
    }

    fn unmarshal_list_body(
        &mut self,
        r: &mut RBuffer,
        skip_unknown: bool,
    ) -> crate::rbytes::Result<()> {
        let hdr = r.read_header(self.class())?;

        ensure_maximum_supported_version(hdr.vers, rvers::LIST, self.class())?;
        ensure_minimum_supported_version(hdr.vers, 3, self.class())?;

        r.read_object(&mut self.obj)?;

        self.name = Some(r.read_string()?.to_string());
        let size = r.read_i32()?;

        for _ in 0..size {
            let obj = if skip_unknown {
                r.read_object_any_or_skip()?
            } else {
                r.read_object_any_into()?
            };
            if let Some(obj) = obj {
                self.objs.push(obj);
            }

            let nch = r.read_u8()?;
            let nbig = if hdr.vers > 4 && nch == 255 {
                r.read_i32()? as usize
            } else {
                nch as usize
            };
            if nbig > 0 {
                let _opt = r.read_array_u8(nbig)?;
            }
        }

        r.check_header(&hdr)?;
        Ok(())
    }
}

impl traits::Object for ReaderList {
    fn class(&self) -> &'_ str {
        match &self.name {
            None => "TList",
            Some(s) => s,
        }
    }
}

impl traits::Object for WriterList<'_> {
    fn class(&self) -> &'_ str {
        match &self.name {
            None => "TList",
            Some(s) => s,
        }
    }
}

impl Unmarshaler for ReaderList {
    fn unmarshal(&mut self, r: &mut RBuffer) -> crate::rbytes::Result<()> {
        self.unmarshal_list_body(r, false)
    }
}

impl traits::Named for ReaderList {
    fn name(&self) -> &'_ str {
        match &self.name {
            None => "TList",
            Some(s) => s,
        }
    }

    fn title(&self) -> &'_ str {
        "Doubly linked list"
    }
}
impl traits::Named for WriterList<'_> {
    fn name(&self) -> &'_ str {
        match &self.name {
            None => "TList",
            Some(s) => s,
        }
    }

    fn title(&self) -> &'_ str {
        "Doubly linked list"
    }
}

// impl FactoryItem for LIST {}

impl FactoryBuilder for ReaderList {
    fn register(factory: &mut Factory) {
        let f = || {
            let v: ReaderList = ReaderList::new();
            let b: Box<dyn FactoryItemRead> = Box::new(v);
            b
        };

        factory.add("TList", f);
    }
}

fn marshal_list_body<'a, I>(
    class: &str,
    obj: &rbase::Object,
    name: Option<&String>,
    len: usize,
    items: I,
    w: &mut WBuffer,
) -> crate::rbytes::Result<i64>
where
    I: Iterator<Item = (&'a dyn FactoryItemWrite, RefKey)>,
{
    let beg = w.pos();
    let hdr = w.write_header(class, rvers::LIST)?;
    obj.marshal(w)?;
    w.write_string(name.map(String::as_str).unwrap_or(""))?;
    w.write_i32(len as i32)?;

    for (item, addr) in items {
        w.write_object_any(item, addr)?;
        w.write_string("")?;
    }

    w.set_header(hdr)?;
    Ok(w.pos() - beg)
}

impl Marshaler for WriterList<'_> {
    fn marshal(&self, w: &mut WBuffer) -> crate::rbytes::Result<i64> {
        trace!(";List.marshal.call.w.pos:{:?}", w.pos());
        marshal_list_body(
            self.class(),
            &self.obj,
            self.name.as_ref(),
            self.objs.len(),
            self.objs.iter().map(|&(o, k)| (o, k)),
            w,
        )
    }
}

/// Reader wrapper for ROOT's `THashList` (serialized identically to `TList`).
#[derive(Default)]
pub struct ReaderHashList(ReaderList);

impl ReaderHashList {
    pub fn new() -> Self {
        Self(ReaderList::new())
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    pub fn remove(&mut self, i: usize) -> Box<dyn FactoryItemRead> {
        self.0.remove(i)
    }
}

impl traits::Object for ReaderHashList {
    fn class(&self) -> &'_ str {
        "THashList"
    }
}

impl traits::Named for ReaderHashList {
    fn name(&self) -> &'_ str {
        self.0.name()
    }

    fn title(&self) -> &'_ str {
        "Doubly linked list with hashtable for lookup"
    }
}

impl Unmarshaler for ReaderHashList {
    fn unmarshal(&mut self, r: &mut RBuffer) -> crate::rbytes::Result<()> {
        self.0.unmarshal(r)
    }
}

impl FactoryBuilder for ReaderHashList {
    fn register(factory: &mut Factory) {
        let f = || {
            let v: ReaderHashList = ReaderHashList::new();
            let b: Box<dyn FactoryItemRead> = Box::new(v);
            b
        };

        factory.add("THashList", f);
    }
}

/// Writer wrapper for ROOT's `THashList` (serialized identically to `TList`),
/// owning boxed items so it satisfies `'static` for `FactoryItemWrite`.
#[derive(Default, Debug)]
pub struct WriterHashList {
    name: Option<String>,
    obj: rbase::Object,
    objs: Vec<(Box<dyn FactoryItemWrite>, RefKey)>,
}

impl WriterHashList {
    pub fn new() -> Self {
        Self::default()
    }

    pub(crate) fn push(&mut self, obj: Box<dyn FactoryItemWrite>, key: RefKey) {
        self.objs.push((obj, key));
    }
}

impl traits::Object for WriterHashList {
    fn class(&self) -> &'_ str {
        "THashList"
    }
}

impl traits::Named for WriterHashList {
    fn name(&self) -> &'_ str {
        match &self.name {
            None => "THashList",
            Some(s) => s,
        }
    }

    fn title(&self) -> &'_ str {
        "Doubly linked list with hashtable for lookup"
    }
}

impl RVersioner for WriterHashList {
    fn rversion(&self) -> i16 {
        rvers::HASH_LIST
    }
}

impl Marshaler for WriterHashList {
    fn marshal(&self, w: &mut WBuffer) -> crate::rbytes::Result<i64> {
        marshal_list_body(
            self.class(),
            &self.obj,
            self.name.as_ref(),
            self.objs.len(),
            self.objs.iter().map(|(o, k)| (o.as_ref(), *k)),
            w,
        )
    }
}
