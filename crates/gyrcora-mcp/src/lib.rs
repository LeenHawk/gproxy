//! Model Context Protocol over streamable HTTP. [client] talks to servers,
//! [server] reads what a caller sent and shapes the answers, [tool] names the
//! tools and [oauth] signs in to servers that ask for it. Credentials, storage
//! and access rules belong to the host.
#![forbid(unsafe_code)]

pub mod client;
mod http;
pub mod oauth;
pub mod server;
pub mod tool;

pub use tool::{Nature, Tool};

const NAME: &str = "gyrcora";
