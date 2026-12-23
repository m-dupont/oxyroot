use crate::Marshaler;
use crate::rbytes::Error;
use crate::rbytes::RVersioner;
use crate::rbytes::wbuffer::WBuffer;
use crate::rdict::StreamerElement;
use crate::rdict::streamers::streamer_types::{
    StreamerBase, StreamerBasicPointer, StreamerBasicType, StreamerObject, StreamerObjectAny,
    StreamerObjectAnyPointer, StreamerObjectPointer, StreamerSTL, StreamerSTLstring,
    StreamerString,
};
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
                return Err(Error::Format(format!(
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
    Error::Format(format!("failed to downcast `{class}` factory object"))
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
