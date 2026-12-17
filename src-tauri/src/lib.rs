// Links the core crate. Remove once the first command uses it.
use fetchferret_core as _;

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        .run(tauri::generate_context!())
        .expect("error while running FetchFerret");
}
