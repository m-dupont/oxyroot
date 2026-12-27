use oxyroot::ReadFromTree;

#[derive(ReadFromTree)]
enum Bad {
    A,
    B(i32),
}
