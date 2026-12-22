// End-to-end nested split-writer round-trip test (pure code motion).

use super::common::*;
#[cfg(feature = "derive")]
use crate as oxyroot;
use crate::RootFile;
use crate::rtree::tree::WriterTree;

/// End-to-end roundtrip: write split nested-struct trees (3 entries, no
/// compression) and read them back through oxyroot's own reader with exact
/// field equality. Two hierarchies are exercised:
///
/// * `split_level = 1` (probe `evt_s1`): the nested struct fields are
///   SINGLE unsplit leaf `TBranchElement`s carrying the whole struct as one
///   `write_struct_nested_member` class-buffer frame per entry, and the
///   `[Inner; 2]` field is N consecutive per-element frames;
/// * `split_level = 99` (probe `evt_s99`): the nested struct fields split
///   into `kObjectNode` sub-branches whose leaves are read back through
///   the regular primitive / string readers (`primary.det`,
///   `mid.inner.tag`, ...), while `[Inner; 2]` stays an unsplit leaf.
///
/// The probe structs have no derived `Unmarshaler` (derive only generates
/// `Marshaler`), so the read-back decodes the baskets manually, mirroring
/// the derive's marshal order exactly (the `get_basket` pattern of the 104
/// differential tests).
#[test]
#[cfg(feature = "derive")]
fn split_nested_roundtrip_through_reader() {
    let items = [
        ProbeNestedEvt {
            id: 1,
            primary: ProbeHit {
                det: 10,
                edep: 1.5,
                tag: "a".to_string(),
            },
            mid: ProbeMid {
                mid_id: 100,
                inner: ProbeHit {
                    det: 11,
                    edep: 2.5,
                    tag: "bb".to_string(),
                },
            },
            pair: [
                ProbeHit {
                    det: 12,
                    edep: 3.5,
                    tag: "ccc".to_string(),
                },
                ProbeHit {
                    det: 13,
                    edep: 4.5,
                    tag: "dddd".to_string(),
                },
            ],
        },
        ProbeNestedEvt {
            id: 2,
            primary: ProbeHit {
                det: 20,
                edep: 5.5,
                tag: "".to_string(),
            },
            mid: ProbeMid {
                mid_id: 200,
                inner: ProbeHit {
                    det: 21,
                    edep: 6.5,
                    tag: "x".to_string(),
                },
            },
            pair: [
                ProbeHit {
                    det: 22,
                    edep: 7.5,
                    tag: "y".to_string(),
                },
                ProbeHit {
                    det: 23,
                    edep: 8.5,
                    tag: "zz".to_string(),
                },
            ],
        },
        ProbeNestedEvt {
            id: 3,
            primary: ProbeHit {
                det: 30,
                edep: 9.5,
                tag: "longer tag value here".to_string(),
            },
            mid: ProbeMid {
                mid_id: 300,
                inner: ProbeHit {
                    det: 31,
                    edep: 10.5,
                    tag: "z".to_string(),
                },
            },
            pair: [
                ProbeHit {
                    det: 32,
                    edep: 11.5,
                    tag: "q".to_string(),
                },
                ProbeHit {
                    det: 33,
                    edep: 12.5,
                    tag: "w".to_string(),
                },
            ],
        },
    ];

    let path = std::env::temp_dir().join(format!(
        "oxyroot_test_split_nested_rt_{}.root",
        std::process::id()
    ));
    let _ = std::fs::remove_file(&path);
    {
        let mut file = RootFile::create(&path).expect("create");
        file.set_compression(crate::Compression::None)
            .expect("compression");
        let mut tree = WriterTree::new("t");
        tree.new_branch_with_split("evt", items.iter().cloned(), 1)
            .expect("nested fields accepted");
        tree.write(&mut file).expect("write");
        file.finish().expect("finish");
    }

    {
        let mut f = RootFile::open(&path).expect("reopen");
        let tree = f.get_tree("t").expect("get tree");
        let parent = tree.branch("evt").expect("branch evt");

        // Mirror decode of the `pair[2]` leaf: N consecutive
        // `write_struct_nested_array_member` class-buffer frames
        // (`read_struct_nested_member` verifies the masked count and
        // the class version).
        let decode_hit = |r: &mut crate::RBuffer| -> oxyroot::MarshallerResult<ProbeHit> {
            let det = r.read_i32()?;
            let edep = r.read_f32()?;
            let tag = r.read_stl_string_member()?;
            Ok(ProbeHit { det, edep, tag })
        };
        let pair = parent.branch("pair[2]").expect("pair[2] branch");
        let read_pair: Vec<[ProbeHit; 2]> = pair
            .get_basket(|r| {
                let a = r.read_struct_nested_member(decode_hit)?;
                let b = r.read_struct_nested_member(decode_hit)?;
                Ok([a, b])
            })
            .collect::<oxyroot::MarshallerResult<Vec<_>>>()
            .expect("pair[2] basket");
        assert_eq!(read_pair.len(), 3);
        for (i, got) in read_pair.iter().enumerate() {
            assert_eq!(got[0].det, items[i].pair[0].det, "entry {} pair[0].det", i);
            assert_eq!(
                got[0].edep, items[i].pair[0].edep,
                "entry {} pair[0].edep",
                i
            );
            assert_eq!(got[0].tag, items[i].pair[0].tag, "entry {} pair[0].tag", i);
            assert_eq!(got[1].det, items[i].pair[1].det, "entry {} pair[1].det", i);
            assert_eq!(
                got[1].edep, items[i].pair[1].edep,
                "entry {} pair[1].edep",
                i
            );
            assert_eq!(got[1].tag, items[i].pair[1].tag, "entry {} pair[1].tag", i);
        }

        // Mirror decode of the unsplit `primary` whole-struct frame
        // (`write_struct_nested_member` class-buffer framing): at
        // split_level 1 the nested field is a SINGLE leaf branch named
        // after the field (probe `evt_s1`).
        let primary = parent.branch("primary").expect("primary branch");
        let read_primary: Vec<ProbeHit> = primary
            .get_basket(|r| r.read_struct_nested_member(decode_hit))
            .collect::<oxyroot::MarshallerResult<Vec<_>>>()
            .expect("primary basket");
        assert_eq!(read_primary.len(), 3);
        for (i, got) in read_primary.iter().enumerate() {
            assert_eq!(got.det, items[i].primary.det, "entry {} primary.det", i);
            assert_eq!(got.edep, items[i].primary.edep, "entry {} primary.edep", i);
            assert_eq!(got.tag, items[i].primary.tag, "entry {} primary.tag", i);
        }

        // Mirror decode of the unsplit `mid` whole-struct frame (the
        // nested `Mid` carries a nested `Hit` member: the recursion
        // writes the same frame per level).
        let decode_mid = |r: &mut crate::RBuffer| -> oxyroot::MarshallerResult<ProbeMid> {
            let mid_id = r.read_i32()?;
            let inner = r.read_struct_nested_member(decode_hit)?;
            Ok(ProbeMid { mid_id, inner })
        };
        let mid = parent.branch("mid").expect("mid branch");
        let read_mid: Vec<ProbeMid> = mid
            .get_basket(|r| r.read_struct_nested_member(decode_mid))
            .collect::<oxyroot::MarshallerResult<Vec<_>>>()
            .expect("mid basket");
        assert_eq!(read_mid.len(), 3);
        for (i, got) in read_mid.iter().enumerate() {
            assert_eq!(got.mid_id, items[i].mid.mid_id, "entry {} mid.mid_id", i);
            assert_eq!(
                got.inner.det, items[i].mid.inner.det,
                "entry {} mid.inner.det",
                i
            );
            assert_eq!(
                got.inner.edep, items[i].mid.inner.edep,
                "entry {} mid.inner.edep",
                i
            );
            assert_eq!(
                got.inner.tag, items[i].mid.inner.tag,
                "entry {} mid.inner.tag",
                i
            );
        }

        drop(tree);
        drop(f);
    }

    // --- split_level = 99: the nested fields split into kObjectNode
    // sub-branches; the leaves read back through the regular readers.
    {
        let mut file = RootFile::create(&path).expect("create 99");
        file.set_compression(crate::Compression::None)
            .expect("compression");
        let mut tree = WriterTree::new("t99");
        tree.new_branch_with_split("evt", items.iter().cloned(), 99)
            .expect("nested fields accepted");
        tree.write(&mut file).expect("write");
        file.finish().expect("finish");
    }

    {
        let mut f = RootFile::open(&path).expect("reopen 99");
        let tree = f.get_tree("t99").expect("get tree");
        let parent = tree.branch("evt").expect("branch evt");

        // `[Inner; 2]` stays an unsplit leaf at any split level.
        let decode_hit = |r: &mut crate::RBuffer| -> oxyroot::MarshallerResult<ProbeHit> {
            let det = r.read_i32()?;
            let edep = r.read_f32()?;
            let tag = r.read_stl_string_member()?;
            Ok(ProbeHit { det, edep, tag })
        };
        let pair = parent.branch("pair[2]").expect("pair[2] branch");
        let read_pair: Vec<[ProbeHit; 2]> = pair
            .get_basket(|r| {
                let a = r.read_struct_nested_member(decode_hit)?;
                let b = r.read_struct_nested_member(decode_hit)?;
                Ok([a, b])
            })
            .collect::<oxyroot::MarshallerResult<Vec<_>>>()
            .expect("pair[2] basket");
        assert_eq!(read_pair.len(), 3);
        for (i, got) in read_pair.iter().enumerate() {
            assert_eq!(got[0].det, items[i].pair[0].det, "entry {} pair[0].det", i);
            assert_eq!(
                got[0].edep, items[i].pair[0].edep,
                "entry {} pair[0].edep",
                i
            );
            assert_eq!(got[0].tag, items[i].pair[0].tag, "entry {} pair[0].tag", i);
            assert_eq!(got[1].det, items[i].pair[1].det, "entry {} pair[1].det", i);
            assert_eq!(
                got[1].edep, items[i].pair[1].edep,
                "entry {} pair[1].edep",
                i
            );
            assert_eq!(got[1].tag, items[i].pair[1].tag, "entry {} pair[1].tag", i);
        }

        // The `kObjectNode` leaf paths read back the exact split values
        // through the regular primitive / string readers.
        let det = parent
            .branch("primary.det")
            .expect("primary.det leaf branch");
        let read_det: Vec<i32> = det
            .as_iter::<i32>()
            .expect("det iterator")
            .collect::<crate::Result<Vec<_>>>()
            .expect("det entries ok");
        assert_eq!(read_det.len(), 3);
        for (i, got) in read_det.iter().enumerate() {
            assert_eq!(*got, items[i].primary.det, "entry {} primary.det", i);
        }
        let tag = parent
            .branch("primary.tag")
            .expect("primary.tag leaf branch");
        let read_tag: Vec<String> = tag
            .as_iter::<String>()
            .expect("tag iterator")
            .collect::<crate::Result<Vec<_>>>()
            .expect("tag entries ok");
        assert_eq!(read_tag.len(), 3);
        for (i, got) in read_tag.iter().enumerate() {
            assert_eq!(got, &items[i].primary.tag, "entry {} primary.tag", i);
        }
        let mid_id = parent.branch("mid.mid_id").expect("mid.mid_id leaf branch");
        let read_mid_id: Vec<i32> = mid_id
            .as_iter::<i32>()
            .expect("mid_id iterator")
            .collect::<crate::Result<Vec<_>>>()
            .expect("mid_id entries ok");
        assert_eq!(read_mid_id.len(), 3);
        for (i, got) in read_mid_id.iter().enumerate() {
            assert_eq!(*got, items[i].mid.mid_id, "entry {} mid.mid_id", i);
        }
        // The ELIDED `mid.inner` nested member of the `mid` kObjectNode
        // is unrolled into three leaf columns read back through the
        // regular primitive / string readers.
        let mid_inner_det = parent
            .branch("mid.inner.det")
            .expect("mid.inner.det leaf branch");
        let read_mid_inner_det: Vec<i32> = mid_inner_det
            .as_iter::<i32>()
            .expect("mid.inner.det iterator")
            .collect::<crate::Result<Vec<_>>>()
            .expect("mid.inner.det entries ok");
        assert_eq!(read_mid_inner_det.len(), 3);
        for (i, got) in read_mid_inner_det.iter().enumerate() {
            assert_eq!(*got, items[i].mid.inner.det, "entry {} mid.inner.det", i);
        }
        let mid_inner_edep = parent
            .branch("mid.inner.edep")
            .expect("mid.inner.edep leaf branch");
        let read_mid_inner_edep: Vec<f32> = mid_inner_edep
            .as_iter::<f32>()
            .expect("mid.inner.edep iterator")
            .collect::<crate::Result<Vec<_>>>()
            .expect("mid.inner.edep entries ok");
        assert_eq!(read_mid_inner_edep.len(), 3);
        for (i, got) in read_mid_inner_edep.iter().enumerate() {
            assert_eq!(*got, items[i].mid.inner.edep, "entry {} mid.inner.edep", i);
        }
        let mid_inner_tag = parent
            .branch("mid.inner.tag")
            .expect("mid.inner.tag leaf branch");
        let read_mid_inner_tag: Vec<String> = mid_inner_tag
            .as_iter::<String>()
            .expect("mid.inner.tag iterator")
            .collect::<crate::Result<Vec<_>>>()
            .expect("mid.inner.tag entries ok");
        assert_eq!(read_mid_inner_tag.len(), 3);
        for (i, got) in read_mid_inner_tag.iter().enumerate() {
            assert_eq!(got, &items[i].mid.inner.tag, "entry {} mid.inner.tag", i);
        }

        drop(tree);
        drop(f);
    }

    let _ = std::fs::remove_file(&path);
}
