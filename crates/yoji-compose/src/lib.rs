//! Mail composition for yoji. The crate builds the MIME message that goes to
//! the SMTP server and the drafts folder, parses addresses as the user types
//! them, and prepares the initial content of replies and forwards.
//!
//! Messages are built by hand rather than with lettre's builder, to control
//! what Chinese mail clients read:
//!
//! - subjects and names as RFC 2047 encoded words;
//! - attachment names in both forms, RFC 2047 in Content-Type and RFC 2231 in
//!   Content-Disposition, as Thunderbird does;
//! - pasted images as `cid:` parts.

mod address;
mod date;
mod header;
mod message;
pub mod reply;
mod resend;
mod types;
mod words;

pub use address::{Address, Mailto, parse_address, parse_addresses, parse_mailto};
pub use date::{chinese_date, english_date, rfc5322_date};
pub use message::{Attachment, Message, crlf_bytes, data_url, new_message_id};
pub use resend::{Receipt, redirect};
pub use types::content_type;
pub use words::{english, set_english};
