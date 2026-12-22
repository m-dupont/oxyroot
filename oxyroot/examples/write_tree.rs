//! Create a ZSTD-compressed `.root` file containing a `TTree` with scalar,
//! `String`, and `Vec<i32>` branches, then read it back and verify the values.

use oxyroot::{Compression, RootFile, WriterTree};

fn main() -> oxyroot::Result<()> {
    let path = std::env::temp_dir().join(format!(
        "oxyroot_example_write_tree_{}.root",
        std::process::id()
    ));

    {
        let mut file = RootFile::create_with_compression(&path, Compression::Zstd(5))?;

        let mut tree = WriterTree::new("events");
        tree.new_branch("id", 0..5_i32);
        tree.new_branch("energy", (0..5).map(|i| i as f64 * 1.5));
        tree.new_branch("tag", (0..5).map(|i| format!("evt_{i}")));
        tree.new_branch("hits", (0..5).map(|i| vec![i, i * 2]));

        tree.write(&mut file)?;
        file.close()?;
    }

    {
        let mut file = RootFile::open(&path)?;
        assert_eq!(file.compression(), Some(Compression::Zstd(5)));
        let tree = file.get_tree("events")?;
        tree.show();

        let ids: Vec<i32> = tree
            .branch("id")
            .unwrap()
            .as_iter::<i32>()?
            .collect::<oxyroot::Result<Vec<_>>>()?;
        let tags: Vec<String> = tree
            .branch("tag")
            .unwrap()
            .as_iter::<String>()?
            .collect::<oxyroot::Result<Vec<_>>>()?;
        let hits: Vec<Vec<i32>> = tree
            .branch("hits")
            .unwrap()
            .as_iter::<Vec<i32>>()?
            .collect::<oxyroot::Result<Vec<_>>>()?;

        assert_eq!(ids, vec![0, 1, 2, 3, 4]);
        assert_eq!(tags, vec!["evt_0", "evt_1", "evt_2", "evt_3", "evt_4"]);
        assert_eq!(hits[3], vec![3, 6]);
        println!("Verified {} entries from {}", ids.len(), path.display());
    }

    let _ = std::fs::remove_file(&path);
    Ok(())
}
