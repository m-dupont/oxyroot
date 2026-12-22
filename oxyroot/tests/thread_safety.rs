use oxyroot::rcont::ReaderList;
use oxyroot::{Branch, Compression, ReaderTree, RootFile, WriterTree};

fn assert_send<T: Send>() {}
fn assert_sync<T: Sync>() {}

#[test]
fn core_reader_types_are_send_and_sync() {
    assert_send::<RootFile>();
    assert_sync::<RootFile>();

    assert_send::<ReaderTree>();
    assert_sync::<ReaderTree>();

    assert_send::<ReaderList>();
    assert_sync::<ReaderList>();

    assert_send::<Branch>();
    assert_sync::<Branch>();
}

#[test]
fn concurrent_branch_reads_match_sequential() {
    let path = std::env::temp_dir().join(format!(
        "oxyroot_concurrent_reads_{}.root",
        std::process::id()
    ));
    let _ = std::fs::remove_file(&path);

    let n = 500_usize;
    let expected_i32: Vec<i32> = (0..n).map(|i| i as i32 * 3 - 7).collect();
    let expected_f64: Vec<f64> = (0..n).map(|i| i as f64 * 0.25 + 1.5).collect();
    let expected_str: Vec<String> = (0..n).map(|i| format!("row_{i}")).collect();

    {
        let mut f = RootFile::create_with_compression(&path, Compression::Zlib(1))
            .expect("create temp root file");
        let mut tree = WriterTree::new("events");
        tree.new_branch("bi32", expected_i32.clone());
        tree.new_branch("bf64", expected_f64.clone());
        tree.new_branch("bstr", expected_str.clone());
        tree.write(&mut f).expect("write tree");
        f.finish().expect("finish file");
    }

    // File-backed (lock-free OS positional reads via std::fs::File).
    {
        let mut file = RootFile::open(&path).expect("open temp root file");
        let tree = file.get_tree("events").expect("get tree");

        let seq_i32: Vec<i32> = tree
            .branch("bi32")
            .unwrap()
            .as_iter()
            .unwrap()
            .collect::<oxyroot::Result<Vec<_>>>()
            .unwrap();
        let seq_f64: Vec<f64> = tree
            .branch("bf64")
            .unwrap()
            .as_iter()
            .unwrap()
            .collect::<oxyroot::Result<Vec<_>>>()
            .unwrap();
        let seq_str: Vec<String> = tree
            .branch("bstr")
            .unwrap()
            .as_iter()
            .unwrap()
            .collect::<oxyroot::Result<Vec<_>>>()
            .unwrap();

        assert_eq!(seq_i32, expected_i32);
        assert_eq!(seq_f64, expected_f64);
        assert_eq!(seq_str, expected_str);

        std::thread::scope(|s| {
            let h1 = s.spawn(|| -> Vec<i32> {
                tree.branch("bi32")
                    .unwrap()
                    .as_iter()
                    .unwrap()
                    .collect::<oxyroot::Result<Vec<_>>>()
                    .unwrap()
            });
            let h2 = s.spawn(|| -> Vec<f64> {
                tree.branch("bf64")
                    .unwrap()
                    .as_iter()
                    .unwrap()
                    .collect::<oxyroot::Result<Vec<_>>>()
                    .unwrap()
            });
            let h3 = s.spawn(|| -> Vec<String> {
                tree.branch("bstr")
                    .unwrap()
                    .as_iter()
                    .unwrap()
                    .collect::<oxyroot::Result<Vec<_>>>()
                    .unwrap()
            });
            let h4 = s.spawn(|| -> Vec<i32> {
                tree.branch("bi32")
                    .unwrap()
                    .as_iter()
                    .unwrap()
                    .collect::<oxyroot::Result<Vec<_>>>()
                    .unwrap()
            });

            assert_eq!(h1.join().unwrap(), seq_i32);
            assert_eq!(h2.join().unwrap(), seq_f64);
            assert_eq!(h3.join().unwrap(), seq_str);
            assert_eq!(h4.join().unwrap(), seq_i32);
        });
    }

    // Byte-backed (lock-free BytesReadAt).
    {
        let raw = std::fs::read(&path).expect("read temp root file");
        let mut file = RootFile::from_bytes(raw).expect("open from_bytes");
        let tree = file.get_tree("events").expect("get tree");

        std::thread::scope(|s| {
            let h1 = s.spawn(|| -> Vec<i32> {
                tree.branch("bi32")
                    .unwrap()
                    .as_iter()
                    .unwrap()
                    .collect::<oxyroot::Result<Vec<_>>>()
                    .unwrap()
            });
            let h2 = s.spawn(|| -> Vec<f64> {
                tree.branch("bf64")
                    .unwrap()
                    .as_iter()
                    .unwrap()
                    .collect::<oxyroot::Result<Vec<_>>>()
                    .unwrap()
            });
            let h3 = s.spawn(|| -> Vec<String> {
                tree.branch("bstr")
                    .unwrap()
                    .as_iter()
                    .unwrap()
                    .collect::<oxyroot::Result<Vec<_>>>()
                    .unwrap()
            });

            assert_eq!(h1.join().unwrap(), expected_i32);
            assert_eq!(h2.join().unwrap(), expected_f64);
            assert_eq!(h3.join().unwrap(), expected_str);
        });
    }

    // Generic Read + Seek + Send (MutexReadAt).
    {
        let raw = std::fs::read(&path).expect("read temp root file");
        let mut file = RootFile::from_reader(std::io::Cursor::new(raw)).expect("open from_reader");
        let tree = file.get_tree("events").expect("get tree");

        std::thread::scope(|s| {
            let h1 = s.spawn(|| -> Vec<i32> {
                tree.branch("bi32")
                    .unwrap()
                    .as_iter()
                    .unwrap()
                    .collect::<oxyroot::Result<Vec<_>>>()
                    .unwrap()
            });
            let h2 = s.spawn(|| -> Vec<f64> {
                tree.branch("bf64")
                    .unwrap()
                    .as_iter()
                    .unwrap()
                    .collect::<oxyroot::Result<Vec<_>>>()
                    .unwrap()
            });

            assert_eq!(h1.join().unwrap(), expected_i32);
            assert_eq!(h2.join().unwrap(), expected_f64);
        });
    }

    let _ = std::fs::remove_file(&path);
}
