// Must fail: &str is a reference type, not a String member; the diagnostic
// must mention the supported `String` alternative.
use oxyroot::Marshaler;

#[derive(Marshaler)]
struct HasStrRef {
    r: &'static str,
}

fn main() {}