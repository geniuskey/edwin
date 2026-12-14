//! Edwin's engine: request interpretation, repository and tool analysis,
//! GitHub queries and the background job runner. The Tauri app in
//! `src-tauri` is a thin shell around this crate.

mod actions_job;
pub mod browser;
mod browser_job;
pub mod context;
mod desktop_guide_job;
pub mod edition;
pub mod github;
pub mod guide;
mod guide_job;
pub mod intent;
pub mod jobs;
pub mod launcher;
pub mod llm;
pub mod model;
pub mod period;
pub mod repos;
pub mod requirements;
pub mod settings;
mod setup_job;
pub mod shell;
pub mod skill;
pub mod tools;
pub mod version;

pub use context::Context;
pub use jobs::{EventSink, JobManager};
pub use tokio_util::sync::CancellationToken;
