//! Create a ZSTD-compressed `.root` file containing a `TTree` with scalar,
//! `String`, and `Vec<i32>` branches, then read it back and verify the values.

use oxyroot::{RootFile, WriterTree};

fn main() -> oxyroot::Result<()> {
    let path = std::env::temp_dir().join(format!(
        "oxyroot_example_write_tree_{}.root",
        std::process::id()
    ));

    {
        let mut file = RootFile::create(&path).expect("cannot create file");
        // Select ZSTD compression level 5 (0 = raw, 101..=109 = zlib, 201..=209 = LZMA, 401..=409 = LZ4).
        file.set_compression(505).expect("invalid compression");

        let mut tree = WriterTree::new("events");
        tree.new_branch("id", 0..5_i32);
        tree.new_branch("energy", (0..5).map(|i| i as f64 * 1.5));
        tree.new_branch("tag", (0..5).map(|i| format!("evt_{i}")));
        tree.new_branch("hits", (0..5).map(|i| vec![i, i * 2]));

        tree.write(&mut file).expect("cannot write tree");
        file.close().expect("cannot close file");
    }

    {
        let mut file = RootFile::open(&path).expect("cannot open written file");
        let tree = file.get_tree("events").expect("missing tree");
        tree.show();

        let ids: Vec<i32> = tree.branch("id").unwrap().as_iter::<i32>()?.collect();
        let tags: Vec<String> = tree.branch("tag").unwrap().as_iter::<String>()?.collect();
        let hits: Vec<Vec<i32>> = tree
            .branch("hits")
            .unwrap()
            .as_iter::<Vec<i32>>()?
            .collect();

        assert_eq!(ids, vec![0, 1, 2, 3, 4]);
        assert_eq!(tags, vec!["evt_0", "evt_1", "evt_2", "evt_3", "evt_4"]);
        assert_eq!(hits[3], vec![3, 6]);
        println!("Verified {} entries from {}", ids.len(), path.display());
    }

    let _ = std::fs::remove_file(&path);
    Ok(())
}
