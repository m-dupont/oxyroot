use serde::Deserialize;
use std::collections::HashMap;
use std::fs;
use std::io::Write;
use std::str::from_utf8;

// Field names follow the ROOT JSON keys (`fSize`, `fType`, ...) which are not
// snake_case; `#[serde(rename)]` maps them to snake_case Rust identifiers so
// the non_snake_case lint does not fire.
#[derive(Debug, Deserialize)]
struct Element {
    title: String,
    #[serde(rename = "fSize")]
    f_size: i32,
    #[serde(rename = "fType")]
    f_type: i32,
    #[serde(rename = "fTypeName")]
    f_type_name: String,
    class: String,
    name: String,
    #[serde(rename = "fBaseVersion")]
    f_base_version: Option<i32>,
    #[serde(rename = "fCountName")]
    f_count_name: Option<String>,
    #[serde(rename = "fCountClass")]
    f_count_class: Option<String>,
    #[serde(rename = "fCountVersion")]
    f_count_version: Option<i32>,
    #[serde(rename = "fSTLtype")]
    f_stltype: Option<i32>,
}

#[derive(Debug, Deserialize)]
struct StreamerInfo {
    name: String,
    #[serde(rename = "fClassVersion")]
    f_class_version: i32,
    #[serde(rename = "fCheckSum")]
    f_check_sum: u32,
    class: String,
    elements: Option<HashMap<String, Element>>,
}

#[derive(Debug, Deserialize)]
struct StreamerInfos {
    #[serde(flatten)]
    data: HashMap<String, StreamerInfo>,
}

fn main() {
    let content = fs::read_to_string("/tmp/oxyroot.json").unwrap();
    // println!("{:#?}", content);
    let info: StreamerInfos = serde_json::from_str(&content).unwrap();
    // println!("{:#?}", info);

    let mut populate_db = Vec::new();

    writeln!(populate_db, "let mut id_elements = 0;").unwrap();

    for (_, streamer) in info.data {
        // println!("{:#?}", streamer);

        write!(
            populate_db,
            r#"
    let class = ClassStrings {{
        class: "{}".to_string(),
        fName: "{}".to_string(),
        fCheckSum: {},
        fClassVersion: {},
    }};

        "#,
            streamer.class, streamer.name, streamer.f_check_sum, streamer.f_class_version
        )
        .unwrap();

        write!(
            populate_db,
            r"
        let mut streamer_info = StreamerInfo::new(&class.name(), class.fCheckSum, class.rvers());

        "
        )
        .unwrap();

        if let Some(elements) = streamer.elements {
            for (_, element) in elements {
                println!("{:?}", element);
                write!(
                    populate_db,
                    r#"
                    #[allow(unused_mut)]
                    let mut element_str = ElementStrings {{
                        class: "{}".to_string(),
                        f_name: "{}".to_string(),
                        fTitle: "{}".to_string(),
                        fSize: {},
                        fType: {},
                        fTypeName: "{}".to_string(),
                        fBaseVersion: None,
                        fCountName: None,
                        fCountClass: None,
                        fCountVersion: None,
                        fSTLtype: None,
                    }};

                    "#,
                    element.class,
                    element.name,
                    element.title.replace("\"", "\\\""),
                    element.f_size,
                    element.f_type,
                    element.f_type_name,
                )
                .unwrap();

                if let Some(f_base_version) = element.f_base_version {
                    writeln!(
                        populate_db,
                        "element_str.fBaseVersion = Some({});",
                        f_base_version
                    )
                    .unwrap();
                }

                if let Some(f_count_name) = element.f_count_name {
                    writeln!(
                        populate_db,
                        "element_str.fCountName = Some(\"{}\".to_string());",
                        f_count_name
                    )
                    .unwrap();
                }
                if let Some(f_count_class) = element.f_count_class {
                    writeln!(
                        populate_db,
                        "element_str.fCountClass = Some(\"{}\".to_string());",
                        f_count_class
                    )
                    .unwrap();
                }

                if let Some(f_count_version) = element.f_count_version {
                    writeln!(
                        populate_db,
                        "element_str.fCountVersion = Some({});",
                        f_count_version
                    )
                    .unwrap();
                }

                if let Some(f_stltype) = element.f_stltype {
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
            streamer_element.ename = element_str.fTypeName.clone();

            matches!(streamer_element.etype, Enum::Named(_));

            let streamer = element_str.build_streamer(streamer_element);
            streamer_info.elems.push(streamer);

            "#,
                    element.title.replace("\"", "\\\"")
                )
                .unwrap();
            }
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
