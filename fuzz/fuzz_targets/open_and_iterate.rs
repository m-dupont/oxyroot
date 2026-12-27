#![no_main]

use libfuzzer_sys::fuzz_target;
use oxyroot::RootFile;

/// Maximum number of entries pulled per branch to keep each fuzz iteration
/// fast and bounded.
const MAX_ENTRIES: usize = 1024;

fuzz_target!(|data: &[u8]| {
    let Ok(mut file) = RootFile::from_bytes(data.to_vec()) else {
        return;
    };
    let names: Vec<String> = file
        .keys()
        .into_iter()
        .map(|k| k.name().to_string())
        .collect();
    for name in names {
        let Ok(tree) = file.get_tree(&name) else {
            continue;
        };
        for branch in tree.branches() {
            if let Ok(iter) = branch.as_iter::<f64>() {
                for _ in iter.take(MAX_ENTRIES) {}
            }
            if let Ok(iter) = branch.as_iter::<i32>() {
                for _ in iter.take(MAX_ENTRIES) {}
            }
            if let Ok(iter) = branch.as_iter::<String>() {
                for _ in iter.take(MAX_ENTRIES) {}
            }
        }
    }
});
