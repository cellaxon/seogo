//! seogo, a shared library for a team of AI agents: plain files that give every
//! session its context and keep what it learns, served over MCP.

pub mod accept;
pub mod agents;
pub mod approval;
mod audit;
pub mod bundle;
pub mod calllog;
pub mod client;
pub mod config;
pub mod filter;
pub mod gitfiles;
pub mod graph;
mod held;
pub mod idle;
pub mod incident;
pub mod inputs;
pub mod local;
pub mod memory;
pub mod migrate;
pub mod pending;
pub mod perms;
pub mod priority;
pub mod requests;
pub mod schedule;
pub mod search;
pub mod server;
pub mod setup;
pub mod store;
pub mod sync;
pub mod tools;
pub mod txn;
pub mod util;
pub mod watch;
pub mod wiki;
pub mod write;
pub mod writer;
