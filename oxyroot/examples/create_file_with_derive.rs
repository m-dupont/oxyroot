use oxyroot::{DynamicTreeFiller, RootFile};

fn main() -> anyhow::Result<()> {
    let path = "/tmp/a.root";
    let mut f = RootFile::create(path)?;
    let mut filler = DynamicTreeFiller::new(&mut f, "tree")?;

    let col_a = filler.add_column::<i32>("a")?;
    let col_x = filler.add_column::<f64>("x")?;

    for i in 0..10_i32 {
        filler.push(col_a, &i)?;
        filler.push(col_x, &(f64::from(i) * 0.5))?;
        filler.end_row()?;
    }

    filler.finish()?;
    f.close()?;
    Ok(())
}
