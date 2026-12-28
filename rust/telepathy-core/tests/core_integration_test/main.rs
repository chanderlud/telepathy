//! Regression tests for a race keep the finding ID in their name, so
//! `-E 'test(race_audit_)'` selects every recreation from an audit.
#![cfg(feature = "integration-testing")]
// Rust 1.99 overflows the default limit of 128 while computing the layout of
// the deeply nested call and session futures.
#![recursion_limit = "256"]

mod blocking;
mod call;
mod chat;
mod common;
mod contact_removal;
mod frontend;
mod media;
mod room;
mod runtime;
mod scripted_peer;
mod session;
mod signals;
