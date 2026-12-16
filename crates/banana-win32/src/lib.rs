//! banana-win32: the native Windows message box, the single-instance guard,
//! and the activation message helpers used by the Banana desktop shell.
//!
//! This crate is the only workspace member allowed to call Win32 functions
//! directly. Every `unsafe` block sits behind a function-level
//! `#[allow(unsafe_code)]` and a `// SAFETY:` comment naming its invariant.

mod activation;
#[cfg(windows)]
mod instance;
#[cfg(not(windows))]
#[path = "instance_stub.rs"]
mod instance;
mod message_box;

#[cfg(all(test, windows))]
mod tests;

#[cfg(windows)]
pub use activation::is_message_ref;
pub use activation::{activate_message_id, install_activation_hook, is_message, is_message_id};
pub use instance::Win32InstanceGuard;
pub use message_box::message_box;
