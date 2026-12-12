mod common;

use anyhow::Result;
use common::TemplateWriter;

/// ROOT-generated file exercise for the `_from_leaftype_to_str` type-name
/// arms: a split struct containing `Double32_t`, `Float16_t`, `char*` and a
/// `Counter` (produced by `splitlevel = 99` on a struct holding an
/// `Int_t`). Opening the file and asking every branch for its
/// `item_type_name()` must not panic and must return the expected names.
#[test]
fn read_split_struct_special_types() -> Result<()> {
    let outdir = format!("/tmp/rust/special_types/{}", std::process::id());
    let temp = TemplateWriter::default().with_outdir(&outdir)?;

    let macro_content = r#"{
    struct sp_t {
         Double32_t d32;
         Float16_t  f16;
         char      *cs;
         Int_t     n;
    };
    sp_t sp;
    sp.d32 = 1.5;
    sp.f16 = 2.5;
    sp.cs  = "hello";
    sp.n   = 7;

    TFile *hfile = TFile::Open("o.root", "RECREATE", "", 207);
    TTree *tree = new TTree("T", "data for rust tests");
    tree->Branch("sp", &sp, 32000, 99);
    for (int i = 0; i < 5; ++i) {
        tree->Fill();
    }
    tree->Print();
    tree->Write();
    delete hfile;
}
"#;

    temp.write_raw_macro(macro_content)?;
    temp.execute_macro()?;

    let tree = temp.tree()?;

    // Every leaf of the split struct: asking for the item type name must
    // not panic (in particular the Counter leaf, formerly mapped to
    // "uint32_t", and the Double32_t / Float16_t / char* leaves, formerly
    // unmapped).
    let expected = [
        ("d32", "Double32_t"),
        ("f16", "Float16_t"),
        ("cs", "char*"),
        ("n", "int32_t"),
    ];
    for (name, want) in expected {
        let branch = tree
            .branch(name)
            .unwrap_or_else(|| panic!("branch {name} not found in tree"));
        let got = branch.item_type_name();
        assert_eq!(got, want, "unexpected item_type_name for branch {name}");
    }

    drop(tree);
    std::fs::remove_dir_all(&outdir)?;

    Ok(())
}
