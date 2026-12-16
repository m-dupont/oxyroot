// Must fail: `[Inner; N]` array elements must implement `oxyroot::Marshaler`
// (Lot 6b: fixed-size arrays of custom structs ARE supported, but only when
// the element type is a struct — here `Inner` deliberately does NOT derive
// `Marshaler`, so rustc rejects the generated `Marshaler` trait bound).
use oxyroot::Marshaler;

struct Inner {
    x: i32,
}

#[derive(Marshaler)]
struct BadArray {
    v: [Inner; 2],
}

fn main() {}