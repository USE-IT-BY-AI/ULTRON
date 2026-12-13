use super::{run_on_main_thread_sync, MainThreadRunner};
use std::sync::Arc;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SecureInputState {
    Clear,
    SecureEventInputActive,
    SecureTextFieldFocused,
}

pub trait SecureInputGuard: Send + Sync {
    fn check(&self) -> SecureInputState;
}

#[derive(Default)]
pub struct MacOsSecureInputGuard {
    main_thread: Option<Arc<dyn MainThreadRunner>>,
}

impl MacOsSecureInputGuard {
    pub fn new(main_thread: Option<Arc<dyn MainThreadRunner>>) -> Self {
        Self { main_thread }
    }
}

#[cfg(target_os = "macos")]
mod imp {
    use super::*;
    use core::ptr::NonNull;
    use objc2_application_services::{AXError, AXUIElement};
    use objc2_core_foundation::{CFRetained, CFString, CFType};

    fn is_secure_event_input_enabled_main_thread(
        runner: Option<&Arc<dyn MainThreadRunner>>,
    ) -> bool {
        extern "C" {
            fn IsSecureEventInputEnabled() -> u8;
        }
        // CarbonEventsCore.h documents IsSecureEventInputEnabled() as NOT thread-safe.
        run_on_main_thread_sync(runner, || unsafe { IsSecureEventInputEnabled() != 0 })
            .unwrap_or(false)
    }

    fn is_focused_element_secure_text_field() -> bool {
        let system_wide = unsafe { AXUIElement::new_system_wide() };
        let _ = unsafe { system_wide.set_messaging_timeout(0.5) };

        let focused_attr = CFString::from_str("AXFocusedUIElement");
        let mut focused_ptr: *const CFType = core::ptr::null();
        let err = unsafe {
            system_wide.copy_attribute_value(&focused_attr, NonNull::from(&mut focused_ptr))
        };
        if err != AXError::Success || focused_ptr.is_null() {
            return false;
        }
        let focused_cf =
            unsafe { CFRetained::from_raw(NonNull::new_unchecked(focused_ptr as *mut CFType)) };
        let Some(focused_ax) = focused_cf.downcast_ref::<AXUIElement>() else {
            return false;
        };
        let _ = unsafe { focused_ax.set_messaging_timeout(0.5) };

        let subrole_attr = CFString::from_str("AXSubrole");
        let mut subrole_ptr: *const CFType = core::ptr::null();
        let err = unsafe {
            focused_ax.copy_attribute_value(&subrole_attr, NonNull::from(&mut subrole_ptr))
        };
        if err != AXError::Success || subrole_ptr.is_null() {
            return false;
        }
        let subrole_cf =
            unsafe { CFRetained::from_raw(NonNull::new_unchecked(subrole_ptr as *mut CFType)) };
        subrole_cf
            .downcast_ref::<CFString>()
            .is_some_and(|s| s.to_string() == "AXSecureTextField")
    }

    pub fn check_secure_input(runner: Option<&Arc<dyn MainThreadRunner>>) -> SecureInputState {
        if is_secure_event_input_enabled_main_thread(runner) {
            return SecureInputState::SecureEventInputActive;
        }
        if is_focused_element_secure_text_field() {
            return SecureInputState::SecureTextFieldFocused;
        }
        SecureInputState::Clear
    }
}

impl SecureInputGuard for MacOsSecureInputGuard {
    #[cfg(target_os = "macos")]
    fn check(&self) -> SecureInputState {
        imp::check_secure_input(self.main_thread.as_ref())
    }

    #[cfg(not(target_os = "macos"))]
    fn check(&self) -> SecureInputState {
        SecureInputState::Clear
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    struct RecordingRunner(AtomicUsize);
    impl MainThreadRunner for RecordingRunner {
        fn dispatch(&self, task: Box<dyn FnOnce() + Send + 'static>) -> Result<(), String> {
            self.0.fetch_add(1, Ordering::SeqCst);
            task();
            Ok(())
        }
    }

    #[test]
    fn secure_input_guard_dispatches_check_via_main_thread_runner_and_never_panics() {
        let runner = Arc::new(RecordingRunner(AtomicUsize::new(0)));
        let guard = MacOsSecureInputGuard::new(Some(runner.clone()));
        let state = guard.check();
        assert!(matches!(
            state,
            SecureInputState::Clear
                | SecureInputState::SecureEventInputActive
                | SecureInputState::SecureTextFieldFocused
        ));
        #[cfg(target_os = "macos")]
        if objc2::MainThreadMarker::new().is_none() {
            assert_eq!(runner.0.load(Ordering::SeqCst), 1);
        }

        // Without runner off main thread, safely skips non-thread-safe Carbon call without crashing.
        let headless = MacOsSecureInputGuard::new(None);
        let _ = headless.check();
    }
}
