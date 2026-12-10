//! mcp-meteo as a library: the client of the weather APIs and the tools, without the
//! stdio transport. A host (an app that embeds the tools) builds a [`config::Config`]
//! itself, makes a [`client::Client`] from it and runs a tool by name with
//! [`server::run`]. Nothing here reads the environment: `Config::from_env` is for the
//! binary.

pub mod client;
pub mod config;
pub mod forecast;
#[cfg(test)]
mod mock;
pub mod place;
pub mod server;
pub mod solar;
pub mod util;
pub mod vigilance;
