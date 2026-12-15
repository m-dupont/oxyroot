// Must fail: enums are not supported.
use oxyroot::Marshaler;

#[derive(Marshaler)]
enum Rejected {
    A(i32),
}

fn main() {}