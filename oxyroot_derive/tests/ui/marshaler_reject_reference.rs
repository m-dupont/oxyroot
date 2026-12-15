// Must fail: reference fields are not allowed.
use oxyroot::Marshaler;

#[derive(Marshaler)]
struct HasRef {
    r: &'static i32,
}

fn main() {}