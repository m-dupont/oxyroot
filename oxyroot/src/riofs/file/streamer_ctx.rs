use std::sync::Arc;

use crate::rbytes::StreamerInfoContext;
use crate::rdict::StreamerInfo;
use crate::root::traits::Named;

#[derive(Default, Clone, Debug)]
pub(crate) struct RootFileStreamerInfoContext {
    pub(crate) list: Arc<Vec<StreamerInfo>>,
}

impl RootFileStreamerInfoContext {
    pub(crate) fn new() -> Self {
        Self {
            list: Arc::new(Vec::new()),
        }
    }

    pub(crate) fn push(&mut self, info: StreamerInfo) {
        // `StreamerInfo` implements `Clone`, so clone-on-write is safe when
        // another clone of this context shares the `Arc` (no panic, no aliasing).
        Arc::make_mut(&mut self.list).push(info);
    }

    pub(crate) fn list(&self) -> &Arc<Vec<StreamerInfo>> {
        &self.list
    }

    pub(crate) fn get(&self, name: &str) -> Option<&StreamerInfo> {
        self.list()
            .iter()
            .rev()
            .find(|&streamer| streamer.name() == name)
    }
}

impl StreamerInfoContext for RootFileStreamerInfoContext {}

#[cfg(test)]
impl RootFileStreamerInfoContext {
    /// STREAMER_INFO returns the named STREAMER_INFO (test-only helper
    /// retained from the former `StreamerInfoContext::streamer_info` trait
    /// method, which had no production caller).
    pub(crate) fn streamer_info(&self, name: &str, _version: i32) -> Option<&StreamerInfo> {
        if self.list.is_empty() {
            return None;
        }

        for si in self.list.iter() {
            if si.name() == name {
                return Some(si);
            }
        }

        if name.find('<').is_some() {
            // Template streamer info (e.g. `vector<T>`) has no single
            // registered record: resolve each instantiation explicitly
            // instead of panicking on the missing name.
            return None;
        }

        None
    }
}
