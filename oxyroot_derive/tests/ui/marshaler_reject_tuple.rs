// Must fail: tuple structs are not supported.
use oxyroot::Marshaler;

#[derive(Marshaler)]
struct Tuple(i32, i32);

fn main() {}