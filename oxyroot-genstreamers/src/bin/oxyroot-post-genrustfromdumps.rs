use log::trace;
use regex::Regex;
use serde::Deserialize;
use std::collections::HashMap;
use std::fs;
use std::io::Write;
use std::str::from_utf8;
use std::sync::LazyLock;

static RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"==> Dumping object at: 0x[a-z0-9]+, name=(?<name>[A-Za-z0-9_:]+), class=(?<class>[A-Za-z0-9]+)",
    )
    .unwrap()
});

#[derive(Debug, Deserialize)]
struct ElementTitles {
    title: String,
}

#[derive(Debug, Deserialize)]
struct StreamerInfoTitles {
    title: String,
    elements: Option<HashMap<String, ElementTitles>>,
}

#[derive(Debug, Deserialize)]
struct StreamerInfosTitles {
    #[serde(flatten)]
    data: HashMap<String, StreamerInfoTitles>,
}

// Field names are snake_case Rust identifiers mirroring the ROOT streamer
// field names (`fSize`, `fType`, ...) documented in the comments below.
#[derive(Debug, Default)]
pub(crate) struct ElementStrings {
    pub(crate) class: String,
    pub(crate) f_name: String,
    /// ROOT field `fTitle`
    pub(crate) f_title: String,
    /// ROOT field `fSize`
    pub(crate) f_size: i32,
    /// ROOT field `fType`
    pub(crate) f_type: i32,
    /// ROOT field `fTypeName`
    pub(crate) f_type_name: String,
    /// ROOT field `fBaseVersion`
    pub(crate) f_base_version: Option<i32>,
    /// ROOT field `fCountName`
    pub(crate) f_count_name: Option<String>,
    /// ROOT field `fCountClass`
    pub(crate) f_count_class: Option<String>,
    /// ROOT field `fCountVersion`
    pub(crate) f_count_version: Option<i32>,
    /// ROOT field `fSTLtype`
    pub(crate) f_stltype: Option<i32>,
}

#[derive(Debug, Default)]
pub(crate) struct ClassStrings {
    pub(crate) class: String,
    /// ROOT field `fName`
    pub(crate) f_name: String,
    /// ROOT field `fCheckSum`
    pub(crate) f_check_sum: u32,
    /// ROOT field `fClassVersion`
    pub(crate) f_class_version: i32,
}

fn generate_class_strings(elements_lines: Vec<&str>) -> ClassStrings {
    let mut element = ClassStrings::default();
    let header = elements_lines[0];
    // println!("header = {:?}", header);

    let r = RE.captures(header).unwrap();
    assert_eq!(r.len(), 3);
    element.class = r["class"].to_string();
    element.f_name = r["name"].to_string();

    for line in elements_lines.iter().skip(1) {
        let line = line.split_ascii_whitespace().collect::<Vec<_>>();
        let key = line[0];
        let value = line[1];
        if key == "fCheckSum" {
            let value = value.parse::<u32>().unwrap();
            element.f_check_sum = value;
        }
        if key == "fClassVersion" {
            let value = value.parse::<i32>().unwrap();
            element.f_class_version = value;
        }
    }
    // println!("element = {:?}", element);
    element
}

enum WhatIAmReading {
    Header,
    StreamerInfo,
    Elements,
}

#[derive(Debug, Default)]
struct ClassStreamerStrings {
    class: ClassStrings,
    elements: Vec<ElementStrings>,
}

// static DUMP: &str = include_str!("/tmp/rust/gen_streamers/gen_all.txt");

fn generate_elements_strings(lines: Vec<Vec<&str>>) -> Vec<ElementStrings> {
    let mut ret = Vec::new();
    for elements_lines in lines {
        let mut element = ElementStrings::default();
        let header = elements_lines[0];
        // println!("header = {:?}", header);

        let r = RE.captures(header).unwrap();
        assert_eq!(r.len(), 3);
        element.class = r["class"].to_string();
        element.f_name = r["name"].to_string();

        for line in elements_lines.iter().skip(1) {
            //let line = line.split_ascii_whitespace().collect::<Vec<_>>();
            let key = &line[0..30].trim();
            let value = &line[30..50].trim();

            match *key {
                "fSize" => {
                    element.f_size = value.parse::<_>().unwrap();
                }
                "fType" => {
                    element.f_type = value.parse::<_>().unwrap();
                }
                "fTypeName" => {
                    element.f_type_name = value.to_string();
                }
                "fCountVersion" => {
                    element.f_count_version = Some(value.parse::<_>().unwrap());
                }
                "fCountName" => {
                    element.f_count_name = Some(value.to_string());
                }
                "fCountClass" => {
                    element.f_count_class = Some(value.to_string());
                }

                "fBaseVersion" => {
                    element.f_base_version = Some(value.parse::<_>().unwrap());
                }
                "fSTLtype" => {
                    element.f_stltype = Some(value.parse::<_>().unwrap());
                }
                _ => {}
            }
        }
        // println!("element = {:?}", element);
        ret.push(element);
    }
    ret
}

fn generate_class(dump: &str) -> anyhow::Result<Vec<ClassStreamerStrings>> {
    // let dump = gen_cat_streamers_with_root(class)?; // TODO: implement gen_cat_streamers_with_root
    // println!("dump = {}", dump);

    let mut get_streamer_infos = Vec::new();
    let mut element = Vec::new();
    let mut what = WhatIAmReading::Header;

    #[derive(Debug, Default)]
    struct CurrentClass<'a> {
        get_streamer_info: Vec<&'a str>,
        get_elements: Vec<Vec<&'a str>>,
    }

    let mut current_class = CurrentClass::default();
    let mut current_class_name_point_virgule = "";

    for line in dump.split('\n') {
        if line.is_empty() {
            continue;
        }
        if line.starts_with(';') {
            let l = line.split('=').collect::<Vec<_>>()[1].trim();
            what = match what {
                WhatIAmReading::Header => {
                    assert!(line.starts_with(";get_streamer_info"));
                    current_class_name_point_virgule = l;
                    WhatIAmReading::StreamerInfo
                }
                WhatIAmReading::StreamerInfo => {
                    assert!(line.starts_with(";get_elements"));
                    assert_eq!(current_class_name_point_virgule, l);
                    WhatIAmReading::Elements
                }
                WhatIAmReading::Elements => {
                    assert!(line.starts_with(";End"));
                    assert_eq!(current_class_name_point_virgule, l);
                    WhatIAmReading::Header
                }
            };
            continue;
        }

        match what {
            WhatIAmReading::Header => {
                if !current_class.get_streamer_info.is_empty() {
                    // current_class.current_class_name_point_virgule =
                    //     current_class_name_point_virgule;
                    if !element.is_empty() {
                        current_class.get_elements.push(element);
                        element = Vec::new();
                    }
                    get_streamer_infos.push(current_class);
                    current_class = CurrentClass::default();
                }
            }
            WhatIAmReading::StreamerInfo => {
                if line.starts_with("==>") {

                    //element = Vec::new();
                }
                current_class.get_streamer_info.push(line);
            }
            WhatIAmReading::Elements => {
                if line.starts_with("==>") && !element.is_empty() {
                    {
                        current_class.get_elements.push(element);
                        element = Vec::new();
                    }
                }
                if !line.is_empty() {
                    element.push(line);
                }

                // get_elements.push(line);
            }
        }
    }

    let mut ret = Vec::new();

    for current_class in get_streamer_infos.into_iter() {
        trace!(
            ";generate_class.current_class.name:{:?}",
            current_class.get_streamer_info.first()
        );
        let c = ClassStreamerStrings {
            class: generate_class_strings(current_class.get_streamer_info),
            elements: generate_elements_strings(current_class.get_elements),
        };
        trace!(";generate_class.c.class.name:{:?}", c.class.f_name);

        // assert_eq!(
        //     c.class.f_name,
        //     current_class.current_class_name_point_virgule
        // );

        ret.push(c);
    }

    Ok(ret)
}

fn main() {
    trace!(";populate_db.call:{}", true);

    let content_titles = fs::read_to_string("/tmp/oxyroot.json").unwrap();
    let infos_titles: StreamerInfosTitles = serde_json::from_str(&content_titles).unwrap();

    let dump = fs::read_to_string("/tmp/rust/gen_streamers/gen_all.txt").unwrap();

    // let titles = make_titles();
    let classes_str = generate_class(&dump).unwrap();

    let mut populate_db = Vec::new();

    writeln!(populate_db, "let mut id_elements = 0;").unwrap();

    for class_str in classes_str {
        let class = &class_str.class;
        println!(";populate_db.class_name:{}", class.f_name);

        write!(populate_db, r#"// Streamer {}"#, class_str.class.f_name).unwrap();

        let stitle = infos_titles.data.get(&class.f_name).unwrap();

        write!(
            populate_db,
            r#"
    let class = ClassStrings {{
        class: "{}",
        title: "{}",
        fName: "{}",
        fCheckSum: {},
        fClassVersion: {},
    }};

    "#,
            class.class, stitle.title, class.f_name, class.f_check_sum, class.f_class_version
        )
        .unwrap();

        write!(
            populate_db,
            r"
        let mut streamer_info = StreamerInfo::new(&class.name(), class.fCheckSum, class.rvers());

        "
        )
        .unwrap();

        // let mut streamer_info = StreamerInfo::new(&class.name(), class.fCheckSum, class.rvers());

        for element_str in class_str.elements {
            write!(populate_db, r#"//\t element {}"#, element_str.f_name).unwrap();
            let etitle = stitle
                .elements
                .as_ref()
                .unwrap()
                .get(&element_str.f_name)
                .unwrap();
            write!(
                populate_db,
                r#"
                    #[allow(unused_mut)]
                    let mut element_str = ElementStrings {{
                        class: "{}",
                        f_name: "{}",
                        fTitle: "{}",
                        fSize: {},
                        fType: {},
                        fTypeName: "{}",
                        fBaseVersion: None,
                        fCountName: None,
                        fCountClass: None,
                        fCountVersion: None,
                        fSTLtype: None,
                    }};

                    "#,
                element_str.class,
                element_str.f_name,
                etitle.title.replace("\"", "\\\""),
                element_str.f_size,
                element_str.f_type,
                element_str.f_type_name,
            )
            .unwrap();

            if let Some(f_base_version) = element_str.f_base_version {
                writeln!(
                    populate_db,
                    "element_str.fBaseVersion = Some({});",
                    f_base_version
                )
                .unwrap();
            }

            if let Some(f_count_name) = element_str.f_count_name {
                writeln!(
                    populate_db,
                    "element_str.fCountName = Some(\"{}\");",
                    f_count_name
                )
                .unwrap();
            }
            if let Some(f_count_class) = element_str.f_count_class {
                writeln!(
                    populate_db,
                    "element_str.fCountClass = Some(\"{}\");",
                    f_count_class
                )
                .unwrap();
            }

            if let Some(f_count_version) = element_str.f_count_version {
                writeln!(
                    populate_db,
                    "element_str.fCountVersion = Some({});",
                    f_count_version
                )
                .unwrap();
            }

            if let Some(f_stltype) = element_str.f_stltype {
                writeln!(populate_db, "element_str.fSTLtype = Some({});", f_stltype).unwrap();
            }

            write!(
                populate_db,
                r#"            let mut streamer_element = StreamerElement::new(
                element_str.name(),
                element_str.etype(),
                element_str.esize(),
                id_elements,
            );

            streamer_element.named =
                            streamer_element.named.with_title("{}".to_string());
            id_elements += 1;
            streamer_element.ename = element_str.fTypeName.to_string();

            matches!(streamer_element.etype, Enum::Named(_));

            let streamer = element_str.build_streamer(streamer_element);
            streamer_info.elems.push(streamer);

            "#,
                element_str.f_title.replace("\"", "\\\"")
            )
            .unwrap();
        }

        write!(
            populate_db,
            r"
        streamer_info.id = id_elements;
        db.insert(streamer_info);

        "
        )
        .unwrap();
    }

    let populate_db = from_utf8(&populate_db).unwrap();

    let content = format!(
        r#"
// Automatically generated. DO NOT EDIT.

use crate::rdict::{{StreamerElement,StreamerInfo}};
use crate::rdict::streamers::db::DbStreamer;
use crate::rdict::streamers::streamers_db_gen_helpers::{{ClassStrings, ElementStrings}};
use crate::rmeta::Enum;

pub fn populate_db(db: &mut DbStreamer) -> crate::rdict::error::Result<()> {{
    {populate_db}
    Ok(())
}}

"#
    );
    fs::write("/tmp/oxyroot.rs", content).unwrap();
}
