// Must fail: generic structs are not supported.
use oxyroot::Marshaler;

#[derive(Marshaler)]
struct Generic<T> {
    a: T,
}

fn main() {}