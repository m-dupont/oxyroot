// Must fail: String fields are not supported.
use oxyroot::Marshaler;

#[derive(Marshaler)]
struct HasString {
    a: i32,
    s: String,
}

fn main() {}