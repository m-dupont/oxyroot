// Must fail: nested Vec<Vec<T>> is not supported (only 1D Vec<T>).
use oxyroot::Marshaler;

#[derive(Marshaler)]
struct HasVecOfVec {
    a: i32,
    v: Vec<Vec<i32>>,
}

fn main() {}