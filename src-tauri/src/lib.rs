pub mod audio;
pub mod ipc;
pub mod keychain;
pub mod os_tools;
pub mod safety;
pub mod sidecar;

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        .run(tauri::generate_context!())
        .expect("error while running tauri application");
}
