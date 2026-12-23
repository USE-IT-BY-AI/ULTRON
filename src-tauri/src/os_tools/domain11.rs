use super::browser::encode_url_query;
use super::files::expand_tilde_path;
use super::shortcuts::ShortcutsAdapter;
use super::{dlopen_sym, run_checked_command, run_osascript, FallbackOutcome, OsToolError};
use std::sync::Arc;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DefinitionResult {
    pub word: String,
    pub definition: Option<String>,
    pub opened_dictionary_app: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum MapsMode {
    #[default]
    Driving,
    Walking,
    Transit,
}

impl MapsMode {
    pub fn parse(raw: Option<&str>) -> Result<Self, OsToolError> {
        match raw
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_lowercase)
            .as_deref()
        {
            None | Some("d" | "drive" | "driving") => Ok(Self::Driving),
            Some("w" | "walk" | "walking") => Ok(Self::Walking),
            Some("r" | "transit" | "public_transit") => Ok(Self::Transit),
            Some(other) => Err(OsToolError::InvalidInput(format!(
                "unsupported Maps mode '{other}' (expected driving/d, walking/w, or transit/r)"
            ))),
        }
    }

    pub fn dirflg(self) -> &'static str {
        match self {
            Self::Driving => "d",
            Self::Walking => "w",
            Self::Transit => "r",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum WeatherOp {
    #[default]
    Open,
    Current,
    Forecast,
    AirQuality,
}

impl WeatherOp {
    pub fn parse(raw: Option<&str>) -> Result<Self, OsToolError> {
        match raw
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_lowercase)
            .as_deref()
        {
            None | Some("open" | "open_weather") => Ok(Self::Open),
            Some("current" | "now") => Ok(Self::Current),
            Some("forecast") => Ok(Self::Forecast),
            Some("air_quality" | "aqi") => Ok(Self::AirQuality),
            Some(other) => Err(OsToolError::InvalidInput(format!(
                "unsupported weather operation '{other}'"
            ))),
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Open => "open",
            Self::Current => "current",
            Self::Forecast => "forecast",
            Self::AirQuality => "air_quality",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum FindMyTarget {
    #[default]
    Default,
    Devices,
    Items,
    People,
}

impl FindMyTarget {
    pub fn parse(raw: Option<&str>) -> Result<Self, OsToolError> {
        match raw
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_lowercase)
            .as_deref()
        {
            None | Some("open" | "default") => Ok(Self::Default),
            Some("devices" | "device") => Ok(Self::Devices),
            Some("items" | "item" | "airtag" | "airtags") => Ok(Self::Items),
            Some("people" | "friends" | "person") => Ok(Self::People),
            Some(other) => Err(OsToolError::InvalidInput(format!(
                "unsupported Find My target '{other}' (expected devices, items, or people)"
            ))),
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Default => "Find My",
            Self::Devices => "devices",
            Self::Items => "items",
            Self::People => "people",
        }
    }

    pub fn url(self) -> &'static str {
        match self {
            Self::Default => "findmy://",
            Self::Devices => "findmy://devices",
            Self::Items => "findmy://items",
            Self::People => "findmy://people",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PhotoItem {
    pub id: String,
    pub name: String,
    pub filename: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PhotoContainer {
    pub id: String,
    pub name: String,
    pub kind: String,
}

pub fn validate_lookup_word(raw: &str) -> Result<String, OsToolError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.chars().any(char::is_control) {
        return Err(OsToolError::InvalidInput(
            "word cannot be empty or contain control characters".to_string(),
        ));
    }
    Ok(trimmed.to_string())
}

pub fn build_maps_search_url(query: &str) -> Result<String, OsToolError> {
    let clean = query.trim();
    if clean.is_empty() || clean.chars().any(char::is_control) {
        return Err(OsToolError::InvalidInput(
            "query is required for Maps search".to_string(),
        ));
    }
    Ok(format!("maps://?q={}", encode_url_query(clean)))
}

pub fn build_maps_directions_url(
    destination: &str,
    source: Option<&str>,
    mode: MapsMode,
) -> Result<String, OsToolError> {
    let clean_dest = destination.trim();
    if clean_dest.is_empty() || clean_dest.chars().any(char::is_control) {
        return Err(OsToolError::InvalidInput(
            "destination is required for Maps directions".to_string(),
        ));
    }
    let daddr = encode_url_query(clean_dest);
    if let Some(clean_src) = source.map(str::trim).filter(|s| !s.is_empty()) {
        if clean_src.chars().any(char::is_control) {
            return Err(OsToolError::InvalidInput(
                "source cannot contain control characters".to_string(),
            ));
        }
        Ok(format!(
            "maps://?saddr={}&daddr={daddr}&dirflg={}",
            encode_url_query(clean_src),
            mode.dirflg()
        ))
    } else {
        Ok(format!(
            "maps://?daddr={daddr}&dirflg={}",
            mode.dirflg()
        ))
    }
}

pub fn validate_home_url(raw: &str) -> Result<String, OsToolError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.chars().any(|c| c.is_control() || c.is_whitespace()) {
        return Err(OsToolError::InvalidInput(
            "home_url cannot be empty or contain whitespace/control characters".to_string(),
        ));
    }
    let lower = trimmed.to_ascii_lowercase();
    if lower.starts_with("home://")
        || lower.starts_with("com.apple.home://")
        || lower.starts_with("x-apple.home://")
    {
        Ok(trimmed.to_string())
    } else {
        Err(OsToolError::InvalidInput(
            "home_url must use a HomeKit scheme (home://, com.apple.home://, or x-apple.home://)"
                .to_string(),
        ))
    }
}

pub(crate) trait DictionaryHooks: Send + Sync {
    fn native_lookup(&self, word: &str) -> Result<String, OsToolError>;
    fn url_scheme_fallback(&self, word: &str) -> Result<String, OsToolError>;
}

#[derive(Default)]
struct LiveDictionaryHooks;

#[cfg(target_os = "macos")]
fn dcs_copy_text_definition(word: &str) -> Result<String, OsToolError> {
    use core_foundation_sys::base::{CFIndex, CFRange, CFRelease, CFTypeRef};
    use core_foundation_sys::string::{
        kCFStringEncodingUTF8, CFStringCreateWithBytes, CFStringGetLength,
        CFStringGetMaximumSizeForEncoding, CFStringGetCString, CFStringRef,
    };
    use std::ffi::{c_void, CStr};

    let sym = dlopen_sym(
        c"/System/Library/Frameworks/CoreServices.framework/Frameworks/DictionaryServices.framework/DictionaryServices",
        c"DCSCopyTextDefinition",
    )
    .ok_or_else(|| OsToolError::Execution("DCSCopyTextDefinition unavailable".to_string()))?;

    let lookup_fn: unsafe extern "C" fn(*const c_void, CFStringRef, CFRange) -> CFStringRef =
        unsafe { std::mem::transmute(sym) };

    let bytes = word.as_bytes();
    let cf_word = unsafe {
        CFStringCreateWithBytes(
            std::ptr::null(),
            bytes.as_ptr(),
            bytes.len() as CFIndex,
            kCFStringEncodingUTF8,
            0,
        )
    };
    if cf_word.is_null() {
        return Err(OsToolError::Execution(
            "failed to allocate CFString for dictionary lookup".to_string(),
        ));
    }
    let len = unsafe { CFStringGetLength(cf_word) };
    let range = CFRange {
        location: 0,
        length: len,
    };
    let result_ref = unsafe { lookup_fn(std::ptr::null(), cf_word, range) };
    unsafe { CFRelease(cf_word as CFTypeRef) };

    if result_ref.is_null() {
        return Err(OsToolError::Execution(format!(
            "no dictionary definition returned for '{word}'"
        )));
    }
    let out_len = unsafe { CFStringGetLength(result_ref) };
    let max_bytes = unsafe { CFStringGetMaximumSizeForEncoding(out_len, kCFStringEncodingUTF8) } + 1;
    let mut buf = vec![0u8; max_bytes.max(1) as usize];
    let ok = unsafe {
        CFStringGetCString(
            result_ref,
            buf.as_mut_ptr() as *mut i8,
            buf.len() as CFIndex,
            kCFStringEncodingUTF8,
        )
    };
    unsafe { CFRelease(result_ref as CFTypeRef) };
    if ok == 0 {
        return Err(OsToolError::Execution(
            "failed to decode dictionary definition string".to_string(),
        ));
    }
    let cstr = unsafe { CStr::from_ptr(buf.as_ptr() as *const i8) };
    let text = cstr.to_string_lossy().trim().to_string();
    if text.is_empty() {
        return Err(OsToolError::Execution(format!(
            "empty dictionary definition for '{word}'"
        )));
    }
    Ok(text)
}

impl DictionaryHooks for LiveDictionaryHooks {
    fn native_lookup(&self, word: &str) -> Result<String, OsToolError> {
        #[cfg(target_os = "macos")]
        {
            dcs_copy_text_definition(word)
        }
        #[cfg(not(target_os = "macos"))]
        {
            let _ = word;
            Err(OsToolError::Execution("macOS only".to_string()))
        }
    }

    fn url_scheme_fallback(&self, word: &str) -> Result<String, OsToolError> {
        let url = format!("dict://{}", encode_url_query(word));
        run_checked_command("/usr/bin/open", &["--", &url], "open Dictionary URL")?;
        Ok(url)
    }
}

pub trait Domain11Adapter: Send + Sync {
    fn lookup_definition(&self, word: &str) -> Result<FallbackOutcome<DefinitionResult>, OsToolError>;
    fn open_maps_search(&self, query: &str) -> Result<String, OsToolError>;
    fn open_maps_directions(
        &self,
        destination: &str,
        source: Option<&str>,
        mode: MapsMode,
    ) -> Result<String, OsToolError>;
    fn open_weather(
        &self,
        op: WeatherOp,
        location: Option<&str>,
        ar: bool,
    ) -> Result<String, OsToolError>;
    fn open_find_my(&self, target: FindMyTarget) -> Result<FindMyTarget, OsToolError>;
    fn open_podcasts(&self) -> Result<(), OsToolError>;
    fn search_photos(&self, query: &str, limit: usize) -> Result<Vec<PhotoItem>, OsToolError>;
    fn start_slideshow(
        &self,
        album_name: Option<&str>,
        query: Option<&str>,
    ) -> Result<String, OsToolError>;
    fn export_photos(
        &self,
        query: &str,
        dest_dir: &str,
        originals: bool,
    ) -> Result<String, OsToolError>;
    fn list_photo_containers(
        &self,
        query: &str,
        kind: Option<&str>,
    ) -> Result<Vec<PhotoContainer>, OsToolError>;
    fn delete_photo_container(&self, container_id: &str, kind: &str) -> Result<String, OsToolError>;
    fn open_book(&self, title: Option<&str>, ar: bool) -> Result<String, OsToolError>;
    fn play_audiobook(&self, title: Option<&str>, ar: bool) -> Result<String, OsToolError>;
    fn play_podcast(&self, podcast_name: &str, ar: bool) -> Result<String, OsToolError>;
    fn control_home(
        &self,
        home_url: Option<&str>,
        target: Option<&str>,
        ar: bool,
    ) -> Result<String, OsToolError>;
}

pub struct MacOsDomain11Adapter {
    shortcuts: Arc<dyn ShortcutsAdapter>,
    dict_hooks: Box<dyn DictionaryHooks>,
}

impl MacOsDomain11Adapter {
    pub fn new(shortcuts: Arc<dyn ShortcutsAdapter>) -> Self {
        Self {
            shortcuts,
            dict_hooks: Box::new(LiveDictionaryHooks),
        }
    }

    #[cfg(test)]
    fn with_hooks(
        shortcuts: Arc<dyn ShortcutsAdapter>,
        dict_hooks: Box<dyn DictionaryHooks>,
    ) -> Self {
        Self {
            shortcuts,
            dict_hooks,
        }
    }

    fn parse_photo_items(raw: &str) -> Vec<PhotoItem> {
        raw.lines()
            .map(str::trim)
            .filter(|l| !l.is_empty())
            .map(|line| {
                let mut parts = line.splitn(3, '\t');
                let id = parts.next().unwrap_or("").trim().to_string();
                let name = parts.next().unwrap_or("").trim().to_string();
                let filename = parts.next().unwrap_or("").trim().to_string();
                PhotoItem { id, name, filename }
            })
            .collect()
    }

    fn parse_photo_containers(raw: &str) -> Vec<PhotoContainer> {
        raw.lines()
            .map(str::trim)
            .filter(|l| !l.is_empty())
            .map(|line| {
                let mut parts = line.splitn(3, '\t');
                let kind = parts.next().unwrap_or("album").trim().to_string();
                let id = parts.next().unwrap_or("").trim().to_string();
                let name = parts.next().unwrap_or("").trim().to_string();
                PhotoContainer { id, name, kind }
            })
            .collect()
    }
}

impl Domain11Adapter for MacOsDomain11Adapter {
    fn lookup_definition(
        &self,
        word: &str,
    ) -> Result<FallbackOutcome<DefinitionResult>, OsToolError> {
        let clean = validate_lookup_word(word)?;
        match self.dict_hooks.native_lookup(&clean) {
            Ok(text) => {
                let preview = if text.chars().count() > 600 {
                    let mut s: String = text.chars().take(600).collect();
                    s.push_str("...");
                    s
                } else {
                    text
                };
                Ok(FallbackOutcome::native(DefinitionResult {
                    word: clean,
                    definition: Some(preview),
                    opened_dictionary_app: false,
                }))
            }
            Err(_) => {
                let _ = self.dict_hooks.url_scheme_fallback(&clean)?;
                Ok(FallbackOutcome::public_fallback(DefinitionResult {
                    word: clean,
                    definition: None,
                    opened_dictionary_app: true,
                }))
            }
        }
    }

    fn open_maps_search(&self, query: &str) -> Result<String, OsToolError> {
        let url = build_maps_search_url(query)?;
        run_checked_command("/usr/bin/open", &["--", &url], "open Maps search")?;
        Ok(url)
    }

    fn open_maps_directions(
        &self,
        destination: &str,
        source: Option<&str>,
        mode: MapsMode,
    ) -> Result<String, OsToolError> {
        let url = build_maps_directions_url(destination, source, mode)?;
        run_checked_command("/usr/bin/open", &["--", &url], "open Maps directions")?;
        Ok(url)
    }

    fn open_weather(
        &self,
        op: WeatherOp,
        location: Option<&str>,
        ar: bool,
    ) -> Result<String, OsToolError> {
        let loc = location.map(str::trim).unwrap_or("");
        if loc.chars().any(char::is_control) {
            return Err(OsToolError::InvalidInput(
                "location cannot contain control characters".to_string(),
            ));
        }
        if matches!(op, WeatherOp::Open) && loc.is_empty() {
            run_checked_command("/usr/bin/open", &["--", "weather://"], "open Weather app")?;
            return Ok(String::new());
        }
        let payload = format!("{}|{loc}", op.as_str());
        let out = self
            .shortcuts
            .run_pack_shortcut("ULTRON Weather", &payload, ar)?;
        Ok(out)
    }

    fn open_find_my(&self, target: FindMyTarget) -> Result<FindMyTarget, OsToolError> {
        run_checked_command("/usr/bin/open", &["--", target.url()], "open Find My")?;
        Ok(target)
    }

    fn open_podcasts(&self) -> Result<(), OsToolError> {
        run_checked_command("/usr/bin/open", &["--", "podcasts://"], "open Podcasts app")?;
        Ok(())
    }

    fn search_photos(&self, query: &str, limit: usize) -> Result<Vec<PhotoItem>, OsToolError> {
        let clean = query.trim();
        if clean.is_empty() || clean.chars().any(char::is_control) {
            return Err(OsToolError::InvalidInput(
                "query is required for Photos search".to_string(),
            ));
        }
        let max_items = limit.clamp(1, 50).to_string();
        let script = r#"on run argv
set qText to item 1 of argv
set maxCount to (item 2 of argv) as integer
set outText to ""
tell application "Photos"
    set foundItems to search for qText
    set idx to 0
    repeat with m in foundItems
        set idx to idx + 1
        set itemName to ""
        try
            set itemName to (name of m) as text
        end try
        if itemName is "missing value" then set itemName to ""
        set outText to outText & (id of m) & "\t" & itemName & "\t" & (filename of m) & "\n"
        if idx >= maxCount then exit repeat
    end repeat
end tell
return outText
end run"#;
        let out = run_osascript(script, &[clean, &max_items], "search Photos")?;
        Ok(Self::parse_photo_items(&out))
    }

    fn start_slideshow(
        &self,
        album_name: Option<&str>,
        query: Option<&str>,
    ) -> Result<String, OsToolError> {
        let album = album_name.map(str::trim).unwrap_or("");
        let q = query.map(str::trim).unwrap_or("");
        if album.is_empty() && q.is_empty() {
            return Err(OsToolError::InvalidInput(
                "album_name or query is required to start a Photos slideshow".to_string(),
            ));
        }
        let script = r#"on run argv
set albumName to item 1 of argv
set qText to item 2 of argv
tell application "Photos"
    activate
    if albumName is not "" then
        start slideshow using media items of album albumName
        return albumName
    else
        set foundItems to search for qText
        if (count of foundItems) is 0 then error "No Photos items matched query"
        start slideshow using foundItems
        return qText
    end if
end tell
end run"#;
        run_osascript(script, &[album, q], "start Photos slideshow")
    }

    fn export_photos(
        &self,
        query: &str,
        dest_dir: &str,
        originals: bool,
    ) -> Result<String, OsToolError> {
        let clean_q = query.trim();
        if clean_q.is_empty() || clean_q.chars().any(char::is_control) {
            return Err(OsToolError::InvalidInput(
                "query is required to export Photos".to_string(),
            ));
        }
        let dest_path = expand_tilde_path(dest_dir)?;
        if !dest_path.is_dir() {
            return Err(OsToolError::InvalidInput(format!(
                "export destination must be an existing directory: {}",
                dest_path.display()
            )));
        }
        let dest_str = dest_path.to_string_lossy().to_string();
        let orig_flag = if originals { "true" } else { "false" };
        let script = r#"on run argv
set qText to item 1 of argv
set destFolder to POSIX file (item 2 of argv)
set useOriginals to ((item 3 of argv) is "true")
tell application "Photos"
    set foundItems to search for qText
    if (count of foundItems) is 0 then error "No Photos items matched query"
    export foundItems to destFolder using originals useOriginals
    return (count of foundItems) as text
end tell
end run"#;
        let count = run_osascript(script, &[clean_q, &dest_str, orig_flag], "export Photos")?;
        Ok(format!("{count} item(s) exported to {dest_str}"))
    }

    fn list_photo_containers(
        &self,
        query: &str,
        kind: Option<&str>,
    ) -> Result<Vec<PhotoContainer>, OsToolError> {
        let clean_q = query.trim();
        if clean_q.is_empty() || clean_q.chars().any(char::is_control) {
            return Err(OsToolError::InvalidInput(
                "query is required to find Photos album/folder".to_string(),
            ));
        }
        let kind_norm = kind
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_lowercase)
            .unwrap_or_else(|| "any".to_string());
        if kind_norm == "media_item" || kind_norm == "photo" {
            return Err(OsToolError::InvalidInput(
                "Photos.sdef only supports deleting albums and folders, not individual media items"
                    .to_string(),
            ));
        }
        let script = r#"on run argv
set qText to item 1 of argv
set targetKind to item 2 of argv
set outText to ""
tell application "Photos"
    if targetKind is "any" or targetKind is "album" then
        repeat with a in (albums whose name contains qText)
            set outText to outText & "album\t" & (id of a) & "\t" & (name of a) & "\n"
        end repeat
    end if
    if targetKind is "any" or targetKind is "folder" then
        repeat with f in (folders whose name contains qText)
            set outText to outText & "folder\t" & (id of f) & "\t" & (name of f) & "\n"
        end repeat
    end if
end tell
return outText
end run"#;
        let out = run_osascript(
            script,
            &[clean_q, &kind_norm],
            "list Photos albums/folders",
        )?;
        Ok(Self::parse_photo_containers(&out))
    }

    fn delete_photo_container(&self, container_id: &str, kind: &str) -> Result<String, OsToolError> {
        let clean_id = container_id.trim();
        if clean_id.is_empty() || clean_id.chars().any(char::is_control) {
            return Err(OsToolError::InvalidInput(
                "target_id is required to delete Photos album/folder".to_string(),
            ));
        }
        let kind_norm = kind.trim().to_lowercase();
        let script = match kind_norm.as_str() {
            "album" => {
                r#"on run argv
set targetId to item 1 of argv
tell application "Photos"
    set a to album id targetId
    set label to name of a
    delete a
    return label
end tell
end run"#
            }
            "folder" => {
                r#"on run argv
set targetId to item 1 of argv
tell application "Photos"
    set f to folder id targetId
    set label to name of f
    delete f
    return label
end tell
end run"#
            }
            other => {
                return Err(OsToolError::InvalidInput(format!(
                    "unsupported Photos container kind '{other}' (expected album or folder)"
                )));
            }
        };
        run_osascript(script, &[clean_id], "delete Photos container")
    }

    fn open_book(&self, title: Option<&str>, ar: bool) -> Result<String, OsToolError> {
        let clean = title.map(str::trim).unwrap_or("");
        if clean.chars().any(char::is_control) {
            return Err(OsToolError::InvalidInput(
                "book_title cannot contain control characters".to_string(),
            ));
        }
        self.shortcuts
            .run_pack_shortcut("ULTRON Books", &format!("open_book|{clean}"), ar)
    }

    fn play_audiobook(&self, title: Option<&str>, ar: bool) -> Result<String, OsToolError> {
        let clean = title.map(str::trim).unwrap_or("");
        if clean.chars().any(char::is_control) {
            return Err(OsToolError::InvalidInput(
                "book_title cannot contain control characters".to_string(),
            ));
        }
        self.shortcuts
            .run_pack_shortcut("ULTRON Books", &format!("play_audiobook|{clean}"), ar)
    }

    fn play_podcast(&self, podcast_name: &str, ar: bool) -> Result<String, OsToolError> {
        let clean = podcast_name.trim();
        if clean.is_empty() || clean.chars().any(char::is_control) {
            return Err(OsToolError::InvalidInput(
                "podcast_name is required for play_podcast".to_string(),
            ));
        }
        self.shortcuts
            .run_pack_shortcut("ULTRON Podcasts", &format!("play_podcast|{clean}"), ar)
    }

    fn control_home(
        &self,
        home_url: Option<&str>,
        target: Option<&str>,
        ar: bool,
    ) -> Result<String, OsToolError> {
        let payload = if let Some(raw_url) = home_url.map(str::trim).filter(|s| !s.is_empty()) {
            let validated = validate_home_url(raw_url)?;
            format!("open_url|{validated}")
        } else if let Some(raw_target) = target.map(str::trim).filter(|s| !s.is_empty()) {
            if raw_target.chars().any(char::is_control) {
                return Err(OsToolError::InvalidInput(
                    "Home target cannot contain control characters".to_string(),
                ));
            }
            format!("control|{raw_target}")
        } else {
            return Err(OsToolError::InvalidInput(
                "home_url or target is required for control_home".to_string(),
            ));
        };
        self.shortcuts
            .run_pack_shortcut("ULTRON Home", &payload, ar)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::os_tools::shortcuts::RunShortcutOptions;
    use crate::os_tools::ExecutionPath;

    struct StubShortcuts(bool);
    impl ShortcutsAdapter for StubShortcuts {
        fn list_shortcuts(&self, _folder: Option<&str>) -> Result<Vec<String>, OsToolError> {
            if self.0 {
                Ok(vec![
                    "ULTRON Weather".into(),
                    "ULTRON Books".into(),
                    "ULTRON Podcasts".into(),
                    "ULTRON Home".into(),
                ])
            } else {
                Ok(vec![])
            }
        }

        fn run_shortcut(
            &self,
            shortcut_name: &str,
            opts: &RunShortcutOptions<'_>,
        ) -> Result<String, OsToolError> {
            Ok(format!("{shortcut_name}:{}", opts.input_text.unwrap_or("")))
        }
    }

    struct StubDictHooks {
        fail_native: bool,
    }
    impl DictionaryHooks for StubDictHooks {
        fn native_lookup(&self, word: &str) -> Result<String, OsToolError> {
            if self.fail_native {
                Err(OsToolError::Execution("DCS returned null".to_string()))
            } else {
                Ok(format!("{word}: the occurrence of happy discoveries by chance"))
            }
        }

        fn url_scheme_fallback(&self, word: &str) -> Result<String, OsToolError> {
            Ok(format!("dict://{word}"))
        }
    }

    #[test]
    fn dictionary_uses_native_api_and_falls_back_to_dict_scheme() {
        let native_ok = MacOsDomain11Adapter::with_hooks(
            Arc::new(StubShortcuts(true)),
            Box::new(StubDictHooks { fail_native: false }),
        );
        let res = native_ok.lookup_definition("serendipity").unwrap();
        assert_eq!(res.path, ExecutionPath::Native);
        assert!(!res.value.opened_dictionary_app);
        assert!(res.value.definition.unwrap().contains("happy discoveries"));

        let fallback = MacOsDomain11Adapter::with_hooks(
            Arc::new(StubShortcuts(true)),
            Box::new(StubDictHooks { fail_native: true }),
        );
        let fb = fallback.lookup_definition("serendipity").unwrap();
        assert_eq!(fb.path, ExecutionPath::PublicFallback);
        assert!(fb.used_fallback);
        assert!(fb.value.opened_dictionary_app);
        assert!(fb.value.definition.is_none());
    }

    #[test]
    fn maps_weather_findmy_and_home_url_validation_work() {
        assert_eq!(
            build_maps_search_url("Cairo Airport").unwrap(),
            "maps://?q=Cairo%20Airport"
        );
        assert_eq!(
            build_maps_directions_url("Cairo Airport", Some("Maadi"), MapsMode::Walking).unwrap(),
            "maps://?saddr=Maadi&daddr=Cairo%20Airport&dirflg=w"
        );
        assert_eq!(MapsMode::parse(Some("r")).unwrap().dirflg(), "r");
        assert!(MapsMode::parse(Some("teleport")).is_err());

        assert_eq!(FindMyTarget::parse(Some("items")).unwrap().url(), "findmy://items");
        assert!(validate_home_url("home://scene/lights-off").is_ok());
        assert!(validate_home_url("com.apple.home://room/living").is_ok());
        assert!(validate_home_url("file:///etc/passwd").is_err());

        let missing = MacOsDomain11Adapter::new(Arc::new(StubShortcuts(false)));
        let err_ar = missing
            .open_weather(WeatherOp::Current, Some("Cairo"), true)
            .unwrap_err()
            .to_string();
        assert!(err_ar.contains("ULTRON Weather"));
        assert!(err_ar.contains("ULTRON Shortcuts Pack"));

        let present = MacOsDomain11Adapter::new(Arc::new(StubShortcuts(true)));
        assert_eq!(
            present.open_book(Some("Dune"), false).unwrap(),
            "ULTRON Books:open_book|Dune"
        );
        assert_eq!(
            present.play_audiobook(Some("Dune"), false).unwrap(),
            "ULTRON Books:play_audiobook|Dune"
        );
        assert_eq!(
            present.play_podcast("Acquired", false).unwrap(),
            "ULTRON Podcasts:play_podcast|Acquired"
        );
        assert_eq!(
            present
                .control_home(Some("home://scene/evening"), None, false)
                .unwrap(),
            "ULTRON Home:open_url|home://scene/evening"
        );
    }

    #[test]
    fn photos_delete_rejects_individual_media_items_honestly() {
        let adapter = MacOsDomain11Adapter::new(Arc::new(StubShortcuts(true)));
        let err = adapter
            .list_photo_containers("IMG_1234", Some("media_item"))
            .unwrap_err()
            .to_string();
        assert!(err.contains("Photos.sdef"));
    }
}
