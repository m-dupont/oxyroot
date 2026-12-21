// Lot 7c-2 differential write harness and tests (pure code motion).

use super::common::*;
use super::root_sources::*;
use crate::diff_write::common::CaseDir;
use anyhow::{Context, Result};
use std::fs;
use std::path::Path;
use std::process::Command;

/// baskets forcing several baskets on every column).
/// Write a `VecEvt7c2D` split branch at the given split level and basket
/// size, verify the whole hierarchy through the oxyroot read-back, and
/// verify the file in a **compiled** ROOT reader (the Lot 7b harness
/// pattern): whole-struct `SetBranchAddress`, the `kSTLNode` count column
/// and every `kSTLMemberNode` column through `TTreeReader`, the
/// `kSTLMemberNode` metadata (`fType = 41`, `fSplitLevel = 0`,
/// `GetBranchCount()`, `GetMaximum()` on branches AND leaves), on-file
/// `TStreamerInfo` checksum parity for every struct level against ROOT's
/// own `TClass::GetCheckSum()` (never hardcoded) and zero captured ROOT
/// warnings.
///
/// Shared body of [`write_custom_struct_split_vec_nested`] (default
/// basket size, `split_level = 99`) and
/// [`write_custom_struct_split_vec_nested_multibasket`] (256-byte
fn write_vec7c2_case(
    name: &str,
    branch_name: &str,
    split_level: i32,
    n_entries: i32,
    basket_size: Option<i32>,
    expect_baskets: bool,
) -> Result<()> {
    let case = CaseDir::new(name)?;
    let path = {
        let path = case.join("o.root");
        {
            let mut file = oxyroot::RootFile::create(&path)
                .with_context(|| format!("create {}", path.display()))?;
            file.set_compression(oxyroot::Compression::None)?;
            let mut tree = match basket_size {
                None => oxyroot::WriterTree::new("mytree"),
                Some(bs) => oxyroot::WriterTree::new("mytree").with_basket_size(bs),
            };
            tree.new_branch_with_split(
                branch_name,
                (0..n_entries).map(vec_evt7c2d_value),
                split_level,
            )
            .context("new_branch_with_split")?;
            tree.write(&mut file).context("write tree")?;
            file.close().context("close file")?;
        }
        path
    };

    // (a) oxyroot read-back: every entry's `hits` / `mid.sub_hits` vector
    // rebuilt from its columns (the `kSTLNode` count column, the
    // concatenated primitive / `[T; N]` columns and the
    // `TStreamerSTLstring` framed string column), and compared to the
    // same expectation the ROOT reader computes. This only applies to the
    // SPLIT hierarchy (`split_level >= 2`): at `split_level = 1` the
    // `Vec<Inner>` members stay single unsplit leaves, which the oxyroot
    // reader does not decode (whole-struct reads are a ROOT-side
    // verification there).
    if split_level >= 2 {
        let mut f =
            oxyroot::RootFile::open(&path).with_context(|| format!("open {}", path.display()))?;
        let tree = f.get_tree("mytree")?;
        assert_eq!(tree.entries(), n_entries as i64, "entry count");
        // ROOT `Unroll` naming (probe-confirmed): a parent name without a
        // trailing dot yields bare child names (`"evt"` -> `"id"`,
        // `"hits"`), a parent name ending with a dot yields `<parent>.<field>`
        // (`"evt_dot."` -> `"evt_dot.id"`, `"evt_dot.mid.sub_hits"`).
        let child = |field: &str| -> String {
            if branch_name.ends_with('.') {
                format!("{}{}", branch_name, field)
            } else {
                field.to_string()
            }
        };

        // The `kSTLNode` count columns and the fixed-width leaf columns are
        // decoded through the recursive branch lookup. The count column is the
        // `kSTLNode` branch's own basket payload (the bare big-endian element
        // count); its branch NAME is the field name (`hits`,
        // `mid.sub_hits`) while its LEAF name carries ROOT's `_` suffix
        // (`hits_`, `mid.sub_hits_`).
        //
        // The `kSTLMemberNode` columns CANNOT go through `Branch::get_basket`:
        // oxyroot attaches the member columns as sub-branches of the
        // `kSTLNode` (ROOT `TBranchElement::Unroll` does the same), and
        // `get_basket` of a branch with sub-branches and <= 1 leaf zips the
        // CHILDREN's baskets (the `ZiperBranches` path) instead of decoding
        // the branch's own payload. They are decoded per basket through
        // [`oxyroot::Branch::get_baskets`] instead, one basket window per
        // entry.
        let ids = i32_col(&tree, &child("id"))?;
        let mid_ids = i32_col(&tree, &child("mid.mid_id"))?;
        let counts = i32_col(&tree, &child("hits"))?;
        let sub_counts = i32_col(&tree, &child("mid.sub_hits"))?;
        // The `kSTLMemberNode` columns of `hits` (field index in `Hit7c2D`:
        // `0 = det`, `1 = edep`, `2 = pos`, `3 = tag`).
        let dets = i32_col(&tree, &child("hits.det"))?;
        let edeps = f32_col(&tree, &child("hits.edep"))?;
        let poss = f32_col(&tree, &child("hits.pos[2]"))?;
        let tags = str_col(&tree, &child("hits.tag"))?;
        // The same columns for `mid.sub_hits` (element slots offset by one).
        let sub_dets = i32_col(&tree, &child("mid.sub_hits.det"))?;
        let sub_edeps = f32_col(&tree, &child("mid.sub_hits.edep"))?;
        let sub_tags = str_col(&tree, &child("mid.sub_hits.tag"))?;

        assert_eq!(counts.len(), n_entries as usize, "hits count");
        assert_eq!(sub_counts.len(), n_entries as usize, "sub count");
        assert_eq!(ids.len(), n_entries as usize, "id count");
        assert_eq!(mid_ids.len(), n_entries as usize, "mid id count");

        // Rebuild every entry's vector from its columns.
        let expected = vec7c2d_expectations(n_entries);
        let mut off_h = 0usize;
        let mut off_s = 0usize;
        for (idx, e) in expected.iter().enumerate() {
            let i = idx as i32;
            let n = vec7c2_len(i);
            assert_eq!(counts[idx], n as i32, "hits count[{}]", i);
            assert_eq!(sub_counts[idx], n as i32, "sub count[{}]", i);
            assert_eq!(ids[idx], e.id, "id[{}]", i);
            assert_eq!(mid_ids[idx], e.mid.mid_id, "mid.mid_id[{}]", i);

            let mut hits = Vec::with_capacity(n);
            let mut subs = Vec::with_capacity(n);
            for j in 0..n {
                hits.push(Hit7c2D {
                    det: dets[off_h + j],
                    edep: edeps[off_h + j],
                    pos: [poss[2 * (off_h + j)], poss[2 * (off_h + j) + 1]],
                    tag: tags[off_h + j].clone(),
                });
                subs.push(Hit7c2D {
                    det: sub_dets[off_s + j],
                    edep: sub_edeps[off_s + j],
                    pos: [0.1, 0.2],
                    tag: sub_tags[off_s + j].clone(),
                });
            }
            off_h += n;
            off_s += n;
            assert_eq!(hits, e.hits, "hits[{}]", i);
            assert_eq!(subs, e.mid.sub_hits, "mid.sub_hits[{}]", i);
        }
        assert_eq!(off_h, dets.len(), "every `det` value belongs to an entry");
        assert_eq!(off_s, sub_dets.len(), "every sub `det` value is used");
        assert_eq!(off_h, tags.len(), "every tag value is used");
        assert_eq!(off_s, sub_tags.len(), "every sub tag value is used");
        drop(tree);
        drop(f);
    }

    // (b) ROOT verification through a compiled dictionary + reader binary.
    let dict_h = case.join("VecEvt7c2DDict.h");
    let linkdef = case.join("LinkDef.h");
    fs::write(&dict_h, VEC7C2D_DICT_H).context("write VecEvt7c2DDict.h")?;
    fs::write(&linkdef, VEC7C2D_LINKDEF).context("write LinkDef.h")?;

    // ROOT `Unroll` naming (probe-confirmed): a parent name WITHOUT a
    // trailing dot yields bare child names (`"evt"` -> `"id"`,
    // `"hits"`), a parent name ending with a dot yields
    // `<parent>.<field>` (`"evt_dot."` -> `"evt_dot.id"`). `{P}` is the
    // child-name prefix injected into the reader template.
    let prefix = if branch_name.ends_with('.') {
        branch_name.to_string()
    } else {
        String::new()
    };
    let mut reader_src = VEC7C2D_READER_CPP
        .replace("{N}", &n_entries.to_string())
        .replace("{BRANCH}", branch_name)
        .replace("{P}", &prefix)
        // At `split_level = 1` the `Vec<Inner>` members stay single
        // unsplit leaves: there is no `kSTLNode`/`kSTLMemberNode`
        // hierarchy, so the split-specific metadata and columnar checks
        // are compiled out (the whole-struct and streamer checks remain
        // valid).
        .replace("{SPLIT_CHECKS}", if split_level >= 2 { "1" } else { "0" })
        .replace("{MAX}", &vec7c2_max_len(n_entries).to_string());
    // The basket snippet references the split branch through the
    // `{BRANCH}` placeholder; it must be substituted BEFORE the snippet
    // is spliced into the reader source (the template's own `{BRANCH}`
    // was already replaced above, and a later pass would not see the
    // spliced text).
    let baskets = if expect_baskets {
        VEC7C2D_BASKET_SNIPPET
            .replace("{BRANCH}", branch_name)
            .replace("{P}", &prefix)
    } else {
        String::new()
    };
    reader_src = reader_src.replace("{BASKETS}", &baskets);
    let reader_cpp = case.join("reader7c2.C");
    fs::write(&reader_cpp, reader_src).context("write reader7c2.C")?;

    let root_config = |arg: &str| -> Result<Vec<String>> {
        let out = Command::new("root-config")
            .arg(arg)
            .current_dir(&*case)
            .output()
            .with_context(|| format!("run root-config {}", arg))?;
        assert!(
            out.status.success(),
            "root-config {} failed (status {:?})\nstderr:\n{}",
            arg,
            out.status.code(),
            String::from_utf8_lossy(&out.stderr)
        );
        Ok(String::from_utf8_lossy(&out.stdout)
            .split_whitespace()
            .map(String::from)
            .collect())
    };
    let cxx = root_config("--cxx")?;
    let cxx = cxx.first().with_context(|| "root-config --cxx is empty")?;
    let cflags = root_config("--cflags")?;
    let libs = root_config("--libs")?;

    let dict_cxx = case.join("VecEvt7c2DDict_dict.cxx");
    let dict_rmf = case.join("libVecEvt7c2DDict.root");
    let rootcling = Command::new("rootcling")
        .args([
            "-f",
            dict_cxx
                .to_str()
                .context("dict_cxx path is not valid UTF-8")?,
            "-rmf",
            dict_rmf
                .to_str()
                .context("dict_rmf path is not valid UTF-8")?,
            dict_h.to_str().context("dict_h path is not valid UTF-8")?,
            linkdef
                .to_str()
                .context("linkdef path is not valid UTF-8")?,
        ])
        .current_dir(&*case)
        .output()
        .context("run rootcling")?;
    assert!(
        rootcling.status.success(),
        "rootcling failed (status {:?})\nstdout:\n{}\nstderr:\n{}",
        rootcling.status.code(),
        String::from_utf8_lossy(&rootcling.stdout),
        String::from_utf8_lossy(&rootcling.stderr)
    );

    let compile = |src: &Path, obj: &Path| -> Result<()> {
        let mut cmd = Command::new(cxx);
        cmd.arg("-fPIC")
            .args(&cflags)
            .arg("-c")
            .arg(src)
            .arg("-o")
            .arg(obj)
            .current_dir(&*case);
        let out = cmd
            .output()
            .with_context(|| format!("compile {}", src.display()))?;
        assert!(
            out.status.success(),
            "compiling {} failed (status {:?})\nstdout:\n{}\nstderr:\n{}",
            src.display(),
            out.status.code(),
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
        Ok(())
    };
    let dict_obj = case.join("VecEvt7c2DDict_dict.o");
    let reader_obj = case.join("reader7c2.o");
    compile(&dict_cxx, &dict_obj)?;
    compile(&reader_cpp, &reader_obj)?;
    let reader_bin = case.join("reader7c2");
    {
        let mut cmd = Command::new(cxx);
        cmd.arg(&reader_obj)
            .arg(&dict_obj)
            .args(&libs)
            .arg("-lRIO")
            .arg("-o")
            .arg(&reader_bin)
            .current_dir(&*case);
        let out = cmd.output().context("link reader7c2")?;
        assert!(
            out.status.success(),
            "linking reader7c2 failed (status {:?})\nstdout:\n{}\nstderr:\n{}",
            out.status.code(),
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
    }

    let out = Command::new(&reader_bin)
        .current_dir(&*case)
        .output()
        .context("run reader7c2")?;
    let stdout = String::from_utf8_lossy(&out.stdout).to_string();
    let ok = out.status.success() && stdout.contains("VERIFY: OK");
    // The per-test directory is always removed (AC3: leave
    // `/tmp/rust/root_diff_write/` empty); the reader's stdout/stderr are
    // captured above so a mismatch is fully reported without leaking the
    // case directory.
    drop(case);
    assert!(
        ok,
        "reader7c2 reported a mismatch (status {:?})\nstdout:\n{}\nstderr:\n{}",
        out.status.code(),
        stdout,
        String::from_utf8_lossy(&out.stderr)
    );

    Ok(())
}

/// Split `Vec<Inner>` write at `split_level = 99` (default basket size):
/// the `hits` and `mid.sub_hits` vectors split into `kSTLNode` +
/// `kSTLMemberNode` hierarchies, verified by ROOT through the whole
/// struct AND every columnar leaf branch.
#[test]
fn write_custom_struct_split_vec_nested() -> Result<()> {
    write_vec7c2_case(
        "write_custom_struct_split_vec_nested",
        "evt",
        99,
        40,
        None,
        false,
    )
}

/// Split `Vec<Inner>` write at `split_level = 99` with a 256-byte basket
/// size: the columns overflow the small baskets many times over, so every
/// leaf branch of the hierarchy must carry more than one basket
/// (`GetWriteBasket() > 1`).
#[test]
fn write_custom_struct_split_vec_nested_multibasket() -> Result<()> {
    write_vec7c2_case(
        "write_custom_struct_split_vec_nested_multibasket",
        "evt_dot.",
        99,
        600,
        Some(256),
        true,
    )
}

/// Same write at `split_level = 1`: a `Vec<Inner>` member stays ONE
/// unsplit leaf (`fType = 0`, `fStreamerType = 300`), verified by ROOT
/// through the whole struct (the columnar `TTreeReader` checks are
/// skipped: there is no `kSTLNode` hierarchy at level 1).
#[test]
fn write_custom_struct_split_vec_level_one() -> Result<()> {
    write_vec7c2_case(
        "write_custom_struct_split_vec_level_one",
        "evt",
        1,
        40,
        None,
        false,
    )
}
