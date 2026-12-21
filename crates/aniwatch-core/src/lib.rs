//! Application core: SWR orchestration, viewport-priority image scheduler, and state.

pub mod core;
pub mod error;
pub mod events;
pub mod images;
pub mod links;

#[doc(hidden)]
pub use core::merge_watch_positions;
pub use core::{
    recv_event_timeout, resolve_continue_episode, AppCore, ContinueEpisodeTarget, CoreConfig,
    CoreHandle,
};
pub use aniwatch_net::HlsProxySession;
pub use error::CoreError;
pub use events::{CoreCommand, CoreEvent, ImageTarget, PrefetchTarget};
pub use images::{synthetic_image_media_id, ImagePipeline};
pub use links::{
    encode_anime_magic_link, encode_collection_magic_link, encode_watch_party_magic_link,
    parse_magic_link, MAGIC_LINK_SCHEME, MAGIC_LINK_WEB_BASE, MAX_LINK_DECOMPRESSED_BYTES,
    MAX_LINK_PAYLOAD_CHARS, MAX_SHARED_COLLECTION_ITEMS,
};
