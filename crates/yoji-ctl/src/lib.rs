//! Code shared by the app and yoji-cli: the requests yoji-cli makes and how
//! they are carried out, the local socket the running app answers them on,
//! and the lock that lets only one of the two use the store at a time.
//!
//! The running app holds `yoji.lock` and serves the socket, and yoji-cli
//! sends its requests there. When the app is not running, yoji-cli takes the
//! lock itself and opens the store without migrating it. It then starts only
//! the accounts a request needs, logging in with the password from the
//! system credential store.

pub mod actions;
pub mod config;
pub mod files;
pub mod ipc;
pub mod lang;
pub mod lock;
pub mod log;
pub mod markdown;
pub mod names;
pub mod paths;
pub mod proto;
pub mod secrets;
pub mod service;
pub mod settings;
pub mod track;
