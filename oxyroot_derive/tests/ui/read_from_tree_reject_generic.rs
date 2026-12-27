use oxyroot::ReadFromTree;

#[derive(ReadFromTree)]
struct Bad<T> {
    x: T,
}
