//! Windows-only tests for the native helpers.

use std::cell::Cell;
use std::ffi::c_void;
use std::rc::Rc;
use std::sync::{Mutex, MutexGuard};

use banana_os::{InstanceGuard, InstanceOutcome};
use tao::event_loop::EventLoopBuilder;
use windows::Win32::UI::WindowsAndMessaging::MSG;

use crate::{
    Win32InstanceGuard, activate_message_id, install_activation_hook, is_message, is_message_id,
    is_message_ref,
};

/// Serializes guard tests because the named mutexes are process-wide.
static GUARD_TEST_LOCK: Mutex<()> = Mutex::new(());

fn guard_lock() -> MutexGuard<'static, ()> {
    GUARD_TEST_LOCK
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// Unique per test and per process, so tests never collide with a real Banana.
fn unique_app_id(label: &str) -> String {
    format!("w3b-{label}-{}", std::process::id())
}

#[test]
fn guard_lifecycle_primary_forwarded_then_primary_after_drop() {
    let _lock = guard_lock();
    let app_id = unique_app_id("lifecycle");

    let mut first = Win32InstanceGuard::new();
    assert_eq!(first.acquire(&app_id), Ok(InstanceOutcome::Primary));

    let mut second = Win32InstanceGuard::new();
    assert_eq!(
        second.acquire(&app_id),
        Ok(InstanceOutcome::ForwardedToPrimary)
    );
    drop(second);

    drop(first);
    let mut third = Win32InstanceGuard::new();
    assert_eq!(third.acquire(&app_id), Ok(InstanceOutcome::Primary));
}

#[test]
fn guard_reacquire_releases_previous_handle() {
    let _lock = guard_lock();
    let app_id = unique_app_id("reacquire");

    let mut guard = Win32InstanceGuard::new();
    assert_eq!(guard.acquire(&app_id), Ok(InstanceOutcome::Primary));
    assert_eq!(guard.acquire(&app_id), Ok(InstanceOutcome::Primary));

    let mut other = Win32InstanceGuard::new();
    assert_eq!(
        other.acquire(&app_id),
        Ok(InstanceOutcome::ForwardedToPrimary)
    );
    drop(other);

    drop(guard);
    let mut after_drop = Win32InstanceGuard::new();
    assert_eq!(after_drop.acquire(&app_id), Ok(InstanceOutcome::Primary));
}

#[test]
fn activate_message_id_is_nonzero_stable_and_registered() {
    let first = activate_message_id();
    let second = activate_message_id();
    assert_ne!(first, 0, "RegisterWindowMessageW did not return an id");
    assert_eq!(first, second);
    assert!(
        (0xC000..=0xFFFF).contains(&first),
        "registered message id {first:#06X} is outside 0xC000..=0xFFFF"
    );
}

#[test]
#[allow(unsafe_code)]
fn is_message_matches_registered_id_only() {
    let id = activate_message_id();
    assert_ne!(id, 0, "RegisterWindowMessageW did not return an id");
    let other_id = if id == u32::MAX { id - 1 } else { id + 1 };

    let matching = MSG {
        message: id,
        ..MSG::default()
    };
    let other = MSG {
        message: other_id,
        ..MSG::default()
    };
    let zero = MSG::default();

    assert!(is_message_id(id, id));
    assert!(!is_message_id(other_id, id));
    assert!(!is_message_id(0, 0));
    assert!(!is_message_id(id, 0));

    assert!(is_message_ref(&matching, id));
    assert!(!is_message_ref(&other, id));
    assert!(!is_message_ref(&zero, 0));
    assert!(!is_message_ref(&zero, id));

    let matching_ptr = std::ptr::from_ref(&matching).cast::<c_void>();
    let other_ptr = std::ptr::from_ref(&other).cast::<c_void>();
    let null_ptr = std::ptr::null::<c_void>();

    // SAFETY: `matching_ptr` comes from a live, initialized `MSG` local that
    // outlives the call and is only read as one `MSG`.
    assert!(unsafe { is_message(matching_ptr, id) });
    // SAFETY: `other_ptr` comes from a live, initialized `MSG` local that
    // outlives the call and is only read as one `MSG`.
    assert!(!unsafe { is_message(other_ptr, id) });
    // SAFETY: a null pointer is explicitly allowed and never dereferenced.
    assert!(!unsafe { is_message(null_ptr, id) });
    // SAFETY: `matching_ptr` comes from a live, initialized `MSG` local; id 0
    // is a valid argument and must never match.
    assert!(!unsafe { is_message(matching_ptr, 0) });
}

#[test]
fn activation_hook_installs_on_tao_builder_without_running_event_loop() {
    let id = activate_message_id();
    assert_ne!(id, 0, "RegisterWindowMessageW did not return an id");

    let activations = Rc::new(Cell::new(0_u32));
    let hook_activations = Rc::clone(&activations);
    let mut builder = EventLoopBuilder::<()>::with_user_event();
    install_activation_hook(&mut builder, id, move || {
        hook_activations.set(hook_activations.get() + 1);
    });

    assert_eq!(
        activations.get(),
        0,
        "installing the hook must not invoke it"
    );
}
