use super::shortcuts::{MacOsShortcutsAdapter, ShortcutsAdapter};
use super::{
    dlopen_sym, run_checked_command, try_private_with_fallback, FallbackOutcome, OsToolError,
};
use std::sync::Arc;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProxyInfo {
    pub service: String,
    pub enabled: bool,
    pub server: Option<String>,
    pub port: Option<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct SpeedTestResult {
    pub download_mbps: Option<f64>,
    pub upload_mbps: Option<f64>,
    pub responsiveness_rpm: Option<f64>,
    pub fallback_text: Option<String>,
}

pub trait NetworkAdapter: Send + Sync {
    fn wifi_status(&self) -> Result<String, OsToolError>;
    fn list_wifi(&self) -> Result<Vec<String>, OsToolError>;
    fn toggle_wifi(&self, enabled: bool) -> Result<bool, OsToolError>;
    fn connect_wifi(&self, ssid: &str, password: Option<&str>) -> Result<String, OsToolError>;
    fn bluetooth_status(&self) -> Result<bool, OsToolError>;
    fn toggle_bluetooth(&self, enabled: bool) -> Result<FallbackOutcome<bool>, OsToolError>;
    fn toggle_bluetooth_localized(
        &self,
        enabled: bool,
        _ar: bool,
    ) -> Result<FallbackOutcome<bool>, OsToolError> {
        self.toggle_bluetooth(enabled)
    }
    fn list_vpn(&self) -> Result<Vec<String>, OsToolError>;
    fn vpn_connect(&self, service_name: &str) -> Result<String, OsToolError>;
    fn vpn_disconnect(&self, service_name: &str) -> Result<String, OsToolError>;
    fn ip_info(&self) -> Result<String, OsToolError>;
    fn list_network_services(&self) -> Result<Vec<String>, OsToolError>;
    fn get_dns(&self, service: &str) -> Result<Vec<String>, OsToolError>;
    fn set_dns(&self, service: &str, servers: &[String]) -> Result<String, OsToolError>;
    fn get_proxy(&self, service: &str) -> Result<ProxyInfo, OsToolError>;
    fn set_proxy(
        &self,
        service: &str,
        enabled: bool,
        host: Option<&str>,
        port: Option<u16>,
    ) -> Result<String, OsToolError>;
    fn get_location(&self) -> Result<String, OsToolError>;
    fn switch_location(&self, location: &str) -> Result<String, OsToolError>;
    fn set_airdrop(&self, mode: &str) -> Result<String, OsToolError>;
    fn set_airdrop_localized(&self, mode: &str, _ar: bool) -> Result<String, OsToolError> {
        self.set_airdrop(mode)
    }
    fn speed_test(&self) -> Result<SpeedTestResult, OsToolError>;
}

pub(crate) trait BluetoothHooks: Send + Sync {
    fn private_set_power(&self, enabled: bool) -> Result<bool, OsToolError>;
    fn public_power_fallback(&self, enabled: bool) -> Result<bool, OsToolError>;
    fn public_power_fallback_localized(&self, enabled: bool, _ar: bool) -> Result<bool, OsToolError> {
        self.public_power_fallback(enabled)
    }
}

struct LiveBluetoothHooks {
    shortcuts: Arc<dyn ShortcutsAdapter>,
}

impl BluetoothHooks for LiveBluetoothHooks {
    fn private_set_power(&self, enabled: bool) -> Result<bool, OsToolError> {
        #[cfg(target_os = "macos")]
        {
            let sym = dlopen_sym(
                c"/System/Library/Frameworks/IOBluetooth.framework/IOBluetooth",
                c"IOBluetoothPreferenceSetControllerPowerState",
            )
            .ok_or_else(|| {
                OsToolError::Execution("Bluetooth power control symbol unavailable".to_string())
            })?;
            let set_fn: unsafe extern "C" fn(i32) = unsafe { std::mem::transmute(sym) };
            let desired = i32::from(enabled);
            unsafe { set_fn(desired) };

            if let Some(get_sym) = dlopen_sym(
                c"/System/Library/Frameworks/IOBluetooth.framework/IOBluetooth",
                c"IOBluetoothPreferenceGetControllerPowerState",
            ) {
                let get_fn: unsafe extern "C" fn() -> i32 = unsafe { std::mem::transmute(get_sym) };
                for attempt in 0..5 {
                    if unsafe { get_fn() } == desired {
                        return Ok(enabled);
                    }
                    if attempt < 4 {
                        std::thread::sleep(std::time::Duration::from_millis(50));
                    }
                }
                return Err(OsToolError::Execution(
                    "Bluetooth power state did not update via private API".to_string(),
                ));
            }
            Ok(enabled)
        }
        #[cfg(not(target_os = "macos"))]
        {
            let _ = enabled;
            Err(OsToolError::Execution("macOS only".to_string()))
        }
    }

    fn public_power_fallback(&self, enabled: bool) -> Result<bool, OsToolError> {
        self.public_power_fallback_localized(enabled, false)
    }

    fn public_power_fallback_localized(&self, enabled: bool, ar: bool) -> Result<bool, OsToolError> {
        let val = if enabled { "1" } else { "0" };
        for bin in ["/opt/homebrew/bin/blueutil", "/usr/local/bin/blueutil"] {
            if std::path::Path::new(bin).exists()
                && run_checked_command(bin, &["-p", val], "blueutil fallback").is_ok()
            {
                return Ok(enabled);
            }
        }
        let mode = if enabled { "on" } else { "off" };
        self.shortcuts
            .run_pack_shortcut("ULTRON Bluetooth", mode, ar)?;
        Ok(enabled)
    }
}

pub(crate) trait AirDropHooks: Send + Sync {
    fn private_set_airdrop(&self, normalized_mode: &str) -> Result<String, OsToolError>;
    fn public_airdrop_fallback(&self, normalized_mode: &str) -> Result<String, OsToolError>;
    fn public_airdrop_fallback_localized(
        &self,
        normalized_mode: &str,
        _ar: bool,
    ) -> Result<String, OsToolError> {
        self.public_airdrop_fallback(normalized_mode)
    }
}

struct LiveAirDropHooks {
    shortcuts: Arc<dyn ShortcutsAdapter>,
}

impl AirDropHooks for LiveAirDropHooks {
    fn private_set_airdrop(&self, normalized_mode: &str) -> Result<String, OsToolError> {
        run_checked_command(
            "/usr/bin/defaults",
            &[
                "write",
                "com.apple.sharingd",
                "DiscoverableMode",
                "-string",
                normalized_mode,
            ],
            "set AirDrop mode",
        )?;
        let _ = run_checked_command("/usr/bin/killall", &["sharingd"], "restart sharingd");
        Ok(normalized_mode.to_string())
    }

    fn public_airdrop_fallback(&self, normalized_mode: &str) -> Result<String, OsToolError> {
        self.public_airdrop_fallback_localized(normalized_mode, false)
    }

    fn public_airdrop_fallback_localized(
        &self,
        normalized_mode: &str,
        ar: bool,
    ) -> Result<String, OsToolError> {
        self.shortcuts
            .run_pack_shortcut("ULTRON AirDrop", normalized_mode, ar)?;
        Ok(normalized_mode.to_string())
    }
}

pub struct MacOsNetworkAdapter {
    shortcuts: Arc<dyn ShortcutsAdapter>,
    bt_hooks: Box<dyn BluetoothHooks>,
    airdrop_hooks: Box<dyn AirDropHooks>,
}

impl Default for MacOsNetworkAdapter {
    fn default() -> Self {
        let shortcuts: Arc<dyn ShortcutsAdapter> = Arc::new(MacOsShortcutsAdapter);
        Self {
            bt_hooks: Box::new(LiveBluetoothHooks {
                shortcuts: shortcuts.clone(),
            }),
            airdrop_hooks: Box::new(LiveAirDropHooks {
                shortcuts: shortcuts.clone(),
            }),
            shortcuts,
        }
    }
}

impl MacOsNetworkAdapter {
    pub fn with_shortcuts(mut self, shortcuts: Arc<dyn ShortcutsAdapter>) -> Self {
        self.bt_hooks = Box::new(LiveBluetoothHooks {
            shortcuts: shortcuts.clone(),
        });
        self.airdrop_hooks = Box::new(LiveAirDropHooks {
            shortcuts: shortcuts.clone(),
        });
        self.shortcuts = shortcuts;
        self
    }

    #[cfg(test)]
    fn with_bt_hooks(bt_hooks: Box<dyn BluetoothHooks>) -> Self {
        let shortcuts: Arc<dyn ShortcutsAdapter> = Arc::new(MacOsShortcutsAdapter);
        Self {
            bt_hooks,
            airdrop_hooks: Box::new(LiveAirDropHooks {
                shortcuts: shortcuts.clone(),
            }),
            shortcuts,
        }
    }

    #[cfg(test)]
    fn with_airdrop_hooks(airdrop_hooks: Box<dyn AirDropHooks>) -> Self {
        let shortcuts: Arc<dyn ShortcutsAdapter> = Arc::new(MacOsShortcutsAdapter);
        Self {
            bt_hooks: Box::new(LiveBluetoothHooks {
                shortcuts: shortcuts.clone(),
            }),
            airdrop_hooks,
            shortcuts,
        }
    }

    #[cfg(test)]
    pub(crate) fn set_airdrop_with_path(
        &self,
        mode: &str,
    ) -> Result<FallbackOutcome<String>, OsToolError> {
        self.set_airdrop_with_path_localized(mode, false)
    }

    pub(crate) fn set_airdrop_with_path_localized(
        &self,
        mode: &str,
        ar: bool,
    ) -> Result<FallbackOutcome<String>, OsToolError> {
        let normalized = normalize_airdrop_mode(mode)?;
        try_private_with_fallback(
            || self.airdrop_hooks.private_set_airdrop(normalized),
            || self.airdrop_hooks.public_airdrop_fallback_localized(normalized, ar),
        )
    }

    fn validate_arg_value(val: &str, field: &str) -> Result<String, OsToolError> {
        let trimmed = val.trim();
        if trimmed.is_empty() || trimmed.contains('\0') {
            return Err(OsToolError::InvalidInput(format!(
                "{field} cannot be empty or contain NUL bytes"
            )));
        }
        Ok(trimmed.to_string())
    }

    fn detect_wifi_device() -> Result<String, OsToolError> {
        let ports = run_checked_command(
            "/usr/sbin/networksetup",
            &["-listallhardwareports"],
            "list hardware ports",
        )?;
        let mut saw_wifi = false;
        for line in ports.lines() {
            let trimmed = line.trim();
            if trimmed.starts_with("Hardware Port:")
                && (trimmed.contains("Wi-Fi") || trimmed.contains("AirPort"))
            {
                saw_wifi = true;
            } else if saw_wifi {
                if let Some(dev) = trimmed.strip_prefix("Device:") {
                    let clean = dev.trim();
                    if !clean.is_empty() {
                        return Ok(clean.to_string());
                    }
                }
                saw_wifi = false;
            }
        }
        Ok("en0".to_string())
    }
}

pub fn normalize_airdrop_mode(raw: &str) -> Result<&'static str, OsToolError> {
    match raw.trim().to_lowercase().as_str() {
        "off" | "disabled" | "receiving_off" => Ok("Off"),
        "contacts" | "contacts_only" | "contacts only" => Ok("Contacts Only"),
        "everyone" | "all" => Ok("Everyone"),
        other => Err(OsToolError::InvalidInput(format!(
            "unsupported AirDrop mode '{other}' (expected Off, Contacts Only, or Everyone)"
        ))),
    }
}

pub fn parse_network_quality_output(raw: &str) -> SpeedTestResult {
    let trimmed = raw.trim();
    if let Ok(json) = serde_json::from_str::<serde_json::Value>(trimmed) {
        let dl_mbps = json
            .get("dl_throughput")
            .and_then(|v| v.as_f64())
            .map(|dl| dl / 1_000_000.0);
        let ul_mbps = json
            .get("ul_throughput")
            .and_then(|v| v.as_f64())
            .map(|ul| ul / 1_000_000.0);
        let responsiveness_rpm = json
            .get("responsiveness")
            .or_else(|| json.get("dl_responsiveness"))
            .and_then(|v| v.as_f64());
        if dl_mbps.is_some() || ul_mbps.is_some() {
            return SpeedTestResult {
                download_mbps: dl_mbps,
                upload_mbps: ul_mbps,
                responsiveness_rpm,
                fallback_text: None,
            };
        }
    }
    SpeedTestResult {
        download_mbps: None,
        upload_mbps: None,
        responsiveness_rpm: None,
        fallback_text: Some(trimmed.lines().take(6).collect::<Vec<_>>().join("; ")),
    }
}

#[cfg(target_os = "macos")]
fn scan_wifi_corewlan() -> Result<Vec<String>, OsToolError> {
    use objc2::rc::Retained;
    use objc2::runtime::{AnyClass, AnyObject, Bool};
    use objc2::{msg_send, sel};
    use objc2_foundation::{NSArray, NSError, NSString};

    let handle = unsafe {
        libc::dlopen(
            c"/System/Library/Frameworks/CoreWLAN.framework/CoreWLAN".as_ptr(),
            libc::RTLD_LAZY,
        )
    };
    if handle.is_null() {
        return Err(OsToolError::Execution("CoreWLAN unavailable".to_string()));
    }
    let cls = AnyClass::get(c"CWWiFiClient")
        .ok_or_else(|| OsToolError::Execution("CWWiFiClient unavailable".to_string()))?;
    let client: Option<Retained<AnyObject>> = unsafe { msg_send![cls, sharedWiFiClient] };
    let client = client.ok_or_else(|| OsToolError::Execution("no Wi-Fi client".to_string()))?;
    let iface: Option<Retained<AnyObject>> = unsafe { msg_send![&client, interface] };
    let iface = iface.ok_or_else(|| OsToolError::Execution("no Wi-Fi interface".to_string()))?;
    let responds: Bool =
        unsafe { msg_send![&iface, respondsToSelector: sel!(scanForNetworksWithName:error:)] };
    if !responds.as_bool() {
        return Err(OsToolError::Execution(
            "CoreWLAN scan method unavailable".to_string(),
        ));
    }
    let mut err: *mut NSError = std::ptr::null_mut();
    let null_name: *const NSString = std::ptr::null();
    let nets: Option<Retained<AnyObject>> =
        unsafe { msg_send![&iface, scanForNetworksWithName: null_name, error: &mut err] };
    let nets = nets.ok_or_else(|| OsToolError::Execution("Wi-Fi scan returned none".to_string()))?;
    let arr: Option<Retained<NSArray<AnyObject>>> = unsafe { msg_send![&nets, allObjects] };
    let arr = arr.ok_or_else(|| OsToolError::Execution("Wi-Fi scan list unavailable".to_string()))?;
    let mut ssids = Vec::new();
    for net in arr.iter() {
        let ssid_obj: Option<Retained<NSString>> = unsafe { msg_send![&net, ssid] };
        if let Some(s) = ssid_obj {
            let name = s.to_string();
            if !name.is_empty() && !ssids.contains(&name) {
                ssids.push(name);
            }
        }
    }
    Ok(ssids)
}

impl NetworkAdapter for MacOsNetworkAdapter {
    fn wifi_status(&self) -> Result<String, OsToolError> {
        let dev = Self::detect_wifi_device()?;
        let power = run_checked_command(
            "/usr/sbin/networksetup",
            &["-getairportpower", &dev],
            "read Wi-Fi power status",
        )?;
        let net = run_checked_command(
            "/usr/sbin/networksetup",
            &["-getairportnetwork", &dev],
            "read Wi-Fi network",
        )
        .unwrap_or_default();
        if net.is_empty() {
            Ok(power)
        } else {
            Ok(format!("{power}; {net}"))
        }
    }

    fn list_wifi(&self) -> Result<Vec<String>, OsToolError> {
        #[cfg(target_os = "macos")]
        if let Ok(ssids) = scan_wifi_corewlan() {
            if !ssids.is_empty() {
                return Ok(ssids);
            }
        }
        let dev = Self::detect_wifi_device()?;
        let out = run_checked_command(
            "/usr/sbin/networksetup",
            &["-listpreferredwirelessnetworks", &dev],
            "list Wi-Fi networks",
        )?;
        Ok(out
            .lines()
            .skip(1)
            .map(str::trim)
            .filter(|l| !l.is_empty())
            .map(str::to_string)
            .collect())
    }

    fn toggle_wifi(&self, enabled: bool) -> Result<bool, OsToolError> {
        let dev = Self::detect_wifi_device()?;
        let state = if enabled { "on" } else { "off" };
        run_checked_command(
            "/usr/sbin/networksetup",
            &["-setairportpower", &dev, state],
            "toggle Wi-Fi power",
        )?;
        Ok(enabled)
    }

    fn connect_wifi(&self, ssid: &str, password: Option<&str>) -> Result<String, OsToolError> {
        let clean_ssid = Self::validate_arg_value(ssid, "ssid")?;
        let dev = Self::detect_wifi_device()?;
        if let Some(pw) = password.map(str::trim).filter(|s| !s.is_empty()) {
            run_checked_command(
                "/usr/sbin/networksetup",
                &["-setairportnetwork", &dev, &clean_ssid, pw],
                "connect to Wi-Fi network",
            )?;
        } else {
            run_checked_command(
                "/usr/sbin/networksetup",
                &["-setairportnetwork", &dev, &clean_ssid],
                "connect to Wi-Fi network",
            )?;
        }
        Ok(clean_ssid)
    }

    fn bluetooth_status(&self) -> Result<bool, OsToolError> {
        #[cfg(target_os = "macos")]
        {
            if let Some(sym) = dlopen_sym(
                c"/System/Library/Frameworks/IOBluetooth.framework/IOBluetooth",
                c"IOBluetoothPreferenceGetControllerPowerState",
            ) {
                let func: unsafe extern "C" fn() -> i32 = unsafe { std::mem::transmute(sym) };
                return Ok(unsafe { func() } == 1);
            }
        }
        let raw = run_checked_command(
            "/usr/sbin/system_profiler",
            &["SPBluetoothDataType"],
            "read Bluetooth status",
        )?;
        Ok(raw
            .lines()
            .any(|l| l.contains("State:") && l.to_lowercase().contains("on")))
    }

    fn toggle_bluetooth(&self, enabled: bool) -> Result<FallbackOutcome<bool>, OsToolError> {
        self.toggle_bluetooth_localized(enabled, false)
    }

    fn toggle_bluetooth_localized(
        &self,
        enabled: bool,
        ar: bool,
    ) -> Result<FallbackOutcome<bool>, OsToolError> {
        try_private_with_fallback(
            || self.bt_hooks.private_set_power(enabled),
            || self.bt_hooks.public_power_fallback_localized(enabled, ar),
        )
    }

    fn list_vpn(&self) -> Result<Vec<String>, OsToolError> {
        let out = run_checked_command("/usr/sbin/scutil", &["--nc", "list"], "list VPN services")?;
        let items: Vec<String> = out
            .lines()
            .map(str::trim)
            .filter(|l| l.starts_with('*'))
            .map(str::to_string)
            .collect();
        Ok(items)
    }

    fn vpn_connect(&self, service_name: &str) -> Result<String, OsToolError> {
        let clean = Self::validate_arg_value(service_name, "vpn_name")?;
        run_checked_command("/usr/sbin/scutil", &["--nc", "start", &clean], "connect VPN")?;
        Ok(clean)
    }

    fn vpn_disconnect(&self, service_name: &str) -> Result<String, OsToolError> {
        let clean = Self::validate_arg_value(service_name, "vpn_name")?;
        run_checked_command("/usr/sbin/scutil", &["--nc", "stop", &clean], "disconnect VPN")?;
        Ok(clean)
    }

    fn ip_info(&self) -> Result<String, OsToolError> {
        let dev = Self::detect_wifi_device()?;
        if let Ok(ip) = run_checked_command(
            "/usr/sbin/ipconfig",
            &["getifaddr", &dev],
            "read active IPv4 address",
        ) {
            if !ip.is_empty() {
                return Ok(format!("{dev}: {ip}"));
            }
        }
        run_checked_command("/usr/sbin/scutil", &["--nwi"], "read network IP info")
    }

    fn list_network_services(&self) -> Result<Vec<String>, OsToolError> {
        let raw = run_checked_command(
            "/usr/sbin/networksetup",
            &["-listallnetworkservices"],
            "list network services",
        )?;
        Ok(raw
            .lines()
            .skip(1)
            .map(str::trim)
            .filter(|l| !l.is_empty() && !l.starts_with('*'))
            .map(str::to_string)
            .collect())
    }

    fn get_dns(&self, service: &str) -> Result<Vec<String>, OsToolError> {
        let svc = Self::validate_arg_value(service, "service")?;
        let raw = run_checked_command(
            "/usr/sbin/networksetup",
            &["-getdnsservers", &svc],
            "read DNS servers",
        )?;
        if raw.contains("There aren't any DNS Servers set") {
            return Ok(Vec::new());
        }
        Ok(raw
            .lines()
            .map(str::trim)
            .filter(|l| !l.is_empty())
            .map(str::to_string)
            .collect())
    }

    fn set_dns(&self, service: &str, servers: &[String]) -> Result<String, OsToolError> {
        let svc = Self::validate_arg_value(service, "service")?;
        let mut args: Vec<String> = vec!["-setdnsservers".to_string(), svc.clone()];
        if servers.is_empty() {
            args.push("Empty".to_string());
        } else {
            for s in servers {
                args.push(Self::validate_arg_value(s, "dns_server")?);
            }
        }
        let arg_refs: Vec<&str> = args.iter().map(String::as_str).collect();
        run_checked_command("/usr/sbin/networksetup", &arg_refs, "set DNS servers")?;
        Ok(svc)
    }

    fn get_proxy(&self, service: &str) -> Result<ProxyInfo, OsToolError> {
        let svc = Self::validate_arg_value(service, "service")?;
        let raw = run_checked_command(
            "/usr/sbin/networksetup",
            &["-getwebproxy", &svc],
            "read HTTP proxy settings",
        )?;
        let mut enabled = false;
        let mut server = None;
        let mut port = None;
        for line in raw.lines() {
            if let Some((k, v)) = line.split_once(':') {
                let key = k.trim().to_lowercase();
                let val = v.trim();
                match key.as_str() {
                    "enabled" => enabled = val.eq_ignore_ascii_case("yes"),
                    "server" if !val.is_empty() => server = Some(val.to_string()),
                    "port" if !val.is_empty() && val != "0" => port = Some(val.to_string()),
                    _ => {}
                }
            }
        }
        Ok(ProxyInfo {
            service: svc,
            enabled,
            server,
            port,
        })
    }

    fn set_proxy(
        &self,
        service: &str,
        enabled: bool,
        host: Option<&str>,
        port: Option<u16>,
    ) -> Result<String, OsToolError> {
        let svc = Self::validate_arg_value(service, "service")?;
        if enabled {
            let h = host
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or_else(|| OsToolError::InvalidInput("proxy host is required".to_string()))?;
            let p = port.ok_or_else(|| OsToolError::InvalidInput("proxy port is required".to_string()))?;
            let p_str = p.to_string();
            run_checked_command(
                "/usr/sbin/networksetup",
                &["-setwebproxy", &svc, h, &p_str],
                "enable HTTP proxy",
            )?;
            run_checked_command(
                "/usr/sbin/networksetup",
                &["-setsecurewebproxy", &svc, h, &p_str],
                "enable HTTPS proxy",
            )?;
        } else {
            run_checked_command(
                "/usr/sbin/networksetup",
                &["-setwebproxystate", &svc, "off"],
                "disable HTTP proxy",
            )?;
            run_checked_command(
                "/usr/sbin/networksetup",
                &["-setsecurewebproxystate", &svc, "off"],
                "disable HTTPS proxy",
            )?;
        }
        Ok(svc)
    }

    fn get_location(&self) -> Result<String, OsToolError> {
        run_checked_command(
            "/usr/sbin/networksetup",
            &["-getcurrentlocation"],
            "read current network location",
        )
    }

    fn switch_location(&self, location: &str) -> Result<String, OsToolError> {
        let clean = Self::validate_arg_value(location, "location")?;
        run_checked_command(
            "/usr/sbin/networksetup",
            &["-switchtolocation", &clean],
            "switch network location",
        )?;
        Ok(clean)
    }

    fn set_airdrop(&self, mode: &str) -> Result<String, OsToolError> {
        self.set_airdrop_localized(mode, false)
    }

    fn set_airdrop_localized(&self, mode: &str, ar: bool) -> Result<String, OsToolError> {
        Ok(self.set_airdrop_with_path_localized(mode, ar)?.value)
    }

    fn speed_test(&self) -> Result<SpeedTestResult, OsToolError> {
        let raw = run_checked_command(
            "/usr/bin/networkQuality",
            &["-c"],
            "run network speed test",
        )?;
        Ok(parse_network_quality_output(&raw))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::os_tools::ExecutionPath;

    struct FailingPrivateBtHooks;
    impl BluetoothHooks for FailingPrivateBtHooks {
        fn private_set_power(&self, _enabled: bool) -> Result<bool, OsToolError> {
            Err(OsToolError::Execution("IOBluetooth blocked".to_string()))
        }

        fn public_power_fallback(&self, enabled: bool) -> Result<bool, OsToolError> {
            Ok(enabled)
        }
    }

    #[test]
    fn bluetooth_private_failure_triggers_public_fallback_and_validates_airdrop() {
        let net = MacOsNetworkAdapter::with_bt_hooks(Box::new(FailingPrivateBtHooks));
        let outcome = net.toggle_bluetooth(false).unwrap();
        assert_eq!(outcome.path, ExecutionPath::PublicFallback);
        assert!(outcome.used_fallback);
        assert!(!outcome.value);

        assert_eq!(normalize_airdrop_mode("contacts_only").unwrap(), "Contacts Only");
        assert!(normalize_airdrop_mode("malicious").is_err());

        let parsed = parse_network_quality_output(
            r#"{"dl_throughput": 250000000.0, "ul_throughput": 85000000.0, "responsiveness": 420.0}"#,
        );
        assert!((parsed.download_mbps.unwrap() - 250.0).abs() < 0.01);
        assert!((parsed.upload_mbps.unwrap() - 85.0).abs() < 0.01);
        assert!((parsed.responsiveness_rpm.unwrap() - 420.0).abs() < 0.01);
    }

    #[test]
    fn set_airdrop_private_failure_triggers_public_fallback_and_errors_if_both_fail() {
        struct FailingPrivateAirDropHooks {
            fail_public: bool,
        }
        impl AirDropHooks for FailingPrivateAirDropHooks {
            fn private_set_airdrop(&self, _normalized_mode: &str) -> Result<String, OsToolError> {
                Err(OsToolError::Execution("sharingd write failed".to_string()))
            }

            fn public_airdrop_fallback(&self, normalized_mode: &str) -> Result<String, OsToolError> {
                if self.fail_public {
                    Err(OsToolError::Execution("public fallback unavailable".to_string()))
                } else {
                    Ok(normalized_mode.to_string())
                }
            }
        }

        let net_fallback = MacOsNetworkAdapter::with_airdrop_hooks(Box::new(
            FailingPrivateAirDropHooks { fail_public: false },
        ));
        let outcome = net_fallback.set_airdrop_with_path("everyone").unwrap();
        assert_eq!(outcome.path, ExecutionPath::PublicFallback);
        assert!(outcome.used_fallback);
        assert_eq!(outcome.value, "Everyone");
        assert_eq!(net_fallback.set_airdrop("contacts_only").unwrap(), "Contacts Only");

        let net_both_fail = MacOsNetworkAdapter::with_airdrop_hooks(Box::new(
            FailingPrivateAirDropHooks { fail_public: true },
        ));
        let err = net_both_fail.set_airdrop("everyone").unwrap_err();
        assert!(err.to_string().contains("public fallback unavailable"));
    }
}
