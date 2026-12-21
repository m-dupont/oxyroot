use crate::rdict::error::Error;
use crate::rdict::streamers::db::streamer_info;
use crate::rdict::{streamer::Streamer, streamer_info::StreamerInfo};
use crate::rmeta::ESTLType;
use crate::root::traits::Named;
use log::trace;

pub(crate) struct Visitor<F>
where
    F: FnMut(i32, &Streamer),
{
    visited: Vec<usize>,
    f: F,
}

impl<F> Visitor<F>
where
    F: FnMut(i32, &Streamer),
{
    pub(crate) fn new(f: F) -> Self {
        Visitor {
            visited: Vec::new(),
            f,
        }
    }

    pub(crate) fn run(&mut self, depth: i32, si: &StreamerInfo) -> Result<(), Error> {
        if si.name() == "TArray" {
            trace!("dep");
        }
        trace!(";StreamerInfo.run.si.name:{} depth={} ", si.name(), depth,);
        for s in si.elems.list.iter() {
            trace!(
                ";StreamerInfo.run.for_loop.{}.name:{} depth={} ",
                si.name(),
                s.name(),
                depth,
            );

            self.visit(depth, s)?
        }
        Ok(())
    }

    pub(crate) fn visit(&mut self, depth: i32, se: &Streamer) -> Result<(), Error> {
        if depth >= 10 {
            return Err(Error::Unsupported(format!(
                "streamer visitor recursion depth limit ({depth}) exceeded for `{}`",
                se.name()
            )));
        }
        trace!(";StreamerInfo.visit.se.name:{} depth={} ", se.name(), depth,);
        if se.name() == "TArray" {
            trace!("de");
        }

        if self.visited.contains(&se.element().id) {
            trace!(
                ";StreamerInfo.visit.se.name:{} depth={}=visited",
                se.name(),
                depth,
            );

            return Ok(());
        }

        self.visited.push(se.element().id);

        (self.f)(depth, se);

        let name = se.name().to_string();
        let tname = se.element().ename.clone();
        if tname == "TVirtualIndex" || tname == "TVirtualIndex*" {
            return Ok(());
        }

        //

        match se {
            Streamer::String(_) => {}
            Streamer::STLstring(_) => {}
            Streamer::BasicType(_) => {}
            Streamer::BasicPointer(_) => {}
            Streamer::ObjectAny(se) => {
                let tname = &se.element.ename;
                // Lot 6a: a `TStreamerObjectAny` references a nested class
                // that may be user-defined and absent from the generated
                // streamer database. The tree writer registers every record
                // of a nested struct explicitly (see
                // `make_all_streamer_infos_for_marshaler_type`), and
                // `RootFile::find_deep_streamer` resolves ObjectAny
                // references on its own (with a graceful fallback), so the
                // visitor must not panic on an unknown class here: stop the
                // recursion instead.
                let si = match crate::rdict::streamers::db::try_streamer_info(tname, -1) {
                    Ok(si) => si,
                    Err(_) => return Ok(()),
                };
                self.run(depth + 1, &si)?
                // itt.push(Box::new(X));
            }
            Streamer::ObjectAnyPointer(se) => {
                let tname = se.element.ename.trim_end_matches('*');
                let si = match crate::rdict::streamers::db::try_streamer_info(tname, -1) {
                    Ok(si) => si,
                    Err(_) => return Ok(()),
                };
                self.run(depth + 1, &si)?
            }
            Streamer::Stl(stl) => {
                match &stl.vtype {
                    ESTLType::STLvector => {
                        let etn = se.item_type_name();
                        trace!(";StreamerInfo.visit.se.etn:{} {}", etn, depth);
                        // itt.push(Box::new(empty::<StreamerInfo>()));
                        // todo!("Streamer::Stl");
                    }
                    _ => {
                        return Err(Error::Unsupported(format!(
                            "unsupported STL container type {:?} in streamer `{}`",
                            stl.vtype,
                            se.name()
                        )));
                    }
                }
            }
            Streamer::Base(_se) => {
                // visited.push(name.to_string());
                let si = streamer_info(&name, -1)?;
                self.run(depth + 1, &si)?;
                // itt.push(Box::new());
            }
            Streamer::Object(se) => {
                let tname = &se.element.ename;
                // visited.push(tname.to_string());
                let si = streamer_info(tname, -1)?;
                self.run(depth + 1, &si)?;
                // itt.push(Box::new());
            }
            Streamer::ObjectPointer(se) => {
                let tname = se.element.ename.trim_end_matches('*');
                // visited.push(tname.to_string());
                let si = streamer_info(tname, -1)?;
                self.run(depth + 1, &si)?;
                // itt.push(Box::new());
            }
        }

        Ok(())
        // Ok(itt.into_iter().flatten())
    }
}
