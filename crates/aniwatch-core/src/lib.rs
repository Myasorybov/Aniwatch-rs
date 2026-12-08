//! Application core: SWR orchestration, viewport-priority image scheduler, and state.

pub mod core;
pub mod error;
pub mod events;
pub mod images;

pub use core::{recv_event_timeout, AppCore, CoreConfig, CoreHandle};
pub use error::CoreError;
pub use events::{CoreCommand, CoreEvent, ImageTarget, PrefetchTarget};
pub use images::ImagePipeline;
