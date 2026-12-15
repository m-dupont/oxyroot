// Must fail: array element types must be primitives.
use oxyroot::Marshaler;

#[derive(Marshaler)]
struct BadArray {
    v: [String; 2],
}

fn main() {}