// Must fail: a nested struct field whose type does not implement
// `oxyroot::Marshaler` is rejected by the trait bound (Lot 6a: plain
// path-typed fields implementing `Marshaler` are accepted as nested struct
// fields; anything else fails here).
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