//! Write custom structs as unsplit (`splitlevel = 0`) `TBranchElement`
//! branches with generated `TStreamerInfo` metadata via `#[derive(Marshaler)]`.

use oxyroot::{Marshaler, Named, Object, RootFile, WriterTree};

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

fn main() {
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
        let mut file = RootFile::create(&path).expect("cannot create file");
        let mut tree = WriterTree::new("T");
        tree.new_branch("event", events.into_iter());
        tree.write(&mut file).expect("cannot write tree");
        file.close().expect("cannot close file");
    }

    {
        let mut file = RootFile::open(&path).expect("cannot open file");
        for key in file.keys() {
            println!("Key: {} ({})", key.name(), key.class());
        }
        let tree = file.get_tree("T").expect("missing tree");
        tree.show();
    }

    let _ = std::fs::remove_file(&path);
}
