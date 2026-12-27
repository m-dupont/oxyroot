#![no_main]

use libfuzzer_sys::fuzz_target;
use oxyroot::{Branch, ReaderTree, RootFile};

/// Bounds to keep each fuzz iteration fast and immune to amplification loops.
const MAX_DEPTH: usize = 4;
const MAX_KEYS: usize = 32;
const MAX_BRANCHES: usize = 32;
const MAX_ENTRIES: usize = 256;
const MAX_BATCHES: usize = 8;

fn fuzz_branch(branch: &Branch) {
    if let Ok(iter) = branch.as_iter::<f64>() {
        for _ in iter.take(MAX_ENTRIES) {}
    }
    if let Ok(iter) = branch.as_iter::<i32>() {
        for _ in iter.take(MAX_ENTRIES) {}
    }
    if let Ok(iter) = branch.as_iter::<String>() {
        for _ in iter.take(MAX_ENTRIES) {}
    }
    if let Ok(iter) = branch.as_iter::<Vec<f64>>() {
        for _ in iter.take(MAX_ENTRIES) {}
    }
    if let Ok(iter) = branch.as_batch_iter::<f64>(64) {
        for _ in iter.take(MAX_BATCHES) {}
    }
    if let Ok(iter) = branch.as_jagged_iter::<f64>(64) {
        for _ in iter.take(MAX_BATCHES) {}
    }
    if let Ok(iter) = branch.as_string_batch_iter(64) {
        for _ in iter.take(MAX_BATCHES) {}
    }
    let entries = branch.entries().max(0) as u64;
    if let Ok(iter) = branch.as_iter_range::<f64>(0..64) {
        for _ in iter.take(MAX_ENTRIES) {}
    }
    let tail_start = entries.saturating_sub(32);
    if let Ok(iter) = branch.as_iter_range::<f64>(tail_start..entries) {
        for _ in iter.take(MAX_ENTRIES) {}
    }
    if let Ok(iter) = branch.as_par_iter::<f64>() {
        for _ in iter.take(MAX_ENTRIES) {}
    }
    if let Ok(iter) = branch.as_par_batch_iter::<f64>(64) {
        for _ in iter.take(MAX_BATCHES) {}
    }
}

fn fuzz_tree(tree: &ReaderTree) {
    let mut visited = 0usize;
    for branch in tree.branches() {
        if visited >= MAX_BRANCHES {
            break;
        }
        fuzz_branch(branch);
        visited += 1;
        for sub in branch.branches_r() {
            if visited >= MAX_BRANCHES {
                break;
            }
            fuzz_branch(sub);
            visited += 1;
        }
    }
}

fn fuzz_dir(file: &mut RootFile, path: &str, depth: usize) {
    if depth > MAX_DEPTH {
        return;
    }
    let keys = if path.is_empty() {
        file.keys()
    } else if let Ok(dir) = file.dir(path) {
        dir.keys()
    } else {
        return;
    };

    for key in keys.into_iter().take(MAX_KEYS) {
        let name = key.name().to_string();
        let full = if path.is_empty() {
            name.clone()
        } else {
            format!("{path}/{name}")
        };
        if let Ok(tree) = file.get_tree(&full) {
            fuzz_tree(&tree);
        } else if let Ok(h) = file.get_th1d(&full) {
            let nbins = h.nbins();
            if nbins > 0 {
                let _ = h.bin_content(0);
                let _ = h.bin_content(nbins - 1);
            }
            let _ = h.underflow();
            let _ = h.overflow();
            let _ = h.entries();
        } else {
            fuzz_dir(file, &full, depth + 1);
        }
    }
}

fuzz_target!(|data: &[u8]| {
    let Ok(mut file) = RootFile::from_bytes(data.to_vec()) else {
        return;
    };
    fuzz_dir(&mut file, "", 0);
});
