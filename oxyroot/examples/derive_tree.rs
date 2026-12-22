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

fn main() -> oxyroot::Result<()> {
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
        let mut file = RootFile::create(&path)?;
        let mut tree = WriterTree::new("particles");
        Particle::to_tree(input, &mut tree)?;
        tree.write(&mut file)?;
        file.close()?;
    }

    {
        let mut file = RootFile::open(&path)?;
        let tree = file.get_tree("particles")?;
        tree.show();

        let read_back: Vec<ParticleView> =
            ParticleView::from_tree(&tree)?.collect::<oxyroot::Result<Vec<_>>>()?;
        assert_eq!(read_back.len(), 2);
        assert_eq!(read_back[0].pdg_code, 11);
        assert_eq!(read_back[1].pdg_code, -13);
        println!("Read back particles: {read_back:?}");
    }

    let _ = std::fs::remove_file(&path);
    Ok(())
}
