use clap::Parser;
use oxyroot::{Directory, KeyInfo, RootFile};
use std::io::Write;
use std::path::PathBuf;

use env_logger::{Builder, Target, WriteStyle};

#[derive(Parser)]
#[command(version, about, long_about = None)]
struct Cli {
    /// Path to the file to list
    #[arg(short, long, value_name = "FILE")]
    file: PathBuf,
}

fn print_key(key: &KeyInfo, indent: usize) {
    let pad = "  ".repeat(indent);
    println!(
        "{pad}> {} name='{}' (title='{}')",
        key.class(),
        key.name(),
        key.title()
    );
}

fn list_dir(dir: &mut Directory<'_>, indent: usize) {
    let pad = "  ".repeat(indent);
    for k in dir.keys() {
        print_key(&k, indent);
        match k.class() {
            "TDirectoryFile" => {
                let mut sub = dir.dir(k.name()).expect("cannot open subdirectory");
                list_dir(&mut sub, indent + 1);
            }
            "TTree" => {
                println!("{pad}> Data in {}:", k.name());
                let tree = dir.get_tree(k.name()).unwrap();
                tree.show();
            }
            "TH1D" => {
                let hist = dir.get_th1d(k.name()).unwrap();
                let ax = hist.xaxis();
                println!(
                    "{pad}> TH1D '{}': nbins={}, range=[{}, {}], entries={}, mean={}, std_dev={}, integral={}",
                    hist.name(),
                    hist.nbins(),
                    ax.xmin(),
                    ax.xmax(),
                    hist.entries(),
                    hist.mean(),
                    hist.std_dev(),
                    hist.integral(),
                );
            }
            _ => {}
        }
    }
}

fn main() {
    Builder::new()
        .parse_default_env()
        .write_style(WriteStyle::Always)
        .format(|buf, record| writeln!(buf, "{}", record.args()))
        .target(Target::Stdout)
        .init();
    let cli = Cli::parse();
    println!("=== {:?} ===", cli.file);

    let file = cli.file.as_path();
    if !file.exists() {
        eprintln!("file {:?} does not exist", file);
        std::process::exit(1);
    }

    let mut f = RootFile::open(file).expect("Can not open file");
    for k in f.keys() {
        print_key(&k, 0);
        match k.class() {
            "TDirectoryFile" => {
                let mut sub = f.dir(k.name()).expect("cannot open subdirectory");
                list_dir(&mut sub, 1);
            }
            "TTree" => {
                println!("> Data in {}:", k.name());
                let tree = f.get_tree(k.name()).unwrap();
                tree.show();
            }
            "TH1D" => {
                let hist = f.get_th1d(k.name()).unwrap();
                let ax = hist.xaxis();
                println!(
                    "> TH1D '{}': nbins={}, range=[{}, {}], entries={}, mean={}, std_dev={}, integral={}",
                    hist.name(),
                    hist.nbins(),
                    ax.xmin(),
                    ax.xmax(),
                    hist.entries(),
                    hist.mean(),
                    hist.std_dev(),
                    hist.integral(),
                );
            }
            _ => {}
        }
    }
}
