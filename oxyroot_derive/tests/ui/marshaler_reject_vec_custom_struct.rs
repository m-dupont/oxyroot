// Must fail: `Vec<Inner>` elements must implement `oxyroot::Marshaler`
// (Lot 6b: vectors of custom structs ARE supported, but only when the
// element type is a struct — here `Inner` deliberately does NOT derive
// `Marshaler`, so rustc rejects the generated `Marshaler` trait bound).
use oxyroot::Marshaler;

struct Inner {
    x: i32,
}

#[derive(Marshaler)]
struct HasVecOfStruct {
    a: i32,
    v: Vec<Inner>,
}

fn main() {}