// Must fail: unknown `#[oxyroot(...)]` keys are rejected.
use oxyroot::Marshaler;

#[derive(Marshaler)]
#[oxyroot(bogus_key = "x")]
struct UnknownKey {
    a: i32,
}

fn main() {}