mod document;
mod edit;
mod error;
mod protocol;
mod tools;
mod workspace;

pub use error::{AppError, Result};
pub use protocol::{router, router_with_config};
pub use tools::{WordTool, tool_description};
pub use workspace::Workspace;
