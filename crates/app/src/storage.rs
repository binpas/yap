//! Where `config.toml` and the dock layout live: files on the desktop, localStorage in the browser.

use yap_core::config::Config;

/// The config, and a message for the user when the stored one was unreadable.
pub fn load_config() -> (Config, Option<String>) {
    let Some(text) = backend::read(backend::CONFIG) else {
        return (Config::default(), None);
    };
    match Config::from_toml(&text) {
        Ok(config) => (config, None),
        Err(error) => {
            let secs = chrono::Utc::now().timestamp();
            let saved = backend::keep_bad(backend::CONFIG, secs);
            let note = match saved {
                Ok(name) => format!("Config error: {error}. Saved the old file as {name}."),
                Err(why) => {
                    format!("Config error: {error}. The old config could not be kept: {why}.")
                }
            };
            (Config::default(), Some(note))
        }
    }
}

pub fn save_config(config: &Config) -> Result<(), String> {
    backend::write(backend::CONFIG, &config.to_toml())
}

pub fn load_layout() -> Option<String> {
    backend::read(backend::LAYOUT)
}

pub fn save_layout(json: &str) -> Result<(), String> {
    backend::write(backend::LAYOUT, json)
}

#[cfg(not(target_family = "wasm"))]
pub fn last_update_check() -> Option<u64> {
    backend::read("last-update-check")?.trim().parse().ok()
}

#[cfg(not(target_family = "wasm"))]
pub fn save_update_check(seconds: u64) -> Result<(), String> {
    backend::write("last-update-check", &seconds.to_string())
}

#[cfg(not(target_family = "wasm"))]
mod backend {
    use std::path::PathBuf;

    pub const CONFIG: &str = "config.toml";
    pub const LAYOUT: &str = "layout.json";

    fn dir() -> Option<PathBuf> {
        if let Some(dir) = std::env::var_os("YAP_CONFIG_DIR") {
            return Some(PathBuf::from(dir));
        }
        directories::ProjectDirs::from("io.github", "binpas", "yap")
            .map(|d| d.config_dir().to_path_buf())
    }

    pub fn read(name: &str) -> Option<String> {
        std::fs::read_to_string(dir()?.join(name)).ok()
    }

    pub fn write(name: &str, text: &str) -> Result<(), String> {
        let dir = dir().ok_or("No config folder")?;
        std::fs::create_dir_all(&dir)
            .map_err(|e| format!("Cannot create {}: {e}", dir.display()))?;
        let tmp = dir.join(format!("{name}.tmp"));
        std::fs::write(&tmp, text).map_err(|e| format!("Cannot write {}: {e}", tmp.display()))?;
        std::fs::rename(&tmp, dir.join(name)).map_err(|e| format!("Cannot save {name}: {e}"))
    }

    pub fn keep_bad(name: &str, secs: i64) -> Result<String, String> {
        let dir = dir().ok_or("No config folder")?;
        let bad = format!("{name}.bad-{secs}");
        std::fs::rename(dir.join(name), dir.join(&bad)).map_err(|e| e.to_string())?;
        Ok(bad)
    }
}

#[cfg(target_family = "wasm")]
mod backend {
    pub const CONFIG: &str = "yap.config";
    pub const LAYOUT: &str = "yap.layout";

    fn storage() -> Option<web_sys::Storage> {
        web_sys::window()?.local_storage().ok()?
    }

    pub fn read(key: &str) -> Option<String> {
        storage()?.get_item(key).ok()?
    }

    pub fn write(key: &str, text: &str) -> Result<(), String> {
        storage()
            .ok_or("Local storage is not available")?
            .set_item(key, text)
            .map_err(|e| format!("{e:?}"))
    }

    pub fn keep_bad(key: &str, secs: i64) -> Result<String, String> {
        let bad = format!("{key}.bad-{secs}");
        let text = read(key).unwrap_or_default();
        write(&bad, &text)?;
        let _ = storage().map(|s| s.remove_item(key));
        Ok(bad)
    }
}
