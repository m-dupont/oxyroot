// ROOT buffer type header (pure code motion).

/// Header represents a type header in a ROOT buffer.
///
#[derive(Default, Debug)]
pub(crate) struct Header {
    /// name of the type being guarded by this header.
    pub(crate) _name: String,
    /// version of the type being guarded by this header.
    pub(crate) vers: i16,
    /// position of the type in the ROOT buffer.
    pub(crate) pos: i64,
    /// length of the value in the ROOT buffer.
    pub(crate) len: u32,
}

impl Header {
    /// Return whether unread bytes remain within this header's byte-count
    /// span (or `true` when no byte count was written).
    pub(crate) fn has_more_bytes(&self, current_pos: i64) -> bool {
        self.len == 0 || current_pos < self.pos + 4 + self.len as i64
    }
}
