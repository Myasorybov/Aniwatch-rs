//! Application core: SWR orchestration, viewport-priority image scheduler, and state.

pub mod core;
pub mod error;
pub mod events;
pub mod images;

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
