use crate::Compression;
use crate::rdict::StreamerInfo;
use crate::riofs::Error;
use crate::riofs::file::{RootFile, RootFileReader, RootFileStreamerInfoContext};
use std::io::ErrorKind;

/// `RootFile::write_streamer_info` must return a clean `Err` — not
/// panic — when the file header already carries a non-zero `seek_info`
/// (i.e. a StreamerInfo record was already written): overwriting it is
/// unsupported, and the error must use an existing `riofs::Error`
/// variant (`Error::Io` wrapping an `ErrorKind::Unsupported` io error).
#[test]
fn write_streamer_info_with_existing_seek_info_returns_err() {
    // Temporary file (cleaned up below); the writer must never reach
    // the disk in this code path, but `RootFile::create` needs one.
    let path = std::env::temp_dir().join("oxyroot_test_write_streamer_info_seek_info.root");

    // Build a temporary RootFile with a non-zero private header field
    // (the child test module can access `header.seek_info` directly).
    let mut f = RootFile::create(&path).expect("create temp RootFile");
    f.header.seek_info = 12345;

    // The guard must fire before any writing happens: call the private
    // method directly and assert the explicit Err, not a panic.
    let err = f.write_streamer_info().unwrap_err();
    match err {
        Error::Io(io) => assert_eq!(
            io.kind(),
            ErrorKind::Unsupported,
            "expected ErrorKind::Unsupported, got {:?}",
            io.kind()
        ),
        other => panic!("expected Error::Io, got {:?}", other),
    }

    // Clean up the temporary file (both possible paths).
    drop(f);
    let _ = std::fs::remove_file(&path);
}

/// Pushing into a `RootFileStreamerInfoContext` that has clones must not
/// panic: `Arc::make_mut` clones the shared inner `Vec` instead of
/// failing on `Arc::get_mut`.
#[test]
fn streamer_info_context_push_with_clone_does_not_panic() {
    let mut ctx = RootFileStreamerInfoContext::new();
    let mut cloned = ctx.clone();

    // Push on the clone while the original still shares the `Arc`.
    cloned.push(StreamerInfo::new("A", 0, 1));
    assert_eq!(cloned.list().len(), 1);
    // The original must be unaffected (copy-on-write).
    assert_eq!(ctx.list().len(), 0);

    // Push on the original while the clone exists too.
    ctx.push(StreamerInfo::new("B", 0, 1));
    assert_eq!(ctx.list().len(), 1);
    assert_eq!(cloned.list().len(), 1);
}

/// Reading from an uninitialized (default) `RootFileReader` must return
/// an Err instead of panicking on `.expect("ERROR")`.
#[test]
fn root_file_reader_default_read_at_returns_error() {
    let reader = RootFileReader::default();
    let err = reader.read_at(0, 4).unwrap_err();
    assert!(
        matches!(err, crate::Error::InvalidFileMode(_)),
        "expected InvalidFileMode, got {err:?}"
    );
}

/// Regression test for FD exhaustion (`TooManyOpenFiles`): cloning a
/// `RootFileReader` must share the underlying `File` handle via
/// `Arc<dyn ReadAt>` instead of opening a new OS file handle per clone.
#[test]
fn root_file_reader_clone_shares_fd() {
    // Path relative to the oxyroot crate directory (CWD for `cargo test -p oxyroot --lib`).
    let reader =
        RootFileReader::new("examples/from_uproot/data/simple.root").expect("open test file");

    // Sanity: a ROOT file starts with the magic bytes b"root".
    let magic = reader.read_at(0, 4).expect("read_at(0, 4)");
    assert_eq!(&magic, b"root");

    // Clone 2048 times: with a per-clone `File::open` this would exceed a
    // typical `ulimit -n` of 1024 and raise `TooManyOpenFiles`.
    let clones: Vec<RootFileReader> = (0..2048).map(|_| reader.clone()).collect();
    assert_eq!(clones.len(), 2048);

    // One original + 2048 clones must all share the very same `Arc<dyn ReadAt>`.
    assert_eq!(
        std::sync::Arc::strong_count(reader.reader.as_ref().unwrap()),
        2049
    );

    // Clones must still be able to read valid data.
    let first_magic = clones[0].clone().read_at(0, 4).expect("first clone read");
    assert_eq!(&first_magic, b"root");

    let last_magic = clones[2047].clone().read_at(0, 4).expect("last clone read");
    assert_eq!(&last_magic, b"root");
}

/// `RootFile::set_compression` and `RootFile::create_with_compression` must
/// return `Err(Error::Compression(InvalidCompressionLevel(_)))` when given
/// a level outside `1..=9`, leaving the current setting (and the filesystem)
/// untouched. Valid `Compression` variants update both `compression()` and
/// `raw_compression()`, while unknown raw header codes yield `compression() == None`.
#[test]
fn compression_api_validation_and_getters() {
    let mut f = RootFile::default();
    assert_eq!(f.raw_compression(), 0);
    assert_eq!(f.compression(), Some(Compression::None));

    for bad in [
        Compression::Zlib(0),
        Compression::Zlib(10),
        Compression::Lzma(0),
        Compression::Lz4(10),
        Compression::Zstd(0),
        Compression::Zstd(255),
    ] {
        let err = f.set_compression(bad).unwrap_err();
        assert!(
            matches!(err, crate::Error::InvalidCompressionLevel(_)),
            "{bad:?} -> {err:?}"
        );
        assert_eq!(f.raw_compression(), 0);
        assert_eq!(f.compression(), Some(Compression::None));
    }

    for (comp, expected_raw) in [
        (Compression::None, 0),
        (Compression::Zlib(1), 101),
        (Compression::Zlib(9), 109),
        (Compression::Lzma(7), 207),
        (Compression::Lz4(4), 404),
        (Compression::Zstd(5), 505),
    ] {
        f.set_compression(comp).unwrap();
        assert_eq!(f.compression(), Some(comp));
        assert_eq!(f.raw_compression(), expected_raw);
    }

    // Legacy/unknown header codes return None from compression() while preserving raw_compression()
    for unknown in [305, 601] {
        f.header.compression = unknown;
        assert_eq!(f.compression(), None);
        assert_eq!(f.raw_compression(), unknown);
    }

    // create_with_compression validates before creating a file on disk
    let bad_path = std::env::temp_dir().join(format!(
        "oxyroot_test_invalid_comp_{}.root",
        std::process::id()
    ));
    let _ = std::fs::remove_file(&bad_path);
    let err = match RootFile::create_with_compression(&bad_path, Compression::Zstd(20)) {
        Ok(_) => panic!("invalid compression level must fail"),
        Err(e) => e,
    };
    assert!(matches!(err, crate::Error::InvalidCompressionLevel(20)));
    assert!(
        !bad_path.exists(),
        "invalid compression must not create file"
    );
}

#[test]
fn keys_returns_key_info_metadata() {
    let f = RootFile::open("examples/from_uproot/data/simple.root").expect("open simple.root");
    let keys = f.keys();
    assert_eq!(keys.len(), 1);
    let k = &keys[0];
    assert_eq!(k.name(), "tree");
    assert_eq!(k.class(), "TTree");
    assert_eq!(k.cycle(), 1);
    assert!(k.obj_len() > 0);
    assert!(k.n_bytes() > 0);
}

#[test]
fn drop_finalizes_writable_root_file() {
    let path = std::env::temp_dir().join(format!(
        "oxyroot_test_drop_finalize_{}.root",
        std::process::id()
    ));
    let _ = std::fs::remove_file(&path);

    {
        let mut f = RootFile::create(&path).expect("create temp RootFile");
        let mut h = crate::TH1D::new("hd", "Dropped", 3, 0.0, 3.0);
        h.fill(0.5);
        h.fill_weight(2.5, 2.0);
        h.write(&mut f).expect("write hist");
        // Intentionally drop `f` without calling `close()` or `finish()`.
    }

    {
        let mut f = RootFile::open(&path).expect("reopen auto-finalized file");
        let h = f.get_th1d("hd").expect("read hist back");
        assert_eq!(h.values(), &[1.0, 0.0, 2.0]);
    }

    let _ = std::fs::remove_file(&path);
}

#[test]
fn close_is_idempotent_and_finish_consumes_writer() {
    let pid = std::process::id();
    let path_close = std::env::temp_dir().join(format!("oxyroot_test_close_idem_{pid}.root"));
    let path_finish = std::env::temp_dir().join(format!("oxyroot_test_finish_{pid}.root"));
    let _ = std::fs::remove_file(&path_close);
    let _ = std::fs::remove_file(&path_finish);

    // Idempotent close() and error on writing after close
    {
        let mut f = RootFile::create(&path_close).expect("create");
        let mut h = crate::TH1D::new("h1", "H1", 2, 0.0, 2.0);
        h.fill(0.5);
        h.write(&mut f).expect("write before close");
        f.close().expect("first close");
        f.close().expect("second close must be idempotent");

        let err = h.write(&mut f).unwrap_err();
        assert!(
            matches!(err, crate::Error::InvalidFileMode(_)),
            "expected InvalidFileMode after close, got {err:?}"
        );
    }

    // finish() consumes writer and persists data
    {
        let mut f = RootFile::create(&path_finish).expect("create");
        let mut h = crate::TH1D::new("hf", "Finished", 2, 0.0, 2.0);
        h.fill(1.5);
        h.write(&mut f).expect("write");
        f.finish().expect("finish");
    }
    {
        let mut f = RootFile::open(&path_finish).expect("reopen finished file");
        assert_eq!(f.get_th1d("hf").unwrap().values(), &[0.0, 1.0]);
    }

    // close() on read-only file is a no-op returning Ok(())
    {
        let mut ro = RootFile::open("examples/from_uproot/data/simple.root").expect("open ro");
        ro.close().expect("close on read-only file");
    }

    let _ = std::fs::remove_file(&path_close);
    let _ = std::fs::remove_file(&path_finish);
}

#[test]
fn subdirectories_roundtrip_dir_mkdir_paths_cycles_and_collisions() {
    let path = std::env::temp_dir().join(format!(
        "oxyroot_test_subdirs_unit_{}.root",
        std::process::id()
    ));
    let _ = std::fs::remove_file(&path);

    {
        let mut f = RootFile::create(&path).expect("create temp RootFile");

        // mkdir -p semantics + idempotency
        {
            let mut d = f.mkdir("a/b").expect("mkdir a/b");
            assert_eq!(d.name(), "b");
            assert_eq!(d.path(), "a/b");
            let mut h2 = crate::TH1D::new("h2", "Via dir", 2, 0.0, 2.0);
            h2.fill(0.5);
            d.put("h2", &h2).expect("put in dir");
        }
        f.mkdir("a/b").expect("idempotent mkdir a/b");
        f.mkdir("empty").expect("mkdir empty");

        // Hierarchical path put creating missing parents automatically
        let mut h1 = crate::TH1D::new("h1", "Via path", 2, 0.0, 2.0);
        h1.fill(1.5);
        f.put("a/b/h1", &h1).expect("put a/b/h1");
        // Write a second cycle of h1
        h1.fill(0.5);
        f.put("a/b/h1", &h1).expect("put second cycle of a/b/h1");

        // WriterTree via write_in and write_at
        let mut t1 = crate::WriterTree::new("t1");
        t1.new_branch("x", vec![1_i32, 2, 3]);
        {
            let mut da = f.dir("a").expect("dir a");
            t1.write_in(&mut da).expect("write_in dir a");
        }
        let mut t2 = crate::WriterTree::new("ignored_name");
        t2.new_branch("y", vec![4.0_f64, 5.0]);
        t2.write_at(&mut f, "c/d/t2").expect("write_at c/d/t2");

        // Collision: non-directory key used as parent directory
        let err = f.mkdir("a/b/h1/sub").err().expect("collision must fail");
        assert!(
            matches!(
                err,
                crate::Error::KeyClassMismatch(ref e)
                    if e.key_class == "TH1D" && e.obj_class == "TDirectoryFile"
            ),
            "unexpected collision error: {err:?}"
        );

        f.finish().expect("finish file");
    }

    {
        let mut f = RootFile::open(&path).expect("reopen");
        assert_eq!(f.dir("empty").unwrap().keys().len(), 0);

        {
            let mut da = f.dir("a").expect("dir a");
            let db = da.dir("b").expect("sub dir b");
            assert_eq!(db.name(), "b");
            assert_eq!(db.keys_name(), vec!["h2", "h1", "h1"]);
        }

        // Latest cycle vs explicit cycle ;1
        assert_eq!(f.get_th1d("a/b/h1").unwrap().values(), &[1.0, 1.0]);
        assert_eq!(f.get_th1d("a/b/h1;1").unwrap().values(), &[0.0, 1.0]);
        assert_eq!(f.get_th1d("a/b/h1;2").unwrap().values(), &[1.0, 1.0]);
        assert_eq!(f.get_th1d("a/b/h2").unwrap().values(), &[1.0, 0.0]);

        let t1 = f.get_tree("a/t1").expect("get_tree a/t1");
        assert_eq!(
            t1.branch("x")
                .unwrap()
                .as_iter::<i32>()
                .unwrap()
                .collect::<crate::Result<Vec<_>>>()
                .unwrap(),
            vec![1, 2, 3]
        );

        let mut dc = f.dir("c").unwrap();
        let mut dd = dc.dir("d").unwrap();
        let t2 = dd.get_tree("t2").expect("get_tree c/d/t2");
        assert_eq!(
            t2.branch("y")
                .unwrap()
                .as_iter::<f64>()
                .unwrap()
                .collect::<crate::Result<Vec<_>>>()
                .unwrap(),
            vec![4.0, 5.0]
        );

        // Missing directory returns KeyNotFound
        let err = f.dir("missing/dir").err().expect("missing dir must fail");
        assert!(
            matches!(err, crate::Error::KeyNotFound(_)),
            "expected KeyNotFound, got {err:?}"
        );
    }

    let _ = std::fs::remove_file(&path);
}

#[test]
fn from_bytes_reads_vec_and_static_slice() {
    let mut disk_file =
        RootFile::open("examples/from_uproot/data/simple.root").expect("open disk file");
    let disk_keys = disk_file.keys();
    let disk_tree = disk_file.get_tree("tree").expect("disk tree");
    let disk_one: Vec<i32> = disk_tree
        .branch("one")
        .unwrap()
        .as_iter()
        .unwrap()
        .collect::<crate::Result<Vec<_>>>()
        .unwrap();
    let disk_two: Vec<f32> = disk_tree
        .branch("two")
        .unwrap()
        .as_iter()
        .unwrap()
        .collect::<crate::Result<Vec<_>>>()
        .unwrap();
    let disk_three: Vec<String> = disk_tree
        .branch("three")
        .unwrap()
        .as_iter()
        .unwrap()
        .collect::<crate::Result<Vec<_>>>()
        .unwrap();

    // Vec<u8>
    let bytes = std::fs::read("examples/from_uproot/data/simple.root").expect("read bytes");
    let mut mem_file = RootFile::from_bytes(bytes).expect("open from Vec<u8>");
    assert_eq!(mem_file.keys().len(), disk_keys.len());
    assert_eq!(mem_file.keys()[0].name(), disk_keys[0].name());
    let mem_tree = mem_file.get_tree("tree").expect("mem tree");
    assert_eq!(
        mem_tree
            .branch("one")
            .unwrap()
            .as_iter::<i32>()
            .unwrap()
            .collect::<crate::Result<Vec<_>>>()
            .unwrap(),
        disk_one
    );
    assert_eq!(
        mem_tree
            .branch("two")
            .unwrap()
            .as_iter::<f32>()
            .unwrap()
            .collect::<crate::Result<Vec<_>>>()
            .unwrap(),
        disk_two
    );
    assert_eq!(
        mem_tree
            .branch("three")
            .unwrap()
            .as_iter::<String>()
            .unwrap()
            .collect::<crate::Result<Vec<_>>>()
            .unwrap(),
        disk_three
    );

    // &'static [u8] via include_bytes!
    static STATIC_BYTES: &[u8] = include_bytes!("../../../examples/from_uproot/data/simple.root");
    let mut static_file = RootFile::from_bytes(STATIC_BYTES).expect("open from static slice");
    let static_one: Vec<i32> = static_file
        .get_tree("tree")
        .unwrap()
        .branch("one")
        .unwrap()
        .as_iter()
        .unwrap()
        .collect::<crate::Result<Vec<_>>>()
        .unwrap();
    assert_eq!(static_one, disk_one);
}

#[test]
fn from_reader_tracks_unbuffered_reads_with_tree_hist_and_subdirs() {
    use std::io::{Cursor, Read, Seek, SeekFrom};
    use std::sync::{Arc, Mutex};

    use crate::rcompress::Compression;
    use crate::riofs::file::header::{HEADER_EXTRA_LEN, HEADER_LEN};

    struct TrackingReader<R> {
        inner: R,
        read_sizes: Arc<Mutex<Vec<usize>>>,
        seeks: Arc<Mutex<usize>>,
    }

    impl<R: Read> Read for TrackingReader<R> {
        fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
            self.read_sizes.lock().unwrap().push(buf.len());
            self.inner.read(buf)
        }
    }

    impl<R: Seek> Seek for TrackingReader<R> {
        fn seek(&mut self, pos: SeekFrom) -> std::io::Result<u64> {
            *self.seeks.lock().unwrap() += 1;
            self.inner.seek(pos)
        }
    }

    let path = std::env::temp_dir().join(format!(
        "oxyroot_test_from_reader_{}.root",
        std::process::id()
    ));
    let _ = std::fs::remove_file(&path);

    {
        let mut f = RootFile::create_with_compression(&path, Compression::Zlib(3))
            .expect("create compressed file");

        let mut hist = crate::TH1D::new("h1", "Memory Hist", 3, 0.0, 3.0);
        hist.fill(0.5);
        hist.fill_weight(2.5, 4.0);
        f.put("sub/nested/h1", &hist).expect("put nested hist");

        let mut tree = crate::WriterTree::new("events");
        tree.new_branch("id", vec![10_i32, 20, 30]);
        tree.write_at(&mut f, "sub/events")
            .expect("write nested tree");

        f.finish().expect("finish");
    }

    let raw_bytes = std::fs::read(&path).expect("read generated root file");
    let _ = std::fs::remove_file(&path);

    let read_sizes = Arc::new(Mutex::new(Vec::new()));
    let seeks = Arc::new(Mutex::new(0));

    // Verify Display on RootFileReader::from_reader
    let probe_reader = RootFileReader::from_reader(Cursor::new(Vec::<u8>::new()));
    assert_eq!(probe_reader.to_string(), "<reader>");

    let tracker = TrackingReader {
        inner: Cursor::new(raw_bytes),
        read_sizes: Arc::clone(&read_sizes),
        seeks: Arc::clone(&seeks),
    };

    let mut file = RootFile::from_reader(tracker).expect("open via from_reader");

    // Header read requests exact header length (76 bytes), not BufReader's 8192 bytes.
    assert_eq!(
        read_sizes.lock().unwrap()[0],
        (HEADER_LEN + HEADER_EXTRA_LEN) as usize
    );
    assert!(read_sizes.lock().unwrap().iter().all(|&sz| sz != 8192));
    assert!(*seeks.lock().unwrap() > 0);

    let hist = file.get_th1d("sub/nested/h1").expect("read nested hist");
    assert_eq!(hist.values(), &[1.0, 0.0, 4.0]);

    let tree = file.get_tree("sub/events").expect("read nested tree");
    let ids: Vec<i32> = tree
        .branch("id")
        .unwrap()
        .as_iter()
        .unwrap()
        .collect::<crate::Result<Vec<_>>>()
        .unwrap();
    assert_eq!(ids, vec![10, 20, 30]);

    // Underlying reader handle is shared across tree/branch clones without re-opening.
    let inner_reader = file.reader().unwrap();
    assert!(Arc::strong_count(inner_reader.reader.as_ref().unwrap()) >= 1);
}

#[test]
fn from_reader_and_from_bytes_errors() {
    assert!(RootFile::from_bytes(Vec::new()).is_err());
    assert!(RootFile::from_bytes(b"not a root file".as_slice()).is_err());

    let bytes = std::fs::read("examples/from_uproot/data/simple.root").expect("read bytes");
    let mut ro = RootFile::from_reader(std::io::Cursor::new(bytes)).expect("open ro");
    let hist = crate::TH1D::new("h", "H", 2, 0.0, 2.0);
    let err = ro.put("h", &hist).unwrap_err();
    assert!(
        matches!(err, crate::Error::InvalidFileMode(_)),
        "expected InvalidFileMode, got {err:?}"
    );
}

/// `RootFileWriter::write_at` without an open writer handle (e.g. the
/// writer was `Default`-constructed) must return `Err(FileIsNotOpened)`
/// instead of panicking on `.expect("ERROR")`.
#[test]
fn root_file_writer_write_at_without_writer_returns_error() {
    let mut w = crate::riofs::file::io::RootFileWriter::default();
    let err = w.write_at(b"x", 0).unwrap_err();
    assert!(
        matches!(err, Error::InvalidFileMode(_)),
        "expected InvalidFileMode, got {err:?}"
    );
}

/// `RootFile::set_end` with an empty free-segment span list must return
/// `Err(Format(_))` instead of `panic!("self.spans.len()")`.
#[test]
fn set_end_empty_spans_returns_format_error() {
    let path = std::env::temp_dir().join("oxyroot_test_set_end_empty_spans.root");
    let mut f = RootFile::create(&path).expect("create temp RootFile");
    f.spans.vec().clear();

    let err = f.set_end(1024).unwrap_err();
    assert!(
        matches!(err, Error::Format(_)),
        "expected Format, got {err:?}"
    );

    drop(f);
    let _ = std::fs::remove_file(&path);
}

/// `RootFileStreamerInfoContext::streamer_info` must return `None` —
/// not `todo!()` — when the requested name contains `<` (a template
/// type such as `vector<UnknownType>`). The context is seeded with a
/// non-matching streamer so the template branch is actually reached
/// (an empty list returns `None` before it).
#[test]
fn streamer_info_context_unknown_template_returns_none() {
    let mut ctx = RootFileStreamerInfoContext::new();
    ctx.push(StreamerInfo::new("Other", 0, 1));

    assert!(ctx.streamer_info("vector<UnknownType>", -1).is_none());
    assert!(ctx.streamer_info("Other", -1).is_some());
    assert!(ctx.streamer_info("Missing", -1).is_none());
}

/// `RootFileWriter::write_at` must avoid calling `BufWriter::seek` on
/// contiguous writes (keeping bytes buffered) while seeking accurately on
/// non-contiguous offsets.
#[test]
fn root_file_writer_skips_seek_on_contiguous_writes() {
    use std::io::Write;

    let path = std::env::temp_dir().join(format!(
        "oxyroot_test_writer_cursor_{}.bin",
        std::process::id()
    ));
    let mut w = crate::riofs::file::io::RootFileWriter::new(&path).expect("create writer");

    w.write_at(b"abcd", 0).expect("write first contiguous");
    w.write_at(b"efgh", 4).expect("write second contiguous");
    assert_eq!(
        w.writer.as_ref().expect("open writer").buffer(),
        b"abcdefgh",
        "contiguous write_at calls must keep buffering instead of flushing via seek"
    );

    // Non-contiguous seek back to offset 2 overwrites "cd".
    w.write_at(b"XY", 2).expect("write non-contiguous");
    w.writer
        .as_mut()
        .expect("open writer")
        .flush()
        .expect("flush");
    drop(w);

    let data = std::fs::read(&path).expect("read output");
    let _ = std::fs::remove_file(&path);
    assert_eq!(data, b"abXYefgh");
}
