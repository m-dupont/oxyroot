use oxyroot::ReadFromTree;

#[derive(ReadFromTree)]
struct Bad {
    #[oxyroot(does_not_exist = "x")]
    x: i32,
}
