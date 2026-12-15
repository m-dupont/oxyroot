// Must fail: nested structs are not supported.
use oxyroot::Marshaler;

struct Inner {
    x: i32,
}

#[derive(Marshaler)]
struct HasNested {
    a: i32,
    inner: Inner,
}

fn main() {}