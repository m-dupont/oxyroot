use oxyroot::WriteToTree;

#[derive(WriteToTree)]
enum Bad {
    A,
    B(i32),
}
