// use env_logger::{Builder, Target, WriteStyle};
use oxyroot::ReadFromTree;
use oxyroot::RootFile;

#[derive(Debug, ReadFromTree)]
struct Point {
    x: i32,
    y: i32,
}

#[derive(Debug, ReadFromTree)]
struct TwoPoints {
    p1: Point,
    p2: Point,
}

fn main() -> anyhow::Result<()> {
    let file = "test_suite/create_root_files_with_root/t04_04_write_twopoints.root";
    let tree = RootFile::open(file).unwrap().get_tree("myTree")?;
    // let mut Photon_E = tree.branch("branch1.").unwrap().as_iter::<String>()?;

    let v = TwoPoints::from_tree(&tree)?.collect::<oxyroot::Result<Vec<_>>>()?;
    println!("{:?}", v.len());
    for (i, vv) in v.iter().enumerate() {
        // Fields are read here so the compiler sees them as used (the derive
        // macro only generates construction code for them).
        let p1 = &vv.p1;
        let p2 = &vv.p2;
        println!("{i} -> p1 = ({}, {}) p2 = ({}, {})", p1.x, p1.y, p2.x, p2.y);
    }

    Ok(())
    // assert_eq!(Photon_E.count(), 2421);
}
