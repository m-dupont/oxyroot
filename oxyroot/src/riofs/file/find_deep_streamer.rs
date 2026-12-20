use log::{trace, warn};

use crate::rdict::streamers::db::{DBSTREAMER, try_streamer_info};
use crate::rdict::{Streamer, StreamerInfo, Visitor};
use crate::riofs::file::root::RootFile;
use crate::riofs::{Error, Result};
use crate::rmeta::ESTLType;
use crate::root::traits::Named;
use crate::utils::{is_core_type, is_cxx_builtin};

use super::vec_regex::vector_type_regex;

impl RootFile {
    pub(crate) fn find_deep_streamer(&mut self) -> Result<()> {
        trace!(";Rootfile.find_deep_streamer.call:true");
        trace!(
            ";Rootfile.find_deep_streamer.f.sinfos.len:{}",
            self.sinfos.list().len()
        );

        // let mut visited = Vec::new();
        let mut v = Vec::new();
        // Streamers found through `TStreamerObjectAny` elements that must be
        // added after the visitor loop (the closure borrows `self.sinfos`).
        let mut pending: Vec<StreamerInfo> = Vec::new();
        // Error captured inside the visitor closure (which cannot return
        // `Result`), checked after each `visitor.run` call.
        let mut visit_err: Option<Error> = None;

        #[derive(Debug)]
        struct DepsType {
            name: String,
            vers: i16,
        }

        for (i, si) in self.sinfos.list().iter().enumerate() {
            trace!(
                ";Rootfile.find_deep_streamer.for_loop.{i}.si.name:{:?}",
                si.name()
            );

            let mut visitor = Visitor::new(|_depth, se| {
                trace!(";Rootfile.find_deep_streamer.fnmut.se.name:{}", se.name());
                let name = se.name().to_string();
                match se {
                    Streamer::String(o) => {
                        let d = DepsType {
                            name: o.element.ename.to_string(),
                            vers: -1,
                        };
                        v.push(d)
                    }
                    Streamer::STLstring(o) => {
                        let d = DepsType {
                            name: o.streamer_stl.element.ename.to_string(),
                            vers: -1,
                        };
                        v.push(d)
                    }
                    Streamer::BasicType(_) => {}
                    Streamer::BasicPointer(_) => {}
                    Streamer::Stl(stl) => {
                        match &stl.vtype {
                            ESTLType::STLvector => {
                                let etn = se.item_type_name();
                                let Some(cap) = vector_type_regex().captures(etn) else {
                                    visit_err = Some(Error::Format(format!(
                                        "malformed vector type name `{etn}` in deep streamer lookup"
                                    )));
                                    return;
                                };
                                let etn = &cap[1];

                                // trace!(";StreamerInfo.visit.se.etn:{} {}", etn, depth);
                                trace!(";Rootfile.find_deep_streamer.fnmut.etn:{}", etn);

                                let d = DepsType {
                                    name: etn.to_string(),
                                    vers: -1,
                                };
                                v.push(d)

                                // itt.push(Box::new(empty::<StreamerInfo>()));
                                // todo!("Streamer::Stl");
                            }
                            _ => {
                                visit_err = Some(Error::Format(format!(
                                    "unsupported STL container type {:?} in deep streamer lookup",
                                    stl.vtype
                                )));
                            }
                        }
                    }
                    Streamer::Base(o) => {
                        let d = DepsType {
                            name,
                            vers: o.vbase() as i16,
                        };

                        v.push(d);
                    }
                    Streamer::Object(o) => {
                        let d = DepsType {
                            name: o.element.ename.to_string(),
                            vers: -1,
                        };
                        v.push(d)
                    }
                    Streamer::ObjectAny(o) => {
                        // A `TStreamerObjectAny` references a nested class that
                        // may be user-defined (and absent from the generated
                        // streamer database). The class streamer is already
                        // registered explicitly by the tree writer
                        // (`WBranch::new` registers every record of a nested
                        // struct through
                        // `make_all_streamer_infos_for_marshaler_type`), and
                        // `add_streamer_info` deduplicates by name, so the
                        // deep-streamer lookup only applies as a fallback when
                        // the class is not yet known — and must not panic
                        // when it cannot be found.
                        let ename = o.element.ename.to_string();
                        if !is_core_type(&ename)
                            && !is_cxx_builtin(&ename)
                            && !self.sinfos.list().iter().any(|si| si.name() == ename)
                            && let Some(si) = DBSTREAMER.get(&ename, -1)
                        {
                            // Collect first: `add_streamer_info` takes
                            // `&mut self` while the visitor closure
                            // borrows `self.sinfos`.
                            pending.push(si);
                        }
                    }
                    Streamer::ObjectAnyPointer(o) => {
                        let ename = o.element.ename.trim_end_matches('*').to_string();
                        if !is_core_type(&ename)
                            && !is_cxx_builtin(&ename)
                            && !self.sinfos.list().iter().any(|si| si.name() == ename)
                            && let Some(si) = DBSTREAMER.get(&ename, -1)
                        {
                            pending.push(si);
                        }
                    }
                    Streamer::ObjectPointer(o) => {
                        let tname = o.element.ename.trim_end_matches('*').to_string();
                        let d = DepsType {
                            name: tname,
                            vers: -1,
                        };
                        v.push(d)
                    }
                }
            });
            visitor.run(0, si)?;
            if let Some(err) = visit_err {
                return Err(err);
            }
        }

        trace!(";Rootfile.find_deep_streamer.v.len:{}", v.len());

        // Snapshot of the already-registered streamer names: the tree writer
        // registers every record of a nested struct explicitly, through
        // `make_all_streamer_infos_for_marshaler_type` (Lot 6a/6b:
        // user-defined nested classes referenced through
        // `TStreamerObjectAny` / `TStreamerSTL` elements). A deep reference
        // to an already-known name must NOT re-resolve it, and a name absent
        // from the database must not panic either. The snapshot avoids
        // borrowing `self` across the `add_streamer_info` calls below.
        let known: Vec<String> = self
            .sinfos
            .list()
            .iter()
            .map(|si| si.name().to_string())
            .collect();

        for d in v.iter() {
            trace!(
                ";Rootfile.find_deep_streamer.v.{}.name:{:?} {}",
                d.name, d.name, d.vers
            );
            trace!(
                ";Rootfile.find_deep_streamer.v.{}.is_core_type:{:?}",
                d.name,
                is_core_type(&d.name),
            );
            trace!(
                ";Rootfile.find_deep_streamer.v.{}.is_cxx_builtin:{:?}",
                d.name,
                is_cxx_builtin(&d.name),
            );

            if is_core_type(&d.name) || is_cxx_builtin(&d.name) {
                continue;
            }
            // Skip names already registered in the file (dedup), then the
            // generated database, and degrade gracefully with a warning when
            // neither knows the class: the record is then read back through
            // the on-file streamer info alone.
            if known.contains(&d.name) {
                continue;
            }
            match try_streamer_info(&d.name, d.vers) {
                Ok(si) => self.add_streamer_info(si),
                Err(_) => {
                    warn!(
                        ";Rootfile.find_deep_streamer: class '{}' not found in the \
                         streamer database, skipping",
                        d.name
                    );
                }
            }
        }

        // Add the streamer infos collected through `TStreamerObjectAny`
        // elements (user-defined nested classes absent from the generated
        // streamer database). Done after the visitor loop because
        // `add_streamer_info` takes `&mut self` while the visitor closure
        // borrows `self.sinfos`.
        for si in pending {
            self.add_streamer_info(si);
        }

        // self.sinfos.list().iter().for_each(|si| {
        //     trace!(";Rootfile.find_deep_streamer.f.sinfos.name:{:?}", si.name());
        // });

        trace!(
            ";Rootfile.find_deep_streamer.f.sinfos.len:{}",
            self.sinfos.list().len()
        );

        Ok(())
    }
}
