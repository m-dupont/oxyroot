use oxyroot::ReadFromTree;

#[derive(ReadFromTree)]
union Bad {
    a: i32,
    b: f32,
}
