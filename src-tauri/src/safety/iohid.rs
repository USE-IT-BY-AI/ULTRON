use super::ptt::{
    HidEventCallback, HidEventSource, HidInputAdapter, HidKeyEvent, HidKeyUsage, HidListenerHandle,
    SafetyError,
};
use core_foundation_sys::array::{kCFTypeArrayCallBacks, CFArrayCreate, CFArrayRef};
use core_foundation_sys::base::{kCFAllocatorDefault, CFAllocatorRef, CFRelease, CFTypeRef};
use core_foundation_sys::dictionary::{
    kCFTypeDictionaryKeyCallBacks, kCFTypeDictionaryValueCallBacks, CFDictionaryCreate,
    CFDictionaryRef,
};
use core_foundation_sys::number::{kCFNumberSInt32Type, CFNumberCreate};
use core_foundation_sys::runloop::{
    kCFRunLoopDefaultMode, CFRunLoopGetCurrent, CFRunLoopRef, CFRunLoopRunInMode, CFRunLoopStop,
};
use core_foundation_sys::string::{CFStringCreateWithBytes, kCFStringEncodingUTF8, CFStringRef};
use std::ffi::c_void;
use std::ptr;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc};
use std::thread::{self, JoinHandle};

#[allow(non_camel_case_types)]
type IOHIDManagerRef = *mut c_void;
#[allow(non_camel_case_types)]
type IOHIDValueRef = *mut c_void;
#[allow(non_camel_case_types)]
type IOHIDElementRef = *mut c_void;
#[allow(non_camel_case_types)]
type IOReturn = i32;
#[allow(non_camel_case_types)]
type IOOptionBits = u32;

const K_IO_RETURN_SUCCESS: IOReturn = 0;
const K_IO_HID_OPTIONS_TYPE_NONE: IOOptionBits = 0;
const K_IO_HID_REQUEST_TYPE_LISTEN_EVENT: u32 = 1;
const K_IO_HID_ACCESS_TYPE_GRANTED: u32 = 0;

/// Returns raw `IOHIDCheckAccess(kIOHIDRequestTypeListenEvent)` status
/// (`0` = granted, `1` = denied, `2` = unknown / not determined).
pub fn check_input_monitoring_access_code() -> u32 {
    unsafe { IOHIDCheckAccess(K_IO_HID_REQUEST_TYPE_LISTEN_EVENT) }
}

const K_HID_PAGE_GENERIC_DESKTOP: i32 = 0x01;
const K_HID_USAGE_GD_KEYBOARD: i32 = 0x06;
const K_HID_USAGE_GD_KEYPAD: i32 = 0x07;

type IOHIDValueCallback = unsafe extern "C" fn(
    context: *mut c_void,
    result: IOReturn,
    sender: *mut c_void,
    value: IOHIDValueRef,
);

#[link(name = "IOKit", kind = "framework")]
extern "C" {
    fn IOHIDCheckAccess(request_type: u32) -> u32;
    fn IOHIDManagerCreate(allocator: CFAllocatorRef, options: IOOptionBits) -> IOHIDManagerRef;
    fn IOHIDManagerSetDeviceMatchingMultiple(manager: IOHIDManagerRef, multiple: CFArrayRef);
    fn IOHIDManagerRegisterInputValueCallback(
        manager: IOHIDManagerRef,
        callback: Option<IOHIDValueCallback>,
        context: *mut c_void,
    );
    fn IOHIDManagerScheduleWithRunLoop(
        manager: IOHIDManagerRef,
        run_loop: CFRunLoopRef,
        run_loop_mode: CFStringRef,
    );
    fn IOHIDManagerUnscheduleFromRunLoop(
        manager: IOHIDManagerRef,
        run_loop: CFRunLoopRef,
        run_loop_mode: CFStringRef,
    );
    fn IOHIDManagerOpen(manager: IOHIDManagerRef, options: IOOptionBits) -> IOReturn;
    fn IOHIDManagerClose(manager: IOHIDManagerRef, options: IOOptionBits) -> IOReturn;
    fn IOHIDValueGetElement(value: IOHIDValueRef) -> IOHIDElementRef;
    fn IOHIDValueGetIntegerValue(value: IOHIDValueRef) -> isize;
    fn IOHIDElementGetUsagePage(element: IOHIDElementRef) -> u32;
    fn IOHIDElementGetUsage(element: IOHIDElementRef) -> u32;
}

unsafe fn cf_string(s: &str) -> CFStringRef {
    CFStringCreateWithBytes(
        kCFAllocatorDefault,
        s.as_ptr(),
        s.len() as isize,
        kCFStringEncodingUTF8,
        0,
    )
}

unsafe fn build_usage_dict(page: i32, usage: i32) -> CFDictionaryRef {
    let page_key = cf_string("DeviceUsagePage");
    let usage_key = cf_string("DeviceUsage");
    let page_num = CFNumberCreate(
        kCFAllocatorDefault,
        kCFNumberSInt32Type,
        (&page as *const i32).cast(),
    );
    let usage_num = CFNumberCreate(
        kCFAllocatorDefault,
        kCFNumberSInt32Type,
        (&usage as *const i32).cast(),
    );
    let keys = [page_key as *const c_void, usage_key as *const c_void];
    let vals = [page_num as *const c_void, usage_num as *const c_void];
    let dict = CFDictionaryCreate(
        kCFAllocatorDefault,
        keys.as_ptr(),
        vals.as_ptr(),
        2,
        &kCFTypeDictionaryKeyCallBacks,
        &kCFTypeDictionaryValueCallBacks,
    );
    CFRelease(page_key as CFTypeRef);
    CFRelease(usage_key as CFTypeRef);
    CFRelease(page_num as CFTypeRef);
    CFRelease(usage_num as CFTypeRef);
    dict
}

unsafe extern "C" fn hid_input_value_callback(
    context: *mut c_void,
    result: IOReturn,
    _sender: *mut c_void,
    value: IOHIDValueRef,
) {
    if result != K_IO_RETURN_SUCCESS || context.is_null() || value.is_null() {
        return;
    }
    let element = IOHIDValueGetElement(value);
    if element.is_null() {
        return;
    }
    let usage_page = IOHIDElementGetUsagePage(element);
    let usage = IOHIDElementGetUsage(element);
    let pressed = IOHIDValueGetIntegerValue(value) != 0;

    let callback = &*(context as *const HidEventCallback);
    callback(HidKeyEvent {
        key: HidKeyUsage { usage_page, usage },
        pressed,
        source: HidEventSource::PhysicalHid,
    });
}

struct SendRunLoop(CFRunLoopRef);
unsafe impl Send for SendRunLoop {}

pub struct MacOsIoHidAdapter;

struct IoHidListenerHandle {
    run_loop: SendRunLoop,
    stopped: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl HidListenerHandle for IoHidListenerHandle {}

impl Drop for IoHidListenerHandle {
    fn drop(&mut self) {
        self.stopped.store(true, Ordering::SeqCst);
        unsafe {
            if !self.run_loop.0.is_null() {
                CFRunLoopStop(self.run_loop.0);
            }
        }
        if let Some(handle) = self.thread.take() {
            let _ = handle.join();
        }
    }
}

impl HidInputAdapter for MacOsIoHidAdapter {
    fn start_keyboard_listener(
        &self,
        on_event: HidEventCallback,
    ) -> Result<Box<dyn HidListenerHandle>, SafetyError> {
        let access = unsafe { IOHIDCheckAccess(K_IO_HID_REQUEST_TYPE_LISTEN_EVENT) };
        if access != K_IO_HID_ACCESS_TYPE_GRANTED {
            return Err(SafetyError::InputMonitoringDenied);
        }

        let stopped = Arc::new(AtomicBool::new(false));
        let loop_stopped = stopped.clone();
        let (ready_tx, ready_rx) = mpsc::channel::<Result<SendRunLoop, SafetyError>>();
        let thread = thread::Builder::new()
            .name("ultron-iohid-ptt".to_string())
            .spawn(move || unsafe {
                let manager = IOHIDManagerCreate(kCFAllocatorDefault, K_IO_HID_OPTIONS_TYPE_NONE);
                if manager.is_null() {
                    let _ = ready_tx.send(Err(SafetyError::HidInit(
                        "IOHIDManagerCreate returned null".to_string(),
                    )));
                    return;
                }

                let kb_dict = build_usage_dict(K_HID_PAGE_GENERIC_DESKTOP, K_HID_USAGE_GD_KEYBOARD);
                let kp_dict = build_usage_dict(K_HID_PAGE_GENERIC_DESKTOP, K_HID_USAGE_GD_KEYPAD);
                let dicts = [kb_dict as *const c_void, kp_dict as *const c_void];
                let matching = CFArrayCreate(
                    kCFAllocatorDefault,
                    dicts.as_ptr(),
                    2,
                    &kCFTypeArrayCallBacks,
                );
                IOHIDManagerSetDeviceMatchingMultiple(manager, matching);
                CFRelease(matching as CFTypeRef);
                CFRelease(kb_dict as CFTypeRef);
                CFRelease(kp_dict as CFTypeRef);

                let ctx_box = Box::new(on_event);
                let ctx_ptr = Box::into_raw(ctx_box) as *mut c_void;
                IOHIDManagerRegisterInputValueCallback(
                    manager,
                    Some(hid_input_value_callback),
                    ctx_ptr,
                );

                let open_status = IOHIDManagerOpen(manager, K_IO_HID_OPTIONS_TYPE_NONE);
                if open_status != K_IO_RETURN_SUCCESS {
                    IOHIDManagerRegisterInputValueCallback(manager, None, ptr::null_mut());
                    drop(Box::from_raw(ctx_ptr as *mut HidEventCallback));
                    CFRelease(manager as CFTypeRef);
                    let _ = ready_tx.send(Err(SafetyError::HidInit(format!(
                        "IOHIDManagerOpen failed with IOReturn {open_status}"
                    ))));
                    return;
                }

                let run_loop = CFRunLoopGetCurrent();
                IOHIDManagerScheduleWithRunLoop(manager, run_loop, kCFRunLoopDefaultMode);
                let _ = ready_tx.send(Ok(SendRunLoop(run_loop)));

                while !loop_stopped.load(Ordering::SeqCst) {
                    CFRunLoopRunInMode(kCFRunLoopDefaultMode, 0.05, 0);
                }

                IOHIDManagerUnscheduleFromRunLoop(manager, run_loop, kCFRunLoopDefaultMode);
                IOHIDManagerRegisterInputValueCallback(manager, None, ptr::null_mut());
                let _ = IOHIDManagerClose(manager, K_IO_HID_OPTIONS_TYPE_NONE);
                CFRelease(manager as CFTypeRef);
                drop(Box::from_raw(ctx_ptr as *mut HidEventCallback));
            })
            .map_err(|e| SafetyError::HidInit(format!("failed to spawn HID runloop thread: {e}")))?;

        let run_loop = ready_rx
            .recv()
            .map_err(|e| SafetyError::HidInit(format!("HID thread exited early: {e}")))??;

        Ok(Box::new(IoHidListenerHandle {
            run_loop,
            stopped,
            thread: Some(thread),
        }))
    }
}
