use super::files::expand_tilde_path;
use super::shortcuts::{MacOsShortcutsAdapter, ShortcutsAdapter};
use super::utilities::current_bundle_identifier;
use super::{
    dlopen_sym, run_checked_command, run_osascript, try_private_with_fallback, wait_slot_timeout,
    AsyncResultSlot, FallbackOutcome, OsToolError,
};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AudioVolumeState {
    pub output_volume: u8,
    pub muted: bool,
    pub input_volume: Option<u8>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AudioDeviceInfo {
    pub id: u32,
    pub name: String,
    pub is_output: bool,
    pub is_input: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MediaPlaybackCommand {
    PlayPause,
    Play,
    Pause,
    NextTrack,
    PreviousTrack,
    NowPlaying,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MediaApp {
    Music,
    Spotify,
    Tv,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ScreenshotOptions {
    pub output_path: Option<String>,
    pub to_clipboard: bool,
    pub selection: bool,
    pub window_id: Option<u32>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RecordingKind {
    Screen,
    Audio,
    Movie,
    VoiceMemo,
}

pub trait MediaAdapter: Send + Sync {
    fn get_volume(&self) -> Result<AudioVolumeState, OsToolError>;
    fn set_volume(&self, percent: u8) -> Result<u8, OsToolError>;
    fn adjust_volume(&self, delta: i16) -> Result<u8, OsToolError>;
    fn set_mute(&self, muted: Option<bool>) -> Result<bool, OsToolError>;
    fn set_mic_volume(&self, percent: u8) -> Result<u8, OsToolError>;
    fn list_audio_devices(&self) -> Result<Vec<AudioDeviceInfo>, OsToolError>;
    fn switch_audio_device(&self, name: &str, is_input: bool) -> Result<String, OsToolError>;
    fn media_playback(
        &self,
        cmd: MediaPlaybackCommand,
    ) -> Result<FallbackOutcome<String>, OsToolError>;
    fn control_media_app(
        &self,
        app: MediaApp,
        action: &str,
        query: Option<&str>,
    ) -> Result<String, OsToolError>;
    fn speak_text(&self, text: &str, voice: Option<&str>, rate: Option<u32>) -> Result<(), OsToolError>;
    fn play_sound(&self, path: &str) -> Result<String, OsToolError>;
    fn take_screenshot(
        &self,
        opts: &ScreenshotOptions,
    ) -> Result<FallbackOutcome<String>, OsToolError>;
    fn start_recording(
        &self,
        kind: RecordingKind,
        output_path: Option<&str>,
    ) -> Result<String, OsToolError>;
    fn start_recording_localized(
        &self,
        kind: RecordingKind,
        output_path: Option<&str>,
        _ar: bool,
    ) -> Result<String, OsToolError> {
        self.start_recording(kind, output_path)
    }
    fn stop_recording(&self) -> Result<String, OsToolError>;
    fn stop_recording_localized(&self, _ar: bool) -> Result<String, OsToolError> {
        self.stop_recording()
    }
}

pub(crate) trait MediaPrivateHooks: Send + Sync {
    fn private_media_remote(&self, cmd: MediaPlaybackCommand) -> Result<String, OsToolError>;
    fn public_media_fallback(&self, cmd: MediaPlaybackCommand) -> Result<String, OsToolError>;
    fn native_screen_capture(&self, output_path: &str) -> Result<String, OsToolError>;
    fn public_screencapture_fallback(&self, opts: &ScreenshotOptions) -> Result<String, OsToolError>;
    fn start_quicktime_recording(&self, kind_arg: &str) -> Result<String, OsToolError> {
        let script = r#"on run argv
set recKind to item 1 of argv
tell application "QuickTime Player"
    activate
    if recKind is "screen" then
        set recDoc to new screen recording
    else if recKind is "audio" then
        set recDoc to new audio recording
    else
        set recDoc to new movie recording
    end if
    start recDoc
end tell
end run"#;
        run_osascript(script, &[kind_arg], "start QuickTime recording")?;
        Ok(kind_arg.to_string())
    }
}

pub(crate) fn record_if_screen_recording_reauth(code: Option<i64>, message: &str) -> bool {
    if crate::os_tools::ax_tree::is_screen_recording_reauth_error(code, message) {
        crate::settings::tcc::record_screen_recording_reauth_required();
        true
    } else {
        false
    }
}

#[derive(Default)]
struct LiveMediaHooks;

#[cfg(target_os = "macos")]
mod coreaudio_imp {
    use super::*;
    use core_foundation_sys::base::{CFRelease, CFTypeRef};
    use core_foundation_sys::string::{kCFStringEncodingUTF8, CFStringGetCString, CFStringRef};
    use objc2_core_audio::{
        kAudioDevicePropertyMute, kAudioDevicePropertyStreams, kAudioDevicePropertyVolumeScalar,
        kAudioHardwarePropertyDefaultInputDevice, kAudioHardwarePropertyDefaultOutputDevice,
        kAudioHardwarePropertyDevices, kAudioObjectPropertyElementMain, kAudioObjectPropertyName,
        kAudioObjectPropertyScopeGlobal, kAudioObjectPropertyScopeInput,
        kAudioObjectPropertyScopeOutput, kAudioObjectSystemObject, AudioObjectGetPropertyData,
        AudioObjectGetPropertyDataSize, AudioObjectID, AudioObjectPropertyAddress,
        AudioObjectSetPropertyData,
    };
    use std::ffi::c_void;
    use std::mem::size_of;
    use std::ptr::{null, NonNull};

    fn default_device(selector: u32) -> Result<AudioObjectID, OsToolError> {
        let addr = AudioObjectPropertyAddress {
            mSelector: selector,
            mScope: kAudioObjectPropertyScopeGlobal,
            mElement: kAudioObjectPropertyElementMain,
        };
        let mut device_id: AudioObjectID = 0;
        let mut size = size_of::<AudioObjectID>() as u32;
        let status = unsafe {
            AudioObjectGetPropertyData(
                kAudioObjectSystemObject as AudioObjectID,
                NonNull::from(&addr),
                0,
                null(),
                NonNull::from(&mut size),
                NonNull::from(&mut device_id).cast(),
            )
        };
        if status != 0 || device_id == 0 {
            return Err(OsToolError::Execution(format!(
                "CoreAudio default device query failed ({status})"
            )));
        }
        Ok(device_id)
    }

    fn device_name(device_id: AudioObjectID) -> Option<String> {
        let addr = AudioObjectPropertyAddress {
            mSelector: kAudioObjectPropertyName,
            mScope: kAudioObjectPropertyScopeGlobal,
            mElement: kAudioObjectPropertyElementMain,
        };
        let mut cf_name: CFStringRef = null();
        let mut size = size_of::<CFStringRef>() as u32;
        let status = unsafe {
            AudioObjectGetPropertyData(
                device_id,
                NonNull::from(&addr),
                0,
                null(),
                NonNull::from(&mut size),
                NonNull::from(&mut cf_name).cast(),
            )
        };
        if status != 0 || cf_name.is_null() {
            return None;
        }
        let mut buf = [0i8; 256];
        let ok = unsafe { CFStringGetCString(cf_name, buf.as_mut_ptr(), buf.len() as isize, kCFStringEncodingUTF8) };
        unsafe { CFRelease(cf_name as CFTypeRef) };
        if ok == 0 {
            return None;
        }
        let cstr = unsafe { std::ffi::CStr::from_ptr(buf.as_ptr()) };
        Some(cstr.to_string_lossy().to_string())
    }

    fn has_streams(device_id: AudioObjectID, scope: u32) -> bool {
        let addr = AudioObjectPropertyAddress {
            mSelector: kAudioDevicePropertyStreams,
            mScope: scope,
            mElement: kAudioObjectPropertyElementMain,
        };
        let mut size: u32 = 0;
        let status = unsafe {
            AudioObjectGetPropertyDataSize(
                device_id,
                NonNull::from(&addr),
                0,
                null(),
                NonNull::from(&mut size),
            )
        };
        status == 0 && size > 0
    }

    pub fn list_devices() -> Result<Vec<AudioDeviceInfo>, OsToolError> {
        let addr = AudioObjectPropertyAddress {
            mSelector: kAudioHardwarePropertyDevices,
            mScope: kAudioObjectPropertyScopeGlobal,
            mElement: kAudioObjectPropertyElementMain,
        };
        let mut size: u32 = 0;
        let status = unsafe {
            AudioObjectGetPropertyDataSize(
                kAudioObjectSystemObject as AudioObjectID,
                NonNull::from(&addr),
                0,
                null(),
                NonNull::from(&mut size),
            )
        };
        if status != 0 || size == 0 {
            return Err(OsToolError::Execution(format!(
                "CoreAudio device enumeration failed ({status})"
            )));
        }
        let count = (size as usize) / size_of::<AudioObjectID>();
        let mut ids = vec![0u32; count];
        let status2 = unsafe {
            AudioObjectGetPropertyData(
                kAudioObjectSystemObject as AudioObjectID,
                NonNull::from(&addr),
                0,
                null(),
                NonNull::from(&mut size),
                NonNull::new(ids.as_mut_ptr() as *mut c_void).ok_or_else(|| {
                    OsToolError::Execution("empty CoreAudio device allocation".to_string())
                })?,
            )
        };
        if status2 != 0 {
            return Err(OsToolError::Execution(format!(
                "CoreAudio device list read failed ({status2})"
            )));
        }
        let out = ids
            .into_iter()
            .filter_map(|id| {
                let name = device_name(id)?;
                Some(AudioDeviceInfo {
                    id,
                    name,
                    is_output: has_streams(id, kAudioObjectPropertyScopeOutput),
                    is_input: has_streams(id, kAudioObjectPropertyScopeInput),
                })
            })
            .collect();
        Ok(out)
    }

    pub fn switch_default_device(query: &str, is_input: bool) -> Result<String, OsToolError> {
        let clean = query.trim().to_lowercase();
        if clean.is_empty() {
            return Err(OsToolError::InvalidInput("device_name cannot be empty".to_string()));
        }
        let devices = list_devices()?;
        let matched = devices
            .into_iter()
            .find(|d| {
                (if is_input { d.is_input } else { d.is_output })
                    && d.name.to_lowercase().contains(&clean)
            })
            .ok_or_else(|| {
                OsToolError::Execution(format!("no matching audio device found for '{query}'"))
            })?;
        let addr = AudioObjectPropertyAddress {
            mSelector: if is_input {
                kAudioHardwarePropertyDefaultInputDevice
            } else {
                kAudioHardwarePropertyDefaultOutputDevice
            },
            mScope: kAudioObjectPropertyScopeGlobal,
            mElement: kAudioObjectPropertyElementMain,
        };
        let mut id = matched.id;
        let status = unsafe {
            AudioObjectSetPropertyData(
                kAudioObjectSystemObject as AudioObjectID,
                NonNull::from(&addr),
                0,
                null(),
                size_of::<AudioObjectID>() as u32,
                NonNull::from(&mut id).cast(),
            )
        };
        if status != 0 {
            return Err(OsToolError::Execution(format!(
                "CoreAudio default device switch failed ({status})"
            )));
        }
        Ok(matched.name)
    }

    pub fn get_device_scalar_volume(is_input: bool) -> Result<u8, OsToolError> {
        let dev = default_device(if is_input {
            kAudioHardwarePropertyDefaultInputDevice
        } else {
            kAudioHardwarePropertyDefaultOutputDevice
        })?;
        let scope = if is_input {
            kAudioObjectPropertyScopeInput
        } else {
            kAudioObjectPropertyScopeOutput
        };
        for element in [kAudioObjectPropertyElementMain, 1, 2] {
            let addr = AudioObjectPropertyAddress {
                mSelector: kAudioDevicePropertyVolumeScalar,
                mScope: scope,
                mElement: element,
            };
            let mut scalar: f32 = 0.0;
            let mut size = size_of::<f32>() as u32;
            let status = unsafe {
                AudioObjectGetPropertyData(
                    dev,
                    NonNull::from(&addr),
                    0,
                    null(),
                    NonNull::from(&mut size),
                    NonNull::from(&mut scalar).cast(),
                )
            };
            if status == 0 {
                return Ok((scalar.clamp(0.0, 1.0) * 100.0).round() as u8);
            }
        }
        Err(OsToolError::Execution(
            "CoreAudio device does not expose scalar volume".to_string(),
        ))
    }

    pub fn get_device_mute() -> Result<bool, OsToolError> {
        let dev = default_device(kAudioHardwarePropertyDefaultOutputDevice)?;
        let addr = AudioObjectPropertyAddress {
            mSelector: kAudioDevicePropertyMute,
            mScope: kAudioObjectPropertyScopeOutput,
            mElement: kAudioObjectPropertyElementMain,
        };
        let mut muted: u32 = 0;
        let mut size = size_of::<u32>() as u32;
        let status = unsafe {
            AudioObjectGetPropertyData(
                dev,
                NonNull::from(&addr),
                0,
                null(),
                NonNull::from(&mut size),
                NonNull::from(&mut muted).cast(),
            )
        };
        if status != 0 {
            return Err(OsToolError::Execution(format!(
                "CoreAudio mute query failed ({status})"
            )));
        }
        Ok(muted != 0)
    }

    pub fn set_device_scalar_volume(is_input: bool, percent: u8) -> Result<u8, OsToolError> {
        let clamped = percent.min(100);
        let dev = default_device(if is_input {
            kAudioHardwarePropertyDefaultInputDevice
        } else {
            kAudioHardwarePropertyDefaultOutputDevice
        })?;
        let scope = if is_input {
            kAudioObjectPropertyScopeInput
        } else {
            kAudioObjectPropertyScopeOutput
        };
        let mut scalar: f32 = f32::from(clamped) / 100.0;
        let mut updated = false;
        for element in [kAudioObjectPropertyElementMain, 1, 2] {
            let addr = AudioObjectPropertyAddress {
                mSelector: kAudioDevicePropertyVolumeScalar,
                mScope: scope,
                mElement: element,
            };
            let status = unsafe {
                AudioObjectSetPropertyData(
                    dev,
                    NonNull::from(&addr),
                    0,
                    null(),
                    size_of::<f32>() as u32,
                    NonNull::from(&mut scalar).cast(),
                )
            };
            if status == 0 {
                updated = true;
            }
        }
        if !updated {
            return Err(OsToolError::Execution(
                "CoreAudio device does not expose scalar volume property".to_string(),
            ));
        }
        Ok(clamped)
    }

    pub fn set_device_mute(muted: bool) -> Result<bool, OsToolError> {
        let dev = default_device(kAudioHardwarePropertyDefaultOutputDevice)?;
        let mut val: u32 = u32::from(muted);
        let addr = AudioObjectPropertyAddress {
            mSelector: kAudioDevicePropertyMute,
            mScope: kAudioObjectPropertyScopeOutput,
            mElement: kAudioObjectPropertyElementMain,
        };
        let status = unsafe {
            AudioObjectSetPropertyData(
                dev,
                NonNull::from(&addr),
                0,
                null(),
                size_of::<u32>() as u32,
                NonNull::from(&mut val).cast(),
            )
        };
        if status != 0 {
            return Err(OsToolError::Execution(format!(
                "CoreAudio mute update failed ({status})"
            )));
        }
        Ok(muted)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct SckCaptureError {
    pub code: Option<i64>,
    pub message: String,
}

#[cfg(target_os = "macos")]
mod media_priv {
    use super::*;
    use crate::os_tools::ax_tree;
    use block2::RcBlock;
    use objc2::AnyThread;
    use objc2_app_kit::{NSBitmapImageFileType, NSBitmapImageRep};
    use objc2_core_graphics::CGImage;
    use objc2_foundation::{NSDictionary, NSError};
    use objc2_screen_capture_kit::{
        SCContentFilter, SCScreenshotManager, SCShareableContent, SCStreamConfiguration,
    };
    use std::ffi::c_void;
    use std::sync::{Arc, Condvar, Mutex};

    pub fn send_media_remote(cmd: MediaPlaybackCommand) -> Result<String, OsToolError> {
        let mr_cmd: u32 = match cmd {
            MediaPlaybackCommand::Play => 0,
            MediaPlaybackCommand::Pause => 1,
            MediaPlaybackCommand::PlayPause => 2,
            MediaPlaybackCommand::NextTrack => 4,
            MediaPlaybackCommand::PreviousTrack => 5,
            MediaPlaybackCommand::NowPlaying => {
                return Err(OsToolError::Execution(
                    "NowPlaying uses public player bridge".to_string(),
                ));
            }
        };
        let sym = dlopen_sym(
            c"/System/Library/PrivateFrameworks/MediaRemote.framework/MediaRemote",
            c"MRMediaRemoteSendCommand",
        )
        .ok_or_else(|| OsToolError::Execution("MediaRemote command unavailable".to_string()))?;
        let send_fn: unsafe extern "C" fn(u32, *const c_void) -> u8 =
            unsafe { std::mem::transmute(sym) };
        let ok = unsafe { send_fn(mr_cmd, std::ptr::null()) != 0 };
        if !ok {
            return Err(OsToolError::Execution(
                "MediaRemote command rejected".to_string(),
            ));
        }
        let label = match cmd {
            MediaPlaybackCommand::Play => "Playing media.",
            MediaPlaybackCommand::Pause => "Paused media.",
            MediaPlaybackCommand::PlayPause => "Toggled playback.",
            MediaPlaybackCommand::NextTrack => "Skipped to next track.",
            MediaPlaybackCommand::PreviousTrack => "Returned to previous track.",
            MediaPlaybackCommand::NowPlaying => "",
        };
        Ok(label.to_string())
    }

    type SckBytesSlot =
        AsyncResultSlot<Result<(Vec<u8>, ax_tree::ScreenCaptureMetadata), SckCaptureError>>;

    fn frontmost_window_center_quartz() -> Option<(f64, f64)> {
        use objc2_app_kit::NSWorkspace;
        let front = NSWorkspace::sharedWorkspace().frontmostApplication()?;
        let pid = front.processIdentifier();
        let wins = super::super::windows::list_windows_for_pid(pid).ok()?;
        let win = wins.into_iter().find(|w| w.is_onscreen && w.bounds.width > 0.0 && w.bounds.height > 0.0)?;
        Some((
            win.bounds.x + win.bounds.width / 2.0,
            win.bounds.y + win.bounds.height / 2.0,
        ))
    }

    pub fn capture_sck_png_bytes(
    ) -> Result<(Vec<u8>, ax_tree::ScreenCaptureMetadata), SckCaptureError> {
        use objc2_core_graphics::CGDisplayBounds;

        let bundle_id = current_bundle_identifier();
        if bundle_id.is_none() {
            return Err(SckCaptureError {
                code: None,
                message: "ScreenCaptureKit requires bundled .app context".to_string(),
            });
        }

        let target_center = frontmost_window_center_quartz();
        let img_slot: SckBytesSlot = Arc::new((Mutex::new(None), Condvar::new()));
        let sc_slot = img_slot.clone();
        let sc_block = RcBlock::new(
            move |content: *mut SCShareableContent, err: *mut NSError| {
                let publish_err = |code: Option<i64>, msg: String| {
                    if let Ok(mut guard) = sc_slot.0.lock() {
                        *guard = Some(Err(SckCaptureError { code, message: msg }));
                        sc_slot.1.notify_all();
                    }
                };
                if content.is_null() {
                    let (code, msg) = if !err.is_null() {
                        let e = unsafe { &*err };
                        (Some(e.code() as i64), e.localizedDescription().to_string())
                    } else {
                        (None, "ScreenCaptureKit returned empty content".to_string())
                    };
                    publish_err(code, msg);
                    return;
                }
                let content_ref = unsafe { &*content };
                let displays = unsafe { content_ref.displays() };
                // Select the display containing the frontmost window center for multi-display accuracy.
                let selected_display = target_center
                    .and_then(|(cx, cy)| {
                        displays.iter().find(|d| {
                            let b = CGDisplayBounds(unsafe { d.displayID() });
                            cx >= b.origin.x
                                && cx < b.origin.x + b.size.width
                                && cy >= b.origin.y
                                && cy < b.origin.y + b.size.height
                        })
                    })
                    .or_else(|| displays.firstObject());
                let Some(display) = selected_display else {
                    publish_err(None, "no display returned by ScreenCaptureKit".to_string());
                    return;
                };
                let display_id = unsafe { display.displayID() };
                let bounds = CGDisplayBounds(display_id);
                let logical_width = unsafe { display.width() } as f64;
                let logical_height = unsafe { display.height() } as f64;
                let all_windows = unsafe { content_ref.windows() };
                let excluded_windows: Vec<_> = all_windows
                    .iter()
                    .filter(|win| {
                        unsafe { win.owningApplication() }
                            .map(|app| {
                                let bid = unsafe { app.bundleIdentifier().to_string() };
                                is_password_manager_bundle(&bid)
                            })
                            .unwrap_or(false)
                    })
                    .collect();
                let excluded_arr = objc2_foundation::NSArray::from_retained_slice(&excluded_windows);
                let filter = unsafe {
                    SCContentFilter::initWithDisplay_excludingWindows(
                        SCContentFilter::alloc(),
                        &display,
                        &excluded_arr,
                    )
                };
                let scale = f64::from(unsafe { filter.pointPixelScale() }).max(1.0);
                let target_w = (logical_width * scale).round() as usize;
                let target_h = (logical_height * scale).round() as usize;
                let config = unsafe { SCStreamConfiguration::new() };
                unsafe {
                    config.setWidth(target_w);
                    config.setHeight(target_h);
                }
                let img_cb_slot = sc_slot.clone();
                let img_block = RcBlock::new(move |cg_ptr: *mut CGImage, img_err: *mut NSError| {
                    let outcome = if !cg_ptr.is_null() {
                        let cg_ref = unsafe { &*cg_ptr };
                        let pixel_width = CGImage::width(Some(cg_ref)) as u32;
                        let pixel_height = CGImage::height(Some(cg_ref)) as u32;
                        let rep = NSBitmapImageRep::initWithCGImage(NSBitmapImageRep::alloc(), cg_ref);
                        let props = NSDictionary::new();
                        let data = unsafe {
                            rep.representationUsingType_properties(NSBitmapImageFileType::PNG, &props)
                        };
                        match data {
                            Some(d) => Ok((
                                d.to_vec(),
                                ax_tree::ScreenCaptureMetadata {
                                    display_id,
                                    display_origin_x: bounds.origin.x,
                                    display_origin_y: bounds.origin.y,
                                    logical_width,
                                    logical_height,
                                    pixel_width: pixel_width.max(target_w as u32),
                                    pixel_height: pixel_height.max(target_h as u32),
                                    backing_scale_factor: scale,
                                    frontmost_bundle_id: None,
                                },
                            )),
                            None => Err(SckCaptureError {
                                code: None,
                                message: "failed to encode PNG from CGImage".to_string(),
                            }),
                        }
                    } else if !img_err.is_null() {
                        let e = unsafe { &*img_err };
                        Err(SckCaptureError {
                            code: Some(e.code() as i64),
                            message: e.localizedDescription().to_string(),
                        })
                    } else {
                        Err(SckCaptureError {
                            code: None,
                            message: "ScreenCaptureKit screenshot returned null image".to_string(),
                        })
                    };
                    if let Ok(mut guard) = img_cb_slot.0.lock() {
                        *guard = Some(outcome);
                        img_cb_slot.1.notify_all();
                    }
                });
                unsafe {
                    SCScreenshotManager::captureImageWithFilter_configuration_completionHandler(
                        &filter,
                        &config,
                        Some(&img_block),
                    );
                }
            },
        );
        unsafe {
            SCShareableContent::getShareableContentExcludingDesktopWindows_onScreenWindowsOnly_completionHandler(
                false,
                true,
                &sc_block,
            );
        }
        wait_slot_timeout(
            &img_slot,
            Duration::from_secs(5),
            "ScreenCaptureKit screenshot timed out",
        )
        .map_err(|e| SckCaptureError {
            code: None,
            message: e.to_string(),
        })?
    }

    pub fn capture_screen_frame_via_sck() -> Result<ax_tree::ScreenCaptureFrame, SckCaptureError> {
        use base64::Engine;
        let (png_bytes, metadata) = capture_sck_png_bytes()?;
        Ok(ax_tree::ScreenCaptureFrame {
            png_base64: base64::engine::general_purpose::STANDARD.encode(png_bytes),
            mime_type: "image/png".to_string(),
            metadata,
        })
    }

    pub fn capture_via_screen_capture_kit(output_path: &str) -> Result<String, OsToolError> {
        let (png_bytes, _) = capture_sck_png_bytes().map_err(|err| {
            if record_if_screen_recording_reauth(err.code, &err.message) {
                let ar = crate::safety::confirmation::active_system_language_code() == Some("ar");
                OsToolError::PermissionDenied(ax_tree::screen_recording_reauth_message(ar))
            } else {
                OsToolError::Execution(err.message)
            }
        })?;
        crate::settings::tcc::clear_screen_recording_reauth_required();
        std::fs::write(output_path, png_bytes)
            .map_err(|e| OsToolError::Execution(format!("failed to write screenshot: {e}")))?;
        Ok(output_path.to_string())
    }
}

pub(crate) fn capture_screen_frame_via_sck(
) -> Result<super::ax_tree::ScreenCaptureFrame, SckCaptureError> {
    #[cfg(target_os = "macos")]
    {
        media_priv::capture_screen_frame_via_sck()
    }
    #[cfg(not(target_os = "macos"))]
    {
        Err(SckCaptureError {
            code: None,
            message: "ScreenCaptureKit is macOS only".to_string(),
        })
    }
}

pub fn clamp_volume_percent(raw: i32) -> u8 {
    raw.clamp(0, 100) as u8
}

pub fn default_screenshot_path() -> PathBuf {
    let ts = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    if let Some(home) = std::env::var_os("HOME") {
        PathBuf::from(home)
            .join("Desktop")
            .join(format!("ULTRON-Screenshot-{ts}.png"))
    } else {
        PathBuf::from(format!("/tmp/ULTRON-Screenshot-{ts}.png"))
    }
}

const PASSWORD_MANAGER_BUNDLE_IDS: &[&str] = &[
    "com.1password.1password",
    "com.agilebits.onepassword7",
    "com.bitwarden.desktop",
    "com.apple.keychainaccess",
    "com.apple.passwords",
    "org.keepassxc.keepassxc",
    "com.dashlane.dashlane",
    "com.lastpass.lastpass",
];

pub fn is_password_manager_bundle(bundle_id: &str) -> bool {
    let lower = bundle_id.trim().to_lowercase();
    PASSWORD_MANAGER_BUNDLE_IDS
        .iter()
        .any(|known| lower == *known || lower.starts_with(&format!("{known}.")))
}

pub fn hid_media_key_type(cmd: MediaPlaybackCommand) -> Option<u32> {
    match cmd {
        MediaPlaybackCommand::PlayPause
        | MediaPlaybackCommand::Play
        | MediaPlaybackCommand::Pause => Some(16), // NX_KEYTYPE_PLAY
        MediaPlaybackCommand::NextTrack => Some(17), // NX_KEYTYPE_NEXT
        MediaPlaybackCommand::PreviousTrack => Some(18), // NX_KEYTYPE_PREVIOUS
        MediaPlaybackCommand::NowPlaying => None,
    }
}

fn send_hid_media_key_jxa(key_type: u32) -> Result<(), OsToolError> {
    let script = r#"ObjC.import("AppKit");
ObjC.import("CoreGraphics");
function run(argv) {
    var keyType = parseInt(argv[0], 10);
    [0x0a00, 0x0b00].forEach(function(flags) {
        var ev = $.NSEvent.otherEventWithTypeLocationModifierFlagsTimestampWindowNumberContextSubtypeData1Data2(
            14,
            {x: 0, y: 0},
            flags,
            0,
            0,
            null,
            8,
            (keyType << 16) | flags,
            -1
        );
        $.CGEventPost(0, ev.CGEvent);
    });
}"#;
    let key_arg = key_type.to_string();
    run_checked_command(
        "/usr/bin/osascript",
        &["-l", "JavaScript", "-e", script, "--", &key_arg],
        "post HID media key",
    )?;
    Ok(())
}

fn is_media_app_running(app_name: &str) -> bool {
    let script = r#"on run argv
return application (item 1 of argv) is running
end run"#;
    run_osascript(script, &[app_name], "check running player")
        .map(|s| s.eq_ignore_ascii_case("true"))
        .unwrap_or(false)
}

fn dispatch_player_applescript(
    app_name: &str,
    cmd: MediaPlaybackCommand,
) -> Result<String, OsToolError> {
    let static_app = match app_name {
        "Spotify" => "Spotify",
        "TV" => "TV",
        _ => "Music",
    };
    if matches!(cmd, MediaPlaybackCommand::NowPlaying) {
        let expr = if static_app == "TV" {
            "name of current track"
        } else {
            r#"(name of current track) & " — " & (artist of current track)"#
        };
        let script = format!(r#"tell application "{static_app}" to return {expr}"#);
        return run_osascript(&script, &[], "read current track");
    }

    let verb = match cmd {
        MediaPlaybackCommand::Play => "play",
        MediaPlaybackCommand::Pause => "pause",
        MediaPlaybackCommand::NextTrack => "next track",
        MediaPlaybackCommand::PreviousTrack => "previous track",
        MediaPlaybackCommand::PlayPause => "playpause",
        MediaPlaybackCommand::NowPlaying => unreachable!(),
    };
    let script = format!("tell application \"{static_app}\" to {verb}");
    run_osascript(&script, &[], "control media player")?;
    Ok(format!("{verb} ({static_app})"))
}

pub fn normalize_media_playback_verb(raw: &str) -> MediaPlaybackCommand {
    match raw.trim().to_lowercase().as_str() {
        "play" => MediaPlaybackCommand::Play,
        "pause" => MediaPlaybackCommand::Pause,
        "next" | "next_track" => MediaPlaybackCommand::NextTrack,
        "previous" | "previous_track" => MediaPlaybackCommand::PreviousTrack,
        "now_playing" | "status" => MediaPlaybackCommand::NowPlaying,
        _ => MediaPlaybackCommand::PlayPause,
    }
}

impl MediaPrivateHooks for LiveMediaHooks {
    fn private_media_remote(&self, cmd: MediaPlaybackCommand) -> Result<String, OsToolError> {
        #[cfg(target_os = "macos")]
        {
            media_priv::send_media_remote(cmd)
        }
        #[cfg(not(target_os = "macos"))]
        {
            let _ = cmd;
            Err(OsToolError::Execution("macOS only".to_string()))
        }
    }

    fn public_media_fallback(&self, cmd: MediaPlaybackCommand) -> Result<String, OsToolError> {
        if let Some(active_player) = ["Spotify", "Music", "TV"]
            .into_iter()
            .find(|app| is_media_app_running(app))
        {
            return dispatch_player_applescript(active_player, cmd);
        }
        if matches!(cmd, MediaPlaybackCommand::NowPlaying) {
            return Ok("No media player is currently running.".to_string());
        }
        if let Some(key_type) = hid_media_key_type(cmd) {
            if send_hid_media_key_jxa(key_type).is_ok() {
                return Ok("Sent media key".to_string());
            }
        }
        dispatch_player_applescript("Music", cmd)
    }

    fn native_screen_capture(&self, output_path: &str) -> Result<String, OsToolError> {
        #[cfg(target_os = "macos")]
        {
            media_priv::capture_via_screen_capture_kit(output_path)
        }
        #[cfg(not(target_os = "macos"))]
        {
            let _ = output_path;
            Err(OsToolError::Execution("macOS only".to_string()))
        }
    }

    fn public_screencapture_fallback(&self, opts: &ScreenshotOptions) -> Result<String, OsToolError> {
        let mut args: Vec<String> = vec!["-x".to_string()];
        if opts.selection {
            args.push("-i".to_string());
        } else if let Some(wid) = opts.window_id {
            args.push("-l".to_string());
            args.push(wid.to_string());
        }
        if opts.to_clipboard {
            args.push("-c".to_string());
            let arg_refs: Vec<&str> = args.iter().map(String::as_str).collect();
            run_checked_command("/usr/sbin/screencapture", &arg_refs, "capture screenshot to clipboard")?;
            return Ok("clipboard".to_string());
        }
        let target = match &opts.output_path {
            Some(p) => expand_tilde_path(p)?,
            None => default_screenshot_path(),
        };
        let target_str = target.to_string_lossy().to_string();
        args.push("--".to_string());
        args.push(target_str.clone());
        let arg_refs: Vec<&str> = args.iter().map(String::as_str).collect();
        run_checked_command("/usr/sbin/screencapture", &arg_refs, "capture screenshot")?;
        Ok(target_str)
    }
}

pub struct MacOsMediaAdapter {
    shortcuts: Arc<dyn ShortcutsAdapter>,
    hooks: Box<dyn MediaPrivateHooks>,
}

impl Default for MacOsMediaAdapter {
    fn default() -> Self {
        Self {
            shortcuts: Arc::new(MacOsShortcutsAdapter),
            hooks: Box::new(LiveMediaHooks),
        }
    }
}

impl MacOsMediaAdapter {
    pub fn with_shortcuts(mut self, shortcuts: Arc<dyn ShortcutsAdapter>) -> Self {
        self.shortcuts = shortcuts;
        self
    }

    #[cfg(test)]
    fn with_hooks(hooks: Box<dyn MediaPrivateHooks>) -> Self {
        Self {
            shortcuts: Arc::new(MacOsShortcutsAdapter),
            hooks,
        }
    }
}

impl MediaAdapter for MacOsMediaAdapter {
    fn get_volume(&self) -> Result<AudioVolumeState, OsToolError> {
        #[cfg(target_os = "macos")]
        if let (Ok(output_volume), Ok(muted)) = (
            coreaudio_imp::get_device_scalar_volume(false),
            coreaudio_imp::get_device_mute(),
        ) {
            return Ok(AudioVolumeState {
                output_volume,
                muted,
                input_volume: coreaudio_imp::get_device_scalar_volume(true).ok(),
            });
        }
        let out = run_osascript(
            "return (output volume of (get volume settings) as text) & \"|\" & (output muted of (get volume settings) as text) & \"|\" & (input volume of (get volume settings) as text)",
            &[],
            "read audio volume settings",
        )?;
        let parts: Vec<&str> = out.split('|').collect();
        let output_volume = parts
            .first()
            .and_then(|s| s.trim().parse::<u8>().ok())
            .unwrap_or(50);
        let muted = parts
            .get(1)
            .is_some_and(|s| s.trim().eq_ignore_ascii_case("true"));
        let input_volume = parts.get(2).and_then(|s| s.trim().parse::<u8>().ok());
        Ok(AudioVolumeState {
            output_volume,
            muted,
            input_volume,
        })
    }

    fn set_volume(&self, percent: u8) -> Result<u8, OsToolError> {
        let clamped = percent.min(100);
        #[cfg(target_os = "macos")]
        if let Ok(v) = coreaudio_imp::set_device_scalar_volume(false, clamped) {
            return Ok(v);
        }
        let val = clamped.to_string();
        run_osascript(
            r#"on run argv
set volNum to (item 1 of argv) as integer
set volume output volume volNum
end run"#,
            &[&val],
            "set output volume",
        )?;
        Ok(clamped)
    }

    fn adjust_volume(&self, delta: i16) -> Result<u8, OsToolError> {
        let current = self.get_volume()?;
        let next = clamp_volume_percent(i32::from(current.output_volume) + i32::from(delta));
        self.set_volume(next)
    }

    fn set_mute(&self, muted: Option<bool>) -> Result<bool, OsToolError> {
        let target = match muted {
            Some(m) => m,
            None => !self.get_volume()?.muted,
        };
        #[cfg(target_os = "macos")]
        if let Ok(m) = coreaudio_imp::set_device_mute(target) {
            return Ok(m);
        }
        let script = if target {
            "set volume with output muted"
        } else {
            "set volume without output muted"
        };
        run_osascript(script, &[], "set audio mute state")?;
        Ok(target)
    }

    fn set_mic_volume(&self, percent: u8) -> Result<u8, OsToolError> {
        let clamped = percent.min(100);
        #[cfg(target_os = "macos")]
        if let Ok(v) = coreaudio_imp::set_device_scalar_volume(true, clamped) {
            return Ok(v);
        }
        let val = clamped.to_string();
        run_osascript(
            r#"on run argv
set volNum to (item 1 of argv) as integer
set volume input volume volNum
end run"#,
            &[&val],
            "set microphone volume",
        )?;
        Ok(clamped)
    }

    fn list_audio_devices(&self) -> Result<Vec<AudioDeviceInfo>, OsToolError> {
        #[cfg(target_os = "macos")]
        {
            coreaudio_imp::list_devices()
        }
        #[cfg(not(target_os = "macos"))]
        {
            Ok(Vec::new())
        }
    }

    fn switch_audio_device(&self, name: &str, is_input: bool) -> Result<String, OsToolError> {
        #[cfg(target_os = "macos")]
        {
            coreaudio_imp::switch_default_device(name, is_input)
        }
        #[cfg(not(target_os = "macos"))]
        {
            let _ = (name, is_input);
            Err(OsToolError::Execution("macOS only".to_string()))
        }
    }

    fn media_playback(
        &self,
        cmd: MediaPlaybackCommand,
    ) -> Result<FallbackOutcome<String>, OsToolError> {
        try_private_with_fallback(
            || self.hooks.private_media_remote(cmd),
            || self.hooks.public_media_fallback(cmd),
        )
    }

    fn control_media_app(
        &self,
        app: MediaApp,
        action: &str,
        query: Option<&str>,
    ) -> Result<String, OsToolError> {
        let app_name = match app {
            MediaApp::Music => "Music",
            MediaApp::Spotify => "Spotify",
            MediaApp::Tv => "TV",
        };
        let act = action.trim().to_lowercase();
        let q = query.map(str::trim).unwrap_or("");
        if act == "play_playlist" {
            if q.is_empty() {
                return Err(OsToolError::InvalidInput(
                    "query is required for play_playlist".to_string(),
                ));
            }
            return match app {
                MediaApp::Music => {
                    let script = r#"on run argv
set plName to item 1 of argv
tell application "Music"
    play playlist plName
end tell
end run"#;
                    run_osascript(script, &[q], "play Music playlist")?;
                    Ok(format!("Playing playlist {q}"))
                }
                MediaApp::Spotify => {
                    if !(q.starts_with("spotify:") || q.starts_with("https://open.spotify.com/"))
                    {
                        return Err(OsToolError::InvalidInput(
                            "Spotify play_playlist requires a spotify: URI or open.spotify.com URL"
                                .to_string(),
                        ));
                    }
                    let script = r#"on run argv
set uriVal to item 1 of argv
tell application "Spotify"
    play track uriVal
end tell
end run"#;
                    run_osascript(script, &[q], "play Spotify playlist URI")?;
                    Ok(format!("Playing {q} in Spotify"))
                }
                MediaApp::Tv => Err(OsToolError::InvalidInput(
                    "play_playlist is not supported for Apple TV".to_string(),
                )),
            };
        }
        let cmd = normalize_media_playback_verb(&act);
        if matches!(cmd, MediaPlaybackCommand::NowPlaying) && !is_media_app_running(app_name) {
            return Ok(format!("{app_name} is not currently running."));
        }
        dispatch_player_applescript(app_name, cmd)
    }

    fn speak_text(
        &self,
        text: &str,
        voice: Option<&str>,
        rate: Option<u32>,
    ) -> Result<(), OsToolError> {
        let clean = text.trim();
        if clean.is_empty() || clean.contains('\0') {
            return Err(OsToolError::InvalidInput("text cannot be empty".to_string()));
        }
        let mut args: Vec<String> = Vec::new();
        if let Some(v) = voice.map(str::trim).filter(|s| !s.is_empty()) {
            args.push("-v".to_string());
            args.push(v.to_string());
        }
        if let Some(r) = rate {
            args.push("-r".to_string());
            args.push(r.clamp(80, 450).to_string());
        }
        args.push("--".to_string());
        args.push(clean.to_string());
        let arg_refs: Vec<&str> = args.iter().map(String::as_str).collect();
        run_checked_command("/usr/bin/say", &arg_refs, "speak text with say")?;
        Ok(())
    }

    fn play_sound(&self, path: &str) -> Result<String, OsToolError> {
        let expanded = expand_tilde_path(path)?;
        if !expanded.exists() {
            return Err(OsToolError::InvalidInput(format!(
                "audio file does not exist: {}",
                expanded.display()
            )));
        }
        let path_str = expanded.to_string_lossy().to_string();
        run_checked_command("/usr/bin/afplay", &["--", &path_str], "play sound with afplay")?;
        Ok(path_str)
    }

    fn take_screenshot(
        &self,
        opts: &ScreenshotOptions,
    ) -> Result<FallbackOutcome<String>, OsToolError> {
        if !opts.to_clipboard && !opts.selection && opts.window_id.is_none() {
            let target = match &opts.output_path {
                Some(p) => expand_tilde_path(p)?,
                None => default_screenshot_path(),
            };
            let target_str = target.to_string_lossy().to_string();
            return match self.hooks.native_screen_capture(&target_str) {
                Ok(val) => Ok(FallbackOutcome::private_api(val)),
                Err(err @ OsToolError::PermissionDenied(_)) => {
                    record_if_screen_recording_reauth(None, &err.to_string());
                    Err(err)
                }
                Err(_) => {
                    let mut opts_with_path = opts.clone();
                    opts_with_path.output_path = Some(target_str);
                    self.hooks
                        .public_screencapture_fallback(&opts_with_path)
                        .map(FallbackOutcome::public_fallback)
                }
            };
        }
        self.hooks
            .public_screencapture_fallback(opts)
            .map(FallbackOutcome::public_fallback)
    }

    fn start_recording(
        &self,
        kind: RecordingKind,
        output_path: Option<&str>,
    ) -> Result<String, OsToolError> {
        self.start_recording_localized(kind, output_path, false)
    }

    fn start_recording_localized(
        &self,
        kind: RecordingKind,
        output_path: Option<&str>,
        ar: bool,
    ) -> Result<String, OsToolError> {
        if matches!(kind, RecordingKind::VoiceMemo) {
            let label = output_path.map(str::trim).unwrap_or("");
            self.shortcuts
                .run_pack_shortcut("ULTRON Voice Memo", &format!("record|{label}"), ar)?;
            return Ok("voice_memo".to_string());
        }
        // VoiceMemo strictly requires the bundled `ULTRON Voice Memo` shortcut.
        // Audio uses `ULTRON Voice Memo` when installed, propagates any runtime/permission
        // failure from the installed shortcut, and falls back to QuickTime only when missing.
        if matches!(kind, RecordingKind::Audio) {
            let label = output_path.map(str::trim).unwrap_or("");
            if self.shortcuts.is_installed("ULTRON Voice Memo")? {
                self.shortcuts
                    .run_pack_shortcut("ULTRON Voice Memo", &format!("record|{label}"), ar)?;
                return Ok("voice_memo".to_string());
            }
        }
        if matches!(kind, RecordingKind::Screen) {
            if let Some(raw_out) = output_path.map(str::trim).filter(|s| !s.is_empty()) {
                let target = expand_tilde_path(raw_out)?;
                let target_str = target.to_string_lossy().to_string();
                run_checked_command(
                    "/usr/sbin/screencapture",
                    &["-x", "-v", "-V", "5", "--", &target_str],
                    "record screen clip",
                )?;
                return Ok(target_str);
            }
        }
        let kind_arg = match kind {
            RecordingKind::Screen => "screen",
            RecordingKind::Audio | RecordingKind::VoiceMemo => "audio",
            RecordingKind::Movie => "movie",
        };
        self.hooks.start_quicktime_recording(kind_arg)
    }

    fn stop_recording(&self) -> Result<String, OsToolError> {
        self.stop_recording_localized(false)
    }

    fn stop_recording_localized(&self, ar: bool) -> Result<String, OsToolError> {
        let script = r#"tell application "QuickTime Player"
    if (count of documents) > 0 then
        stop document 1
        return "stopped"
    end if
    return "none"
end tell"#;
        let out = run_osascript(script, &[], "stop QuickTime recording")?;
        if out == "none" {
            self.shortcuts
                .run_pack_shortcut("ULTRON Voice Memo", "stop|", ar)?;
            return Ok("stopped".to_string());
        }
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::os_tools::ExecutionPath;

    struct FailingMediaHooks;
    impl MediaPrivateHooks for FailingMediaHooks {
        fn private_media_remote(&self, _cmd: MediaPlaybackCommand) -> Result<String, OsToolError> {
            Err(OsToolError::Execution("MediaRemote restricted".to_string()))
        }

        fn public_media_fallback(&self, _cmd: MediaPlaybackCommand) -> Result<String, OsToolError> {
            Ok("toggled playback on Music".to_string())
        }

        fn native_screen_capture(&self, _output_path: &str) -> Result<String, OsToolError> {
            Err(OsToolError::Execution("SCK requires bundle".to_string()))
        }

        fn public_screencapture_fallback(
            &self,
            opts: &ScreenshotOptions,
        ) -> Result<String, OsToolError> {
            Ok(opts
                .output_path
                .clone()
                .unwrap_or_else(|| "/tmp/fallback.png".to_string()))
        }
    }

    #[test]
    fn mediaremote_and_sck_fall_back_automatically_on_error() {
        let media = MacOsMediaAdapter::with_hooks(Box::new(FailingMediaHooks));
        let play = media.media_playback(MediaPlaybackCommand::PlayPause).unwrap();
        assert_eq!(play.path, ExecutionPath::PublicFallback);
        assert!(play.used_fallback);

        let shot = media
            .take_screenshot(&ScreenshotOptions {
                output_path: Some("/tmp/ultron-test-shot.png".to_string()),
                ..Default::default()
            })
            .unwrap();
        assert_eq!(shot.path, ExecutionPath::PublicFallback);
        assert!(shot.used_fallback);
        assert_eq!(shot.value, "/tmp/ultron-test-shot.png");

        assert_eq!(clamp_volume_percent(-20), 0);
        assert_eq!(clamp_volume_percent(140), 100);
        assert_eq!(clamp_volume_percent(55), 55);

        assert!(is_password_manager_bundle("com.1password.1password"));
        assert!(is_password_manager_bundle("com.apple.Passwords"));
        assert!(!is_password_manager_bundle("com.apple.Safari"));

        assert_eq!(hid_media_key_type(MediaPlaybackCommand::PlayPause), Some(16));
        assert_eq!(hid_media_key_type(MediaPlaybackCommand::NextTrack), Some(17));
        assert_eq!(hid_media_key_type(MediaPlaybackCommand::PreviousTrack), Some(18));
        assert_eq!(hid_media_key_type(MediaPlaybackCommand::NowPlaying), None);

        let adapter = MacOsMediaAdapter::default();
        assert!(matches!(
            adapter.control_media_app(MediaApp::Music, "play_playlist", None),
            Err(OsToolError::InvalidInput(_))
        ));
        assert!(matches!(
            adapter.control_media_app(MediaApp::Spotify, "play_playlist", Some("Chill Mix")),
            Err(OsToolError::InvalidInput(_))
        ));
        assert!(matches!(
            adapter.control_media_app(MediaApp::Tv, "play_playlist", Some("Favorites")),
            Err(OsToolError::InvalidInput(_))
        ));
    }

    struct ReauthDeniedMediaHooks;
    impl MediaPrivateHooks for ReauthDeniedMediaHooks {
        fn private_media_remote(&self, _cmd: MediaPlaybackCommand) -> Result<String, OsToolError> {
            Err(OsToolError::Execution("MediaRemote restricted".to_string()))
        }

        fn public_media_fallback(&self, _cmd: MediaPlaybackCommand) -> Result<String, OsToolError> {
            Ok("ok".to_string())
        }

        fn native_screen_capture(&self, _output_path: &str) -> Result<String, OsToolError> {
            Err(OsToolError::PermissionDenied(
                crate::os_tools::ax_tree::screen_recording_reauth_message(false),
            ))
        }

        fn public_screencapture_fallback(
            &self,
            _opts: &ScreenshotOptions,
        ) -> Result<String, OsToolError> {
            panic!("must not fall back to screencapture on -3801 PermissionDenied");
        }
    }

    #[derive(Clone)]
    struct StubShortcuts {
        installed: Vec<String>,
        run_error: Option<OsToolError>,
    }

    impl ShortcutsAdapter for StubShortcuts {
        fn list_shortcuts(&self, _folder: Option<&str>) -> Result<Vec<String>, OsToolError> {
            Ok(self.installed.clone())
        }

        fn run_shortcut(
            &self,
            _shortcut_name: &str,
            _opts: &crate::os_tools::shortcuts::RunShortcutOptions<'_>,
        ) -> Result<String, OsToolError> {
            match &self.run_error {
                Some(err) => Err(err.clone()),
                None => Ok("ok".to_string()),
            }
        }
    }

    #[test]
    fn take_screenshot_surfaces_3801_permission_denied_without_fallback() {
        crate::settings::tcc::clear_screen_recording_reauth_required();
        let media = MacOsMediaAdapter::with_hooks(Box::new(ReauthDeniedMediaHooks));
        let err = media
            .take_screenshot(&ScreenshotOptions {
                output_path: Some("/tmp/ultron-test-3801.png".to_string()),
                ..Default::default()
            })
            .expect_err("expected -3801 error to surface directly");
        assert!(matches!(err, OsToolError::PermissionDenied(_)));
        assert!(err.to_string().contains("-3801"));
        assert!(crate::settings::tcc::is_screen_recording_reauth_required());
        crate::settings::tcc::clear_screen_recording_reauth_required();
    }

    #[test]
    fn start_recording_audio_handles_missing_shortcut_and_propagates_other_errors() {
        // Installed shortcut returning a non-missing error must NOT be silently swallowed.
        let runtime_err = MacOsMediaAdapter::default().with_shortcuts(Arc::new(StubShortcuts {
            installed: vec!["ULTRON Voice Memo".to_string()],
            run_error: Some(OsToolError::PermissionDenied(
                "Shortcuts automation denied".to_string(),
            )),
        }));
        let err = runtime_err
            .start_recording_localized(RecordingKind::Audio, None, false)
            .expect_err("non-missing shortcut error must propagate");
        assert!(matches!(err, OsToolError::PermissionDenied(_)));

        // Missing shortcut: VoiceMemo strictly fails while Audio falls back to QuickTime "audio".
        let qt_calls = Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
        struct SharedRecordingFallbackHooks(Arc<std::sync::Mutex<Vec<String>>>);
        impl MediaPrivateHooks for SharedRecordingFallbackHooks {
            fn private_media_remote(
                &self,
                _cmd: MediaPlaybackCommand,
            ) -> Result<String, OsToolError> {
                Err(OsToolError::Execution("unused".to_string()))
            }

            fn public_media_fallback(
                &self,
                _cmd: MediaPlaybackCommand,
            ) -> Result<String, OsToolError> {
                Err(OsToolError::Execution("unused".to_string()))
            }

            fn native_screen_capture(&self, _output_path: &str) -> Result<String, OsToolError> {
                Err(OsToolError::Execution("unused".to_string()))
            }

            fn public_screencapture_fallback(
                &self,
                _opts: &ScreenshotOptions,
            ) -> Result<String, OsToolError> {
                Err(OsToolError::Execution("unused".to_string()))
            }

            fn start_quicktime_recording(&self, kind_arg: &str) -> Result<String, OsToolError> {
                self.0.lock().unwrap().push(kind_arg.to_string());
                Ok(kind_arg.to_string())
            }
        }
        let missing_audio =
            MacOsMediaAdapter::with_hooks(Box::new(SharedRecordingFallbackHooks(qt_calls.clone())))
                .with_shortcuts(Arc::new(StubShortcuts {
                    installed: Vec::new(),
                    run_error: None,
                }));
        assert_eq!(
            missing_audio
                .start_recording_localized(RecordingKind::Audio, None, false)
                .unwrap(),
            "audio"
        );
        assert_eq!(qt_calls.lock().unwrap().as_slice(), &["audio".to_string()]);

        let missing = MacOsMediaAdapter::default().with_shortcuts(Arc::new(StubShortcuts {
            installed: Vec::new(),
            run_error: None,
        }));
        let vm_err = missing
            .start_recording_localized(RecordingKind::VoiceMemo, None, false)
            .expect_err("VoiceMemo must require ULTRON Voice Memo shortcut");
        assert!(vm_err.to_string().contains("ULTRON Shortcuts Pack"));

        // Installed shortcut succeeds cleanly with "voice_memo".
        let ok = MacOsMediaAdapter::default().with_shortcuts(Arc::new(StubShortcuts {
            installed: vec!["ULTRON Voice Memo".to_string()],
            run_error: None,
        }));
        assert_eq!(
            ok.start_recording_localized(RecordingKind::Audio, None, false)
                .unwrap(),
            "voice_memo"
        );
    }
}
