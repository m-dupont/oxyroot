//! Write custom structs as unsplit (`splitlevel = 0`) `TBranchElement`
//! branches with generated `TStreamerInfo` metadata via `#[derive(Marshaler)]`.
//!
//! `WriterTree::new_branch` splits splittable custom structs at
//! `DEFAULT_SPLIT_LEVEL` (`99`) by default, so this unsplit-layout example
//! forces the explicit opt-out with `new_branch_with_split(..., 0)`.

use oxyroot::{Marshaler, RootFile, WriterTree};

#[derive(Marshaler)]
#[oxyroot(class_name = "Vertex")]
struct Vertex {
    x: f64,
    y: f64,
    z: f64,
}

#[derive(Marshaler)]
#[oxyroot(class_name = "RecoEvent")]
struct RecoEvent {
    id: i32,
    label: String,
    momentum: [f32; 3],
    #[oxyroot(rename = "trackPt")]
    track_pt: Vec<f32>,
    primary_vertex: Vertex,
}

fn main() -> oxyroot::Result<()> {
    let path = std::env::temp_dir().join(format!(
        "oxyroot_example_marshaler_{}.root",
        std::process::id()
    ));

    let events = vec![
        RecoEvent {
            id: 1,
            label: "signal".to_string(),
            momentum: [1.0, 2.0, 3.0],
            track_pt: vec![12.5, 8.2],
            primary_vertex: Vertex {
                x: 0.1,
                y: -0.2,
                z: 4.5,
            },
        },
        RecoEvent {
            id: 2,
            label: "background".to_string(),
            momentum: [0.5, -1.0, 0.25],
            track_pt: vec![3.1],
            primary_vertex: Vertex {
                x: 0.0,
                y: 0.0,
                z: -1.0,
            },
        },
    ];

    {
        let mut file = RootFile::create(&path)?;
        let mut tree = WriterTree::new("T");
        tree.new_branch_with_split("event", events, 0)?;
        tree.write(&mut file)?;
        file.close()?;
    }

    {
        let mut file = RootFile::open(&path)?;
        for key in file.keys() {
            println!("Key: {} ({})", key.name(), key.class());
        }
        let tree = file.get_tree("T")?;
        tree.show();
    }

    let _ = std::fs::remove_file(&path);
    Ok(())
}
