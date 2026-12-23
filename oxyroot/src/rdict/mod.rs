/// Mod rdict contains the definition of ROOT streamers and facilities
/// to generate new streamers meta data from user types.
mod error;
pub(crate) use error::Error;

mod checksum;
pub(crate) use checksum::set_streamer_info_checksum;

mod streamer;
pub(crate) use streamer::Streamer;

mod streamer_element;
pub(crate) use streamer_element::StreamerElement;

mod streamer_info;
pub use streamer_info::StreamerInfo;

mod streamers_list;
pub use streamers_list::Streamers;

mod visitor;
pub(crate) use visitor::Visitor;

pub mod streamers;

#[cfg(test)]
mod tests;
