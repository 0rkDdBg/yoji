//! CardDAV and CalDAV clients for address books and calendars, and vCard
//! files.
//!
//! - [`discover`]: finds the user's address books and calendars, starting
//!   from a provider's server or the mail domain.
//! - [`carddav::sync_book`]: two-way sync of an address book.
//! - [`caldav`]: adds meeting invitations to a calendar and removes them.

pub mod caldav;
pub mod carddav;
mod client;
pub mod discover;
pub mod vcard;
pub mod xml;

pub use client::{Client, Error, Login, Put, Reply};
pub use discover::{Found, Kind, discover, known, start_url};

#[cfg(test)]
mod tests;
