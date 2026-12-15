// Must fail: Vec fields are not supported.
use oxyroot::Marshaler;

#[derive(Marshaler)]
struct HasVec {
    a: i32,
    v: Vec<i32>,
}

fn main() {}