use oxyroot::ReadFromTree;

#[derive(ReadFromTree)]
struct Bad {
    #[oxyroot(slicable = "not a type !!")]
    pts: Vec<i32>,
}
