use oxyroot::WriteToTree;

#[derive(WriteToTree)]
struct Bad(i32, f64);
