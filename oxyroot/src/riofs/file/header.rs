use uuid::Uuid;

pub(crate) const HEADER_LEN: u64 = 64;
pub(crate) const HEADER_EXTRA_LEN: u64 = 12;
// 64: small file + extra space for big file
pub(crate) const ROOT_MAGIC: &str = "root";

#[derive(Default, Debug)]
pub(crate) struct RootFileHeader {
    pub(crate) version: i32,
    pub(crate) begin: i64,
    pub(crate) end: i64,
    pub(crate) seek_free: i64,
    pub(crate) n_bytes_free: i32,
    pub(crate) n_free: i32,
    pub(crate) n_bytes_name: i32,
    pub(crate) units: u8,
    pub(crate) compression: i32,
    pub(crate) seek_info: i64,
    pub(crate) n_bytes_info: i32,
    pub(crate) uuid: Uuid,
}

impl RootFileHeader {
    /// Return the ROOT `fCompress` setting configured on this file.
    pub(crate) fn compression(&self) -> i32 {
        self.compression
    }
}
