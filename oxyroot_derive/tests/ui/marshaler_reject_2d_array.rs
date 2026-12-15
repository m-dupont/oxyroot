// Must fail: 2D arrays are not supported.
use oxyroot::Marshaler;

#[derive(Marshaler)]
struct Has2DArray {
    m: [[f64; 3]; 2],
}

fn main() {}