// Must fail: `[T; N]` fixed-size arrays are only supported for primitive T
// (Lot 6a: nested struct fields are plain path types, NOT array elements).
use oxyroot::Marshaler;

#[derive(Marshaler)]
struct Inner {
    x: i32,
}

#[derive(Marshaler)]
struct BadArray {
    v: [Inner; 2],
}

fn main() {}