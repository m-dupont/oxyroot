// Must fail: Vec<Vec<T>> is not supported (only 1D Vec<T> of primitives or
// String).
use oxyroot::Marshaler;

#[derive(Marshaler)]
struct HasVec {
    a: i32,
    v: Vec<Vec<i32>>,
}

fn main() {}