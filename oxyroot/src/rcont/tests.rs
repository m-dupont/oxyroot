//! Unit tests of the `rcont` container accessors.

use crate::rbytes::rbuffer::RBuffer;
use crate::rbytes::wbuffer::{RefKey, WBuffer};
use crate::rbytes::{Marshaler, Unmarshaler};
use crate::rcont::list::{ReaderList, WriterList};
use crate::rdict::streamers::db::ID;
use std::sync::atomic::Ordering;

/// Build a `TList` stream through the crate's own [`WriterList`]: one item
/// per entry, all of the same marshalled type.
fn list_bytes(obj: &impl crate::rtypes::factory::FactoryItemWrite, count: i32) -> Vec<u8> {
    let mut w = WriterList::new();
    for _ in 0..count {
        let key = RefKey::Id(ID.fetch_add(1, Ordering::SeqCst));
        w.push(obj, key);
    }
    let mut wbuf = WBuffer::new(0);
    w.marshal(&mut wbuf).unwrap();
    wbuf.buffer()
}

/// `ReaderList::get` returns `Some(&T)` for a valid index and type.
#[test]
fn reader_list_get_valid() {
    let obj = crate::rbase::TObjString::new("hello");
    let bytes = list_bytes(&obj, 2);
    let mut r = RBuffer::new(&bytes, 0);
    let mut list = ReaderList::default();
    list.unmarshal(&mut r).unwrap();
    assert_eq!(list.len(), 2);

    let got = list.get::<crate::rbase::TObjString>(0);
    assert!(got.is_some());
    assert_eq!(got.unwrap().as_str(), "hello");
}

/// `ReaderList::get` returns `None` for a wrong type downcast.
#[test]
fn reader_list_get_wrong_type() {
    let obj = crate::rbase::TObjString::new("hello");
    let bytes = list_bytes(&obj, 1);
    let mut r = RBuffer::new(&bytes, 0);
    let mut list = ReaderList::default();
    list.unmarshal(&mut r).unwrap();

    // The stored item is a TObjString, not a TMap.
    assert!(list.get::<crate::rcont::TMap>(0).is_none());
}

/// `ReaderList::get` returns `None` for an out-of-bounds index.
#[test]
fn reader_list_get_oob() {
    let obj = crate::rbase::TObjString::new("hello");
    let bytes = list_bytes(&obj, 1);
    let mut r = RBuffer::new(&bytes, 0);
    let mut list = ReaderList::default();
    list.unmarshal(&mut r).unwrap();

    assert!(list.get::<crate::rbase::TObjString>(1).is_none());
    assert!(list.get::<crate::rbase::TObjString>(usize::MAX).is_none());
}
