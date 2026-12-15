// Must fail: unit structs are not supported.
use oxyroot::Marshaler;

#[derive(Marshaler)]
struct Unit;

fn main() {}