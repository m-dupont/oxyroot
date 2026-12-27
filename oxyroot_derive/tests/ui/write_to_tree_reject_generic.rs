use oxyroot::WriteToTree;

#[derive(WriteToTree)]
struct Bad<T> {
    x: T,
}
