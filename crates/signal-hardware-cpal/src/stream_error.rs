//! Stream-error handling shared by the output and input backends.
//!
//! Since cpal 0.18 the error callback can run on the OS audio thread:
//! CoreAudio reports `Xrun` from its processor-overload listener, which fires
//! on the realtime thread, and other backends report from their audio worker.
//! The callback built here therefore follows the realtime contract. It
//! classifies the error by kind, stores an atomic, and parks a fatal error in
//! a slot through a non-blocking `try_lock`. It never formats, allocates, or
//! blocks; the handle formats the detail on the caller's thread.

use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::{Arc, Mutex};

/// First fatal stream error, formatted on demand by the handle.
pub(crate) type ErrorSlot = Arc<Mutex<Option<cpal::Error>>>;

/// Whether `kind` ends the stream. Xruns, refused realtime promotion, and an
/// automatic reroute to the new default device leave the stream running, so
/// they do not fault it. Everything else, including device loss and
/// invalidation after a format change, faults the stream.
fn is_fatal(kind: cpal::ErrorKind) -> bool {
    !matches!(
        kind,
        cpal::ErrorKind::Xrun | cpal::ErrorKind::RealtimeDenied | cpal::ErrorKind::DeviceChanged
    )
}

/// Build the cpal error callback for one stream. The first fatal error records
/// its detail in `slot` (if empty) before publishing `faulted` into `state`
/// with `Release` ordering so callers polling `state` with `Acquire` see the
/// recorded detail once the slot lock has been released.
pub(crate) fn error_callback(
    state: Arc<AtomicU8>,
    faulted: u8,
    slot: ErrorSlot,
) -> impl FnMut(cpal::Error) + Send + 'static {
    move |error| {
        if !is_fatal(error.kind()) {
            return;
        }
        if state.load(Ordering::Acquire) == faulted {
            return;
        }
        // Record the detail before publishing `faulted` so any handle that
        // observes `Faulted` via `Acquire` sees the completed write after the
        // mutex is unlocked. `try_lock` never blocks, and only filling an
        // empty slot preserves the root cause without dropping a replaced
        // error on the realtime thread.
        if let Ok(mut detail) = slot.try_lock() {
            if detail.is_none() {
                *detail = Some(error);
            }
        }
        state.store(faulted, Ordering::Release);
    }
}

/// Format the recorded fatal error, if any. Runs on the caller's thread.
pub(crate) fn last_error(slot: &ErrorSlot) -> Option<String> {
    slot.lock()
        .ok()
        .and_then(|detail| detail.as_ref().map(ToString::to_string))
}

#[cfg(test)]
mod tests {
    use super::*;

    const RUNNING: u8 = 0;
    const FAULTED: u8 = 2;

    fn callback_with_state() -> (Arc<AtomicU8>, ErrorSlot, impl FnMut(cpal::Error)) {
        let state = Arc::new(AtomicU8::new(RUNNING));
        let slot: ErrorSlot = Arc::new(Mutex::new(None));
        let callback = error_callback(Arc::clone(&state), FAULTED, Arc::clone(&slot));
        (state, slot, callback)
    }

    #[test]
    fn non_fatal_kinds_leave_the_stream_running() {
        let (state, slot, mut callback) = callback_with_state();
        for kind in [
            cpal::ErrorKind::Xrun,
            cpal::ErrorKind::RealtimeDenied,
            cpal::ErrorKind::DeviceChanged,
        ] {
            callback(kind.into());
        }
        assert_eq!(state.load(Ordering::Acquire), RUNNING);
        assert_eq!(last_error(&slot), None);
    }

    #[test]
    fn device_loss_faults_with_detail() {
        let (state, slot, mut callback) = callback_with_state();
        callback(cpal::Error::with_message(
            cpal::ErrorKind::DeviceNotAvailable,
            "Device disconnected",
        ));
        assert_eq!(state.load(Ordering::Acquire), FAULTED);
        assert_eq!(last_error(&slot).as_deref(), Some("Device disconnected"));
    }

    #[test]
    fn stream_invalidation_faults() {
        let (state, slot, mut callback) = callback_with_state();
        callback(cpal::ErrorKind::StreamInvalidated.into());
        assert_eq!(state.load(Ordering::Acquire), FAULTED);
        assert!(last_error(&slot).is_some());
    }

    #[test]
    fn first_fatal_error_wins_and_is_not_overwritten() {
        let (state, slot, mut callback) = callback_with_state();
        callback(cpal::Error::with_message(
            cpal::ErrorKind::DeviceNotAvailable,
            "root cause",
        ));
        callback(cpal::Error::with_message(
            cpal::ErrorKind::StreamInvalidated,
            "follow-up error",
        ));
        assert_eq!(state.load(Ordering::Acquire), FAULTED);
        assert_eq!(last_error(&slot).as_deref(), Some("root cause"));
    }

    #[test]
    fn existing_slot_detail_is_not_overwritten_even_before_faulted_state() {
        let (state, slot, mut callback) = callback_with_state();
        *slot.lock().expect("slot lock") = Some(cpal::Error::with_message(
            cpal::ErrorKind::DeviceNotAvailable,
            "earlier detail",
        ));
        callback(cpal::Error::with_message(
            cpal::ErrorKind::StreamInvalidated,
            "later detail",
        ));
        assert_eq!(state.load(Ordering::Acquire), FAULTED);
        assert_eq!(last_error(&slot).as_deref(), Some("earlier detail"));
    }

    #[test]
    fn contended_slot_still_faults_without_blocking() {
        let (state, slot, mut callback) = callback_with_state();
        let guard = slot.lock().expect("slot lock");
        callback(cpal::Error::with_message(
            cpal::ErrorKind::DeviceNotAvailable,
            "contended error",
        ));
        drop(guard);
        assert_eq!(state.load(Ordering::Acquire), FAULTED);
        assert_eq!(last_error(&slot), None);
    }

    #[test]
    fn detail_is_visible_once_faulted_state_is_observed() {
        for _ in 0..500 {
            let (state, slot, mut callback) = callback_with_state();
            let reader_state = Arc::clone(&state);
            let reader_slot = Arc::clone(&slot);
            let reader = std::thread::spawn(move || {
                while reader_state.load(Ordering::Acquire) != FAULTED {
                    std::hint::spin_loop();
                }
                last_error(&reader_slot)
            });
            callback(cpal::Error::with_message(
                cpal::ErrorKind::DeviceNotAvailable,
                "root cause",
            ));
            let observed = reader.join().expect("reader thread should finish");
            assert_eq!(observed.as_deref(), Some("root cause"));
        }
    }
}
