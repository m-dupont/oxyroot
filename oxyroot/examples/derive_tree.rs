//! Round-trip a Rust struct across multiple `TTree` branches using
//! `#[derive(WriteToTree)]` and `#[derive(ReadFromTree)]` (with
//! `#[oxyroot(rename = "...")]` on read).

use oxyroot::{ReadFromTree, RootFile, WriteToTree, WriterTree};

#[derive(WriteToTree)]
struct Particle {
    px: f64,
    py: f64,
    pdg: i32,
}

#[derive(Debug, PartialEq, ReadFromTree)]
struct ParticleView {
    px: f64,
    py: f64,
    #[oxyroot(rename = "pdg")]
    pdg_code: i32,
}

fn main() {
    let path = std::env::temp_dir().join(format!(
        "oxyroot_example_derive_tree_{}.root",
        std::process::id()
    ));

    let input = vec![
        Particle {
            px: 1.25,
            py: -0.5,
            pdg: 11,
        },
        Particle {
            px: -2.0,
            py: 3.5,
            pdg: -13,
        },
    ];

    {
        let mut file = RootFile::create(&path).expect("cannot create file");
        let mut tree = WriterTree::new("particles");
        Particle::to_tree(input.into_iter(), &mut tree).expect("cannot bind branches");
        tree.write(&mut file).expect("cannot write tree");
        file.close().expect("cannot close file");
    }

    {
        let mut file = RootFile::open(&path).expect("cannot open file");
        let tree = file.get_tree("particles").expect("missing tree");
        tree.show();

        let read_back: Vec<ParticleView> = ParticleView::from_tree(&tree)
            .expect("cannot read particles")
            .collect();
        assert_eq!(read_back.len(), 2);
        assert_eq!(read_back[0].pdg_code, 11);
        assert_eq!(read_back[1].pdg_code, -13);
        println!("Read back particles: {read_back:?}");
    }

    let _ = std::fs::remove_file(&path);
}
