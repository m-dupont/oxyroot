use oxyroot::WriteToTree;

#[derive(WriteToTree)]
union Bad {
    a: i32,
    b: f32,
}
