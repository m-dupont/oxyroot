use crate::rdict::streamers::db::DbStreamer;
use crate::rdict::streamers::streamers_db_gen_helpers::{ClassStrings, ElementStrings};
use crate::rdict::{StreamerElement, StreamerInfo};

fn push_element(
    streamer_info: &mut StreamerInfo,
    id_elements: &mut usize,
    element_str: ElementStrings,
) {
    let mut streamer_element = StreamerElement::new(
        element_str.name(),
        element_str.etype(),
        element_str.esize(),
        *id_elements,
    );
    streamer_element.named = streamer_element
        .named
        .with_title(element_str.fTitle.to_string());
    *id_elements += 1;
    streamer_element.ename = element_str.fTypeName.to_string();

    let streamer = element_str.build_streamer(streamer_element);
    streamer_info.elems.push(streamer);
}

/// Register `StreamerInfo` definitions for `TAxis` (v10), `TH1` (v8), and
/// `TH1D` (v3) in `db`.
///
/// Kept outside `streamers_db_generated.rs` so that the generated database is
/// never hand-edited. Element IDs start at `100_000` so they stay disjoint from
/// the IDs in `streamers_db_generated.rs` when `Visitor` traverses bases.
pub(crate) fn populate_hist_streamers(db: &mut DbStreamer) {
    let mut id_elements: usize = 100_000;

    // Streamer TAxis (ROOT 6.40.06: ver=10, csum=1514761840)
    {
        let class = ClassStrings {
            class: "TStreamerInfo",
            title: "",
            fName: "TAxis",
            fCheckSum: 1514761840,
            fClassVersion: 10,
        };
        let mut si = StreamerInfo::new(class.name(), class.fCheckSum, class.rvers());

        push_element(
            &mut si,
            &mut id_elements,
            ElementStrings {
                class: "TStreamerBase",
                f_name: "TNamed",
                fTitle: "The basis for a named object (name, title)",
                fSize: 0,
                fType: 67,
                fTypeName: "BASE",
                fBaseVersion: Some(1),
                ..Default::default()
            },
        );
        push_element(
            &mut si,
            &mut id_elements,
            ElementStrings {
                class: "TStreamerBase",
                f_name: "TAttAxis",
                fTitle: "Axis attributes",
                fSize: 0,
                fType: 0,
                fTypeName: "BASE",
                fBaseVersion: Some(4),
                ..Default::default()
            },
        );
        push_element(
            &mut si,
            &mut id_elements,
            ElementStrings {
                class: "TStreamerBasicType",
                f_name: "fNbins",
                fTitle: "Number of bins",
                fSize: 4,
                fType: 3,
                fTypeName: "int",
                ..Default::default()
            },
        );
        push_element(
            &mut si,
            &mut id_elements,
            ElementStrings {
                class: "TStreamerBasicType",
                f_name: "fXmin",
                fTitle: "Low edge of first bin",
                fSize: 8,
                fType: 8,
                fTypeName: "double",
                ..Default::default()
            },
        );
        push_element(
            &mut si,
            &mut id_elements,
            ElementStrings {
                class: "TStreamerBasicType",
                f_name: "fXmax",
                fTitle: "Upper edge of last bin",
                fSize: 8,
                fType: 8,
                fTypeName: "double",
                ..Default::default()
            },
        );
        push_element(
            &mut si,
            &mut id_elements,
            ElementStrings {
                class: "TStreamerObjectAny",
                f_name: "fXbins",
                fTitle: "Bin edges array in X",
                fSize: 24,
                fType: 62,
                fTypeName: "TArrayD",
                ..Default::default()
            },
        );
        push_element(
            &mut si,
            &mut id_elements,
            ElementStrings {
                class: "TStreamerBasicType",
                f_name: "fFirst",
                fTitle: "First bin to display",
                fSize: 4,
                fType: 3,
                fTypeName: "int",
                ..Default::default()
            },
        );
        push_element(
            &mut si,
            &mut id_elements,
            ElementStrings {
                class: "TStreamerBasicType",
                f_name: "fLast",
                fTitle: "Last bin to display",
                fSize: 4,
                fType: 3,
                fTypeName: "int",
                ..Default::default()
            },
        );
        push_element(
            &mut si,
            &mut id_elements,
            ElementStrings {
                class: "TStreamerBasicType",
                f_name: "fBits2",
                fTitle: "Second bit status word",
                fSize: 2,
                fType: 12,
                fTypeName: "unsigned short",
                ..Default::default()
            },
        );
        push_element(
            &mut si,
            &mut id_elements,
            ElementStrings {
                class: "TStreamerBasicType",
                f_name: "fTimeDisplay",
                fTitle: "On/off displaying time values instead of numerics",
                fSize: 1,
                fType: 18,
                fTypeName: "bool",
                ..Default::default()
            },
        );
        push_element(
            &mut si,
            &mut id_elements,
            ElementStrings {
                class: "TStreamerString",
                f_name: "fTimeFormat",
                fTitle: "Date&time format, ex: 09/12/99 12:34:00",
                fSize: 24,
                fType: 65,
                fTypeName: "TString",
                ..Default::default()
            },
        );
        push_element(
            &mut si,
            &mut id_elements,
            ElementStrings {
                class: "TStreamerObjectPointer",
                f_name: "fLabels",
                fTitle: "List of labels",
                fSize: 8,
                fType: 64,
                fTypeName: "THashList*",
                ..Default::default()
            },
        );
        push_element(
            &mut si,
            &mut id_elements,
            ElementStrings {
                class: "TStreamerObjectPointer",
                f_name: "fModLabs",
                fTitle: "List of modified labels",
                fSize: 8,
                fType: 64,
                fTypeName: "TList*",
                ..Default::default()
            },
        );

        si.id = id_elements;
        id_elements += 1;
        db.insert(si);
    }

    // Streamer TH1 (ROOT 6.40.06: ver=8, csum=473383108; TAttMarker basever=2
    // matches oxyroot's AttMarker write version `rvers::ATT_MARKER = 2`).
    {
        let class = ClassStrings {
            class: "TStreamerInfo",
            title: "",
            fName: "TH1",
            fCheckSum: 473383108,
            fClassVersion: 8,
        };
        let mut si = StreamerInfo::new(class.name(), class.fCheckSum, class.rvers());

        push_element(
            &mut si,
            &mut id_elements,
            ElementStrings {
                class: "TStreamerBase",
                f_name: "TNamed",
                fTitle: "The basis for a named object (name, title)",
                fSize: 0,
                fType: 67,
                fTypeName: "BASE",
                fBaseVersion: Some(1),
                ..Default::default()
            },
        );
        push_element(
            &mut si,
            &mut id_elements,
            ElementStrings {
                class: "TStreamerBase",
                f_name: "TAttLine",
                fTitle: "Line attributes",
                fSize: 0,
                fType: 0,
                fTypeName: "BASE",
                fBaseVersion: Some(2),
                ..Default::default()
            },
        );
        push_element(
            &mut si,
            &mut id_elements,
            ElementStrings {
                class: "TStreamerBase",
                f_name: "TAttFill",
                fTitle: "Fill area attributes",
                fSize: 0,
                fType: 0,
                fTypeName: "BASE",
                fBaseVersion: Some(2),
                ..Default::default()
            },
        );
        push_element(
            &mut si,
            &mut id_elements,
            ElementStrings {
                class: "TStreamerBase",
                f_name: "TAttMarker",
                fTitle: "Marker attributes",
                fSize: 0,
                fType: 0,
                fTypeName: "BASE",
                fBaseVersion: Some(2),
                ..Default::default()
            },
        );
        push_element(
            &mut si,
            &mut id_elements,
            ElementStrings {
                class: "TStreamerBasicType",
                f_name: "fNcells",
                fTitle: "Number of bins(1D), cells (2D) +U/Overflows",
                fSize: 4,
                fType: 3,
                fTypeName: "int",
                ..Default::default()
            },
        );
        push_element(
            &mut si,
            &mut id_elements,
            ElementStrings {
                class: "TStreamerObject",
                f_name: "fXaxis",
                fTitle: "X axis descriptor",
                fSize: 216,
                fType: 61,
                fTypeName: "TAxis",
                ..Default::default()
            },
        );
        push_element(
            &mut si,
            &mut id_elements,
            ElementStrings {
                class: "TStreamerObject",
                f_name: "fYaxis",
                fTitle: "Y axis descriptor",
                fSize: 216,
                fType: 61,
                fTypeName: "TAxis",
                ..Default::default()
            },
        );
        push_element(
            &mut si,
            &mut id_elements,
            ElementStrings {
                class: "TStreamerObject",
                f_name: "fZaxis",
                fTitle: "Z axis descriptor",
                fSize: 216,
                fType: 61,
                fTypeName: "TAxis",
                ..Default::default()
            },
        );
        push_element(
            &mut si,
            &mut id_elements,
            ElementStrings {
                class: "TStreamerBasicType",
                f_name: "fBarOffset",
                fTitle: "(1000*offset) for bar charts or legos",
                fSize: 2,
                fType: 2,
                fTypeName: "short",
                ..Default::default()
            },
        );
        push_element(
            &mut si,
            &mut id_elements,
            ElementStrings {
                class: "TStreamerBasicType",
                f_name: "fBarWidth",
                fTitle: "(1000*width) for bar charts or legos",
                fSize: 2,
                fType: 2,
                fTypeName: "short",
                ..Default::default()
            },
        );
        push_element(
            &mut si,
            &mut id_elements,
            ElementStrings {
                class: "TStreamerBasicType",
                f_name: "fEntries",
                fTitle: "Number of entries",
                fSize: 8,
                fType: 8,
                fTypeName: "double",
                ..Default::default()
            },
        );
        push_element(
            &mut si,
            &mut id_elements,
            ElementStrings {
                class: "TStreamerBasicType",
                f_name: "fTsumw",
                fTitle: "Total Sum of weights",
                fSize: 8,
                fType: 8,
                fTypeName: "double",
                ..Default::default()
            },
        );
        push_element(
            &mut si,
            &mut id_elements,
            ElementStrings {
                class: "TStreamerBasicType",
                f_name: "fTsumw2",
                fTitle: "Total Sum of squares of weights",
                fSize: 8,
                fType: 8,
                fTypeName: "double",
                ..Default::default()
            },
        );
        push_element(
            &mut si,
            &mut id_elements,
            ElementStrings {
                class: "TStreamerBasicType",
                f_name: "fTsumwx",
                fTitle: "Total Sum of weight*X",
                fSize: 8,
                fType: 8,
                fTypeName: "double",
                ..Default::default()
            },
        );
        push_element(
            &mut si,
            &mut id_elements,
            ElementStrings {
                class: "TStreamerBasicType",
                f_name: "fTsumwx2",
                fTitle: "Total Sum of weight*X*X",
                fSize: 8,
                fType: 8,
                fTypeName: "double",
                ..Default::default()
            },
        );
        push_element(
            &mut si,
            &mut id_elements,
            ElementStrings {
                class: "TStreamerBasicType",
                f_name: "fMaximum",
                fTitle: "Maximum value for plotting",
                fSize: 8,
                fType: 8,
                fTypeName: "double",
                ..Default::default()
            },
        );
        push_element(
            &mut si,
            &mut id_elements,
            ElementStrings {
                class: "TStreamerBasicType",
                f_name: "fMinimum",
                fTitle: "Minimum value for plotting",
                fSize: 8,
                fType: 8,
                fTypeName: "double",
                ..Default::default()
            },
        );
        push_element(
            &mut si,
            &mut id_elements,
            ElementStrings {
                class: "TStreamerBasicType",
                f_name: "fNormFactor",
                fTitle: "Normalization factor",
                fSize: 8,
                fType: 8,
                fTypeName: "double",
                ..Default::default()
            },
        );
        push_element(
            &mut si,
            &mut id_elements,
            ElementStrings {
                class: "TStreamerObjectAny",
                f_name: "fContour",
                fTitle: "Array to display contour levels",
                fSize: 24,
                fType: 62,
                fTypeName: "TArrayD",
                ..Default::default()
            },
        );
        push_element(
            &mut si,
            &mut id_elements,
            ElementStrings {
                class: "TStreamerObjectAny",
                f_name: "fSumw2",
                fTitle: "Array of sum of squares of weights",
                fSize: 24,
                fType: 62,
                fTypeName: "TArrayD",
                ..Default::default()
            },
        );
        push_element(
            &mut si,
            &mut id_elements,
            ElementStrings {
                class: "TStreamerString",
                f_name: "fOption",
                fTitle: "Histogram options",
                fSize: 24,
                fType: 65,
                fTypeName: "TString",
                ..Default::default()
            },
        );
        push_element(
            &mut si,
            &mut id_elements,
            ElementStrings {
                class: "TStreamerObjectPointer",
                f_name: "fFunctions",
                fTitle: "->Pointer to list of functions (fits and user)",
                fSize: 8,
                fType: 63,
                fTypeName: "TList*",
                ..Default::default()
            },
        );
        push_element(
            &mut si,
            &mut id_elements,
            ElementStrings {
                class: "TStreamerBasicType",
                f_name: "fBufferSize",
                fTitle: "fBuffer size",
                fSize: 4,
                fType: 6,
                fTypeName: "int",
                ..Default::default()
            },
        );
        push_element(
            &mut si,
            &mut id_elements,
            ElementStrings {
                class: "TStreamerBasicPointer",
                f_name: "fBuffer",
                fTitle: "[fBufferSize] entry buffer",
                fSize: 8,
                fType: 48,
                fTypeName: "double*",
                fCountName: Some("fBufferSize"),
                fCountClass: Some("TH1"),
                fCountVersion: Some(8),
                ..Default::default()
            },
        );
        push_element(
            &mut si,
            &mut id_elements,
            ElementStrings {
                class: "TStreamerBasicType",
                f_name: "fBinStatErrOpt",
                fTitle: "Option for bin statistical errors",
                fSize: 4,
                fType: 3,
                fTypeName: "TH1::EBinErrorOpt",
                ..Default::default()
            },
        );
        push_element(
            &mut si,
            &mut id_elements,
            ElementStrings {
                class: "TStreamerBasicType",
                f_name: "fStatOverflows",
                fTitle: "Per object flag to use under/overflows in statistics",
                fSize: 4,
                fType: 3,
                fTypeName: "TH1::EStatOverflows",
                ..Default::default()
            },
        );

        si.id = id_elements;
        id_elements += 1;
        db.insert(si);
    }

    // Streamer TH1D (ROOT 6.40.06: ver=3, csum=4189148831)
    {
        let class = ClassStrings {
            class: "TStreamerInfo",
            title: "",
            fName: "TH1D",
            fCheckSum: 4189148831,
            fClassVersion: 3,
        };
        let mut si = StreamerInfo::new(class.name(), class.fCheckSum, class.rvers());

        push_element(
            &mut si,
            &mut id_elements,
            ElementStrings {
                class: "TStreamerBase",
                f_name: "TH1",
                fTitle: "1-Dim histogram base class",
                fSize: 0,
                fType: 0,
                fTypeName: "BASE",
                fBaseVersion: Some(8),
                ..Default::default()
            },
        );
        push_element(
            &mut si,
            &mut id_elements,
            ElementStrings {
                class: "TStreamerBase",
                f_name: "TArrayD",
                fTitle: "Array of doubles",
                fSize: 0,
                fType: 0,
                fTypeName: "BASE",
                fBaseVersion: Some(1),
                ..Default::default()
            },
        );

        si.id = id_elements;
        db.insert(si);
    }
}
