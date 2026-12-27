use oxyroot::ReadFromTree;

#[derive(ReadFromTree)]
struct Bad(i32, f64);
