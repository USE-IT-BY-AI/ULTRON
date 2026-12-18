use super::kill_switch::{KillSwitchMonitor, MACOS_VIRTUAL_KEY_ESCAPE};
use super::override_monitor::{TapInputEvent, TapInputKind};
use super::ptt::SafetyError;
use objc2_core_foundation::{
    kCFRunLoopCommonModes, kCFRunLoopDefaultMode, CFMachPort, CFRetained, CFRunLoop,
};
use objc2_core_graphics::{
    CGEvent, CGEventField, CGEventFlags, CGEventMask, CGEventTapLocation, CGEventTapOptions,
    CGEventTapPlacement, CGEventTapProxy, CGEventType,
};
use std::ffi::c_void;
use std::ptr::NonNull;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc};
use std::thread::{self, JoinHandle};

pub type TapEventHandler = Arc<dyn Fn(TapInputEvent) + Send + Sync>;

struct TapContext {
    tx: mpsc::Sender<TapInputEvent>,
    mach_port_ptr: *const CFMachPort,
    kill_switch: Option<KillSwitchMonitor>,
}

const K_CG_EVENT_TAP_DISABLED_BY_USER_INPUT: u32 = 0xFFFF_FFFF;

fn event_mask_for_override_and_kill_switch() -> CGEventMask {
    let types = [
        CGEventType::KeyDown,
        CGEventType::LeftMouseDown,
        CGEventType::RightMouseDown,
        CGEventType::OtherMouseDown,
        CGEventType::ScrollWheel,
        CGEventType::MouseMoved,
        CGEventType::LeftMouseDragged,
        CGEventType::RightMouseDragged,
        CGEventType::OtherMouseDragged,
    ];
    let mut mask: CGEventMask = 0;
    for ty in types {
        mask |= 1u64 << ty.0;
    }
    mask
}

unsafe extern "C-unwind" fn cg_event_tap_callback(
    _proxy: CGEventTapProxy,
    event_type: CGEventType,
    event: NonNull<CGEvent>,
    user_info: *mut c_void,
) -> *mut CGEvent {
    let event_ptr = event.as_ptr();
    if user_info.is_null() {
        return event_ptr;
    }
    let ctx = &*(user_info as *const TapContext);

    if event_type == CGEventType::TapDisabledByTimeout
        || event_type.0 == K_CG_EVENT_TAP_DISABLED_BY_USER_INPUT
    {
        if !ctx.mach_port_ptr.is_null() {
            CGEvent::tap_enable(&*ctx.mach_port_ptr, true);
        }
        return event_ptr;
    }

    let ev_ref = event.as_ref();
    let user_data = CGEvent::integer_value_field(Some(ev_ref), CGEventField::EventSourceUserData);
    let source_pid =
        CGEvent::integer_value_field(Some(ev_ref), CGEventField::EventSourceUnixProcessID);

    let kind = if event_type == CGEventType::KeyDown {
        let keycode = CGEvent::integer_value_field(Some(ev_ref), CGEventField::KeyboardEventKeycode);
        let flags = CGEvent::flags(Some(ev_ref));
        let is_kill_switch = match ctx.kill_switch {
            Some(ref ks) => ks.matches_cgevent_chord(
                keycode,
                flags.contains(CGEventFlags::MaskCommand),
                flags.contains(CGEventFlags::MaskControl),
                flags.contains(CGEventFlags::MaskAlternate),
                flags.contains(CGEventFlags::MaskShift),
            ),
            None => {
                keycode == MACOS_VIRTUAL_KEY_ESCAPE
                    && flags.contains(CGEventFlags::MaskCommand)
                    && flags.contains(CGEventFlags::MaskShift)
            }
        };
        if is_kill_switch {
            TapInputKind::KillSwitchChord
        } else {
            TapInputKind::KeyDown
        }
    } else if event_type == CGEventType::LeftMouseDown
        || event_type == CGEventType::RightMouseDown
        || event_type == CGEventType::OtherMouseDown
    {
        TapInputKind::MouseDown
    } else if event_type == CGEventType::ScrollWheel {
        TapInputKind::ScrollWheel
    } else if event_type == CGEventType::MouseMoved
        || event_type == CGEventType::LeftMouseDragged
        || event_type == CGEventType::RightMouseDragged
        || event_type == CGEventType::OtherMouseDragged
    {
        let loc = CGEvent::location(Some(ev_ref));
        TapInputKind::PointerMoved { x: loc.x, y: loc.y }
    } else {
        return event_ptr;
    };

    let _ = ctx.tx.send(TapInputEvent {
        kind,
        user_data,
        source_pid,
    });
    event_ptr
}

struct SendRunLoop(CFRetained<CFRunLoop>);
unsafe impl Send for SendRunLoop {}

pub struct MacOsCgEventTapHandle {
    run_loop: SendRunLoop,
    stopped: Arc<AtomicBool>,
    tap_thread: Option<JoinHandle<()>>,
    dispatch_thread: Option<JoinHandle<()>>,
}

impl MacOsCgEventTapHandle {
    pub fn start_with_kill_switch(
        kill_switch: Option<KillSwitchMonitor>,
        on_event: TapEventHandler,
    ) -> Result<Self, SafetyError> {
        let (event_tx, event_rx) = mpsc::channel::<TapInputEvent>();
        let (ready_tx, ready_rx) = mpsc::channel::<Result<SendRunLoop, SafetyError>>();
        let stopped = Arc::new(AtomicBool::new(false));
        let loop_stopped = stopped.clone();

        let tap_thread = thread::Builder::new()
            .name("ultron-cgevent-tap".to_string())
            .spawn(move || {
                let mut ctx = Box::new(TapContext {
                    tx: event_tx,
                    mach_port_ptr: std::ptr::null(),
                    kill_switch,
                });
                let ctx_ptr: *mut TapContext = &mut *ctx;

                let Some(mach_port) = (unsafe {
                    CGEvent::tap_create(
                        CGEventTapLocation::SessionEventTap,
                        CGEventTapPlacement::HeadInsertEventTap,
                        CGEventTapOptions::ListenOnly,
                        event_mask_for_override_and_kill_switch(),
                        Some(cg_event_tap_callback),
                        ctx_ptr.cast(),
                    )
                }) else {
                    let _ = ready_tx.send(Err(SafetyError::InputMonitoringDenied));
                    return;
                };

                ctx.mach_port_ptr = (&*mach_port) as *const CFMachPort;
                let Some(run_loop_source) = CFMachPort::new_run_loop_source(None, Some(&mach_port), 0)
                else {
                    let _ = ready_tx.send(Err(SafetyError::HidInit(
                        "CFMachPortCreateRunLoopSource failed for CGEventTap".to_string(),
                    )));
                    return;
                };
                let Some(run_loop) = CFRunLoop::current() else {
                    let _ = ready_tx.send(Err(SafetyError::HidInit(
                        "CFRunLoop::current unavailable on CGEventTap thread".to_string(),
                    )));
                    return;
                };

                unsafe {
                    run_loop.add_source(Some(&run_loop_source), kCFRunLoopCommonModes);
                }
                CGEvent::tap_enable(&mach_port, true);

                let _ = ready_tx.send(Ok(SendRunLoop(run_loop.clone())));
                while !loop_stopped.load(Ordering::SeqCst) {
                    CFRunLoop::run_in_mode(unsafe { kCFRunLoopDefaultMode }, 0.05, false);
                }

                // Clean up tap before dropping ctx so callback never observes dangling user_info.
                CGEvent::tap_enable(&mach_port, false);
                unsafe {
                    run_loop.remove_source(Some(&run_loop_source), kCFRunLoopCommonModes);
                }
                CFMachPort::invalidate(&mach_port);
                drop(run_loop_source);
                drop(mach_port);
                drop(ctx);
            })
            .map_err(|err| {
                SafetyError::HidInit(format!("failed to spawn CGEventTap thread: {err}"))
            })?;

        let run_loop = ready_rx
            .recv()
            .map_err(|err| SafetyError::HidInit(format!("CGEventTap startup channel failed: {err}")))??;

        let dispatch_thread = match thread::Builder::new()
            .name("ultron-cgevent-dispatch".to_string())
            .spawn(move || {
                while let Ok(ev) = event_rx.recv() {
                    on_event(ev);
                }
            }) {
            Ok(thread) => thread,
            Err(err) => {
                stopped.store(true, Ordering::SeqCst);
                run_loop.0.stop();
                let _ = tap_thread.join();
                return Err(SafetyError::HidInit(format!(
                    "failed to spawn CGEventTap dispatch thread: {err}"
                )));
            }
        };

        Ok(Self {
            run_loop,
            stopped,
            tap_thread: Some(tap_thread),
            dispatch_thread: Some(dispatch_thread),
        })
    }
}

impl Drop for MacOsCgEventTapHandle {
    fn drop(&mut self) {
        self.stopped.store(true, Ordering::SeqCst);
        self.run_loop.0.stop();
        if let Some(handle) = self.tap_thread.take() {
            let _ = handle.join();
        }
        if let Some(handle) = self.dispatch_thread.take() {
            let _ = handle.join();
        }
    }
}
