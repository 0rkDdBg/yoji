//! Search for yoji: conversion of text into what the SQLite full-text index
//! stores, the query syntax, and pinyin matching.
//!
//! The index stores Chinese as overlapping character pairs, so any word of
//! two or more characters can be found without a dictionary. Pinyin is not
//! indexed. Instead, ib-matcher checks names and subjects against it at
//! search time, which handles characters with several readings and partially
//! typed syllables.

pub mod pinyin;
pub mod query;
pub mod text;

pub use query::{Field, Query, ServerPart, Term, parse};
pub use text::index_text;
