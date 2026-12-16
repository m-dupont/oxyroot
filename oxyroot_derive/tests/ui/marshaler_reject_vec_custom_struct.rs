// Must fail: Vec<CustomStruct> is not supported (only 1D Vec<T> of
// primitives or String).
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