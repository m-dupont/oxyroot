#![cfg(feature = "derive")]

use oxyroot::{Chain, Compression, ReadFromTree, RootFile, WriterTree};
use std::path::PathBuf;

#[derive(Debug, PartialEq, ReadFromTree)]
struct Inner {
    a: i32,
    b: f64,
}

#[derive(Debug, PartialEq, ReadFromTree)]
struct Event {
    id: i32,
    label: String,
    inner: Inner,
}

struct TempFiles(Vec<PathBuf>);

impl TempFiles {
    fn new() -> Self {
        Self(Vec::new())
    }

    fn path(&mut self, tag: &str) -> PathBuf {
        let p = std::env::temp_dir().join(format!(
            "oxyroot_chain_range_test_{tag}_{}.root",
            std::process::id()
        ));
        let _ = std::fs::remove_file(&p);
        self.0.push(p.clone());
        p
    }
}

impl Drop for TempFiles {
    fn drop(&mut self) {
        for p in &self.0 {
            let _ = std::fs::remove_file(p);
        }
    }
}

fn make_events(range: std::ops::Range<i32>) -> Vec<Event> {
    range
        .map(|i| Event {
            id: i,
            label: format!("evt_{i}"),
            inner: Inner {
                a: i * 10,
                b: f64::from(i) * 0.5,
            },
        })
        .collect()
}

fn write_events_file(path: &PathBuf, events: &[Event]) {
    let mut f = RootFile::create_with_compression(path, Compression::None).expect("create");
    let mut tree = WriterTree::new("events");
    tree.set_basket_size(512);
    tree.new_branch("id", events.iter().map(|e| e.id));
    tree.new_branch("label", events.iter().map(|e| e.label.clone()));
    tree.new_branch("inner.a", events.iter().map(|e| e.inner.a));
    tree.new_branch("inner.b", events.iter().map(|e| e.inner.b));
    tree.write(&mut f).expect("write");
    f.finish().expect("finish");
}

#[test]
fn read_from_tree_range_nested_struct_and_bounds() {
    let mut tmp = TempFiles::new();
    let path = tmp.path("single");
    let expected = make_events(0..300);
    write_events_file(&path, &expected);

    let mut file = RootFile::open(&path).expect("open");
    let tree = file.get_tree("events").expect("tree");

    let mid: Vec<Event> = Event::from_tree_range(&tree, 120..185)
        .expect("range")
        .collect::<oxyroot::Result<_>>()
        .expect("collect");
    assert_eq!(mid, expected[120..185]);

    let tail: Vec<Event> = Event::from_tree_range(&tree, 290..999)
        .expect("tail")
        .collect::<oxyroot::Result<_>>()
        .expect("collect");
    assert_eq!(tail, expected[290..300]);

    let empty: Vec<Event> = Event::from_tree_range(&tree, 50..50)
        .expect("empty")
        .collect::<oxyroot::Result<_>>()
        .expect("collect");
    assert!(empty.is_empty());

    let past_end: Vec<Event> = Event::from_tree_range(&tree, 300..350)
        .expect("past_end")
        .collect::<oxyroot::Result<_>>()
        .expect("collect");
    assert!(past_end.is_empty());
}

#[test]
fn chain_iter_rows_and_range_across_files_with_empty_file() {
    let mut tmp = TempFiles::new();
    let f1 = tmp.path("c1");
    let f2 = tmp.path("c2_empty");
    let f3 = tmp.path("c3");

    let e1 = make_events(0..120);
    let e3 = make_events(120..260);
    write_events_file(&f1, &e1);
    write_events_file(&f2, &[]);
    write_events_file(&f3, &e3);

    let mut expected = e1;
    expected.extend(e3);

    let mut chain = Chain::new([&f1, &f2, &f3], "events");
    assert_eq!(chain.entries().expect("entries"), 260);

    let all: Vec<Event> = chain
        .iter_rows::<Event>()
        .expect("iter_rows")
        .collect::<oxyroot::Result<_>>()
        .expect("collect");
    assert_eq!(all, expected);

    let sliced: Vec<Event> = chain
        .iter_rows_range::<Event>(100..150)
        .expect("iter_rows_range")
        .collect::<oxyroot::Result<_>>()
        .expect("collect");
    assert_eq!(sliced, expected[100..150]);

    let skip_first: Vec<Event> = chain
        .iter_rows_range::<Event>(250..400)
        .expect("skip_first")
        .collect::<oxyroot::Result<_>>()
        .expect("collect");
    assert_eq!(skip_first, expected[250..260]);
}

#[derive(Debug, PartialEq, ReadFromTree)]
#[oxyroot(slicable)]
struct Point {
    x: i32,
    y: i32,
}

#[derive(Debug, PartialEq, ReadFromTree)]
struct SeveralPoints {
    #[oxyroot(slicable = "Point")]
    points: Vec<Point>,
}

#[test]
fn read_from_tree_range_slicable_struct() {
    let fixture = "../test_suite/create_root_files_with_root/t04_05_write_severalpoints.root";
    let mut file = RootFile::open(fixture).expect("open slicable fixture");
    let tree = file.get_tree("myTree").expect("myTree");
    let all: Vec<SeveralPoints> = SeveralPoints::from_tree(&tree)
        .expect("from_tree")
        .collect::<oxyroot::Result<_>>()
        .expect("collect");
    assert!(all.len() >= 3, "expected >= 3 entries, got {}", all.len());

    let start = 1_usize;
    let end = all.len().min(4);
    let sliced: Vec<SeveralPoints> =
        SeveralPoints::from_tree_range(&tree, start as u64..end as u64)
            .expect("from_tree_range")
            .collect::<oxyroot::Result<_>>()
            .expect("collect");
    assert_eq!(sliced, all[start..end]);
}
