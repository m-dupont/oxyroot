//! Write a flat custom struct as a split (columnar) `TBranchElement`
//! hierarchy with `WriterTree::new_branch_with_split` (Lot 7a): a parent
//! branch plus one child branch and independent baskets per field, matching
//! ROOT's own split output (verified against ROOT 6.32/6.40).

use oxyroot::{Marshaler, RootFile, WriterTree};

#[derive(Marshaler)]
struct FlatEvt {
    id: i32,
    energy: f32,
    pos: [f32; 3],
}

fn main() -> oxyroot::Result<()> {
    let path =
        std::env::temp_dir().join(format!("oxyroot_example_split_{}.root", std::process::id()));

    let events: Vec<FlatEvt> = (0..10)
        .map(|i| FlatEvt {
            id: i,
            energy: i as f32 * 0.5,
            pos: [i as f32, 2.0, 3.0],
        })
        .collect();

    {
        let mut file = RootFile::create(&path)?;
        let mut tree = WriterTree::new("T");
        // `split_level >= 1` writes one child branch per field; the children
        // are named `id`, `energy`, `pos[3]` (ROOT `Unroll` convention).
        // `split_level <= 0` would delegate to the unsplit `new_branch` path.
        tree.new_branch_with_split("evt", events, 1)?;
        tree.write(&mut file)?;
        file.close()?;
    }

    {
        let mut file = RootFile::open(&path)?;
        let tree = file.get_tree("T")?;
        tree.show();
        // Columnar access: each child is a regular branch.
        let ids: Vec<i32> = tree
            .branch("id")
            .unwrap()
            .as_iter::<i32>()
            .unwrap()
            .collect::<oxyroot::Result<Vec<_>>>()?;
        assert_eq!(ids.len(), 10);
        println!("first id = {}", ids[0]);
    }

    let _ = std::fs::remove_file(&path);
    Ok(())
}
