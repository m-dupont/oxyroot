use env_logger::{Builder, Target, WriteStyle};
use oxyroot::RootFile;
use std::io::Write;

fn main() {
    Builder::new()
        .parse_default_env()
        // .filter(None, LevelFilter::Trace)
        .write_style(WriteStyle::Always)
        .format(|buf, record| {
            // let level = record.metadata().level().as_str().to_ascii_uppercase();
            // let file = record.file().unwrap_or("");
            // let line = record.line().unwrap_or(0);
            // let module = record.module_path().unwrap_or("");
            // let time = Local::now().format("%Y-%m-%dT%H:%M:%S");
            writeln!(buf, "{}", record.args())
        })
        .target(Target::Stdout)
        .init();

    let file = "/tmp/a.root";
    let tree = RootFile::open(file).unwrap().get_tree("tree").unwrap();
    let photon_e = tree
        .branch("vector_int32")
        .unwrap()
        .as_iter::<Vec<i32>>()
        .unwrap();
    let v = photon_e.collect::<oxyroot::Result<Vec<_>>>().unwrap();
    println!("{:?}", v.len());
    println!("{:?}", v);
    // assert_eq!(photon_e.count(), 2421);
}
