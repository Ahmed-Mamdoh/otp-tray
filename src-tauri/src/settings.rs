use serde::{Deserialize, Serialize};
use std::io;
use std::path::Path;

#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Debug)]
pub enum Provider {
    Gmail,
    Yahoo,
    ICloud,
    Zoho,
    Fastmail,
    Custom,
}

impl Provider {
    pub fn imap_host(&self) -> Option<&'static str> {
        match self {
            Provider::Gmail => Some("imap.gmail.com"),
            Provider::Yahoo => Some("imap.mail.yahoo.com"),
            Provider::ICloud => Some("imap.mail.me.com"),
            Provider::Zoho => Some("imap.zoho.com"),
            Provider::Fastmail => Some("imap.fastmail.com"),
            Provider::Custom => None,
        }
    }

    pub fn app_password_url(&self) -> Option<&'static str> {
        match self {
            Provider::Gmail => Some("https://myaccount.google.com/apppasswords"),
            Provider::Yahoo => Some("https://login.yahoo.com/account/security"),
            Provider::ICloud => Some("https://account.apple.com/account/manage"),
            Provider::Zoho => Some("https://accounts.zoho.com/home#security/app_password"),
            Provider::Fastmail => Some("https://app.fastmail.com/settings/security/apps"),
            Provider::Custom => None,
        }
    }
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct AccountConfig {
    pub id: String,
    pub email: String,
    pub provider: Provider,
    pub host: String,
    pub port: u16,
}

/// Window colour mode. `System` follows the Windows light/dark setting.
#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Debug, Default)]
#[serde(rename_all = "lowercase")]
pub enum ThemePref {
    #[default]
    System,
    Light,
    Dark,
}

impl ThemePref {
    pub fn to_tauri(self) -> Option<tauri::Theme> {
        match self {
            ThemePref::System => None,
            ThemePref::Light => Some(tauri::Theme::Light),
            ThemePref::Dark => Some(tauri::Theme::Dark),
        }
    }
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(default)]
pub struct Settings {
    pub accounts: Vec<AccountConfig>,
    pub start_with_windows: bool,
    pub clear_clipboard_after_secs: Option<u64>,
    pub allow_clipboard_history: bool,
    pub theme: ThemePref,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            accounts: Vec::new(),
            start_with_windows: true,
            clear_clipboard_after_secs: Some(120),
            allow_clipboard_history: false,
            theme: ThemePref::System,
        }
    }
}

const FILE_NAME: &str = "settings.json";

/// Loads settings from `dir/settings.json`. A missing file yields defaults.
/// A file that exists but does not parse is renamed to `settings.json.bak`
/// (replacing any previous backup) and defaults are returned.
pub fn load(dir: &Path) -> Settings {
    let path = dir.join(FILE_NAME);
    let text = match std::fs::read_to_string(&path) {
        Ok(text) => text,
        Err(_) => return Settings::default(),
    };
    match serde_json::from_str::<Settings>(&text) {
        Ok(settings) => settings,
        Err(_) => {
            let _ = std::fs::rename(&path, dir.join("settings.json.bak"));
            Settings::default()
        }
    }
}

/// Writes settings atomically: serialize to `settings.json.tmp`, then rename
/// over `settings.json`. Creates `dir` if it does not exist.
pub fn save(dir: &Path, s: &Settings) -> io::Result<()> {
    std::fs::create_dir_all(dir)?;
    let json = serde_json::to_string_pretty(s).map_err(io::Error::other)?;
    let tmp = dir.join("settings.json.tmp");
    std::fs::write(&tmp, json)?;
    std::fs::rename(&tmp, dir.join(FILE_NAME))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_match_spec() {
        let s = Settings::default();
        assert!(s.accounts.is_empty());
        assert!(s.start_with_windows);
        assert_eq!(s.clear_clipboard_after_secs, Some(120));
        assert!(!s.allow_clipboard_history);
        assert_eq!(s.theme, ThemePref::System);
    }

    #[test]
    fn theme_is_lowercase_and_optional_in_old_files() {
        let old: Settings = serde_json::from_str(r#"{"start_with_windows":false}"#).unwrap();
        assert_eq!(old.theme, ThemePref::System);
        let dark: Settings = serde_json::from_str(r#"{"theme":"dark"}"#).unwrap();
        assert_eq!(dark.theme, ThemePref::Dark);
        assert_eq!(ThemePref::Dark.to_tauri(), Some(tauri::Theme::Dark));
        assert_eq!(ThemePref::System.to_tauri(), None);
    }

    #[test]
    fn provider_hosts_and_urls() {
        assert_eq!(Provider::Gmail.imap_host(), Some("imap.gmail.com"));
        assert_eq!(Provider::Yahoo.imap_host(), Some("imap.mail.yahoo.com"));
        assert_eq!(Provider::ICloud.imap_host(), Some("imap.mail.me.com"));
        assert_eq!(Provider::Zoho.imap_host(), Some("imap.zoho.com"));
        assert_eq!(Provider::Fastmail.imap_host(), Some("imap.fastmail.com"));
        assert_eq!(Provider::Custom.imap_host(), None);
        assert_eq!(
            Provider::Gmail.app_password_url(),
            Some("https://myaccount.google.com/apppasswords")
        );
        assert_eq!(
            Provider::Yahoo.app_password_url(),
            Some("https://login.yahoo.com/account/security")
        );
        assert_eq!(
            Provider::ICloud.app_password_url(),
            Some("https://account.apple.com/account/manage")
        );
        assert_eq!(
            Provider::Fastmail.app_password_url(),
            Some("https://app.fastmail.com/settings/security/apps")
        );
        assert_eq!(
            Provider::Zoho.app_password_url(),
            Some("https://accounts.zoho.com/home#security/app_password")
        );
        assert_eq!(Provider::Custom.app_password_url(), None);
    }

    fn sample() -> Settings {
        Settings {
            accounts: vec![AccountConfig {
                id: "acct-1".into(),
                email: "user@example.com".into(),
                provider: Provider::Fastmail,
                host: "imap.fastmail.com".into(),
                port: 993,
            }],
            start_with_windows: false,
            clear_clipboard_after_secs: None,
            allow_clipboard_history: true,
            theme: ThemePref::Light,
        }
    }

    #[test]
    fn roundtrip_save_load() {
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("nested").join("app");
        save(&target, &sample()).unwrap();
        assert!(target.join("settings.json").exists());
        assert!(!target.join("settings.json.tmp").exists());
        assert_eq!(load(&target), sample());
    }

    #[test]
    fn missing_file_yields_default() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(load(dir.path()), Settings::default());
    }

    #[test]
    fn older_file_missing_fields_still_loads() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("settings.json"), r#"{"accounts": []}"#).unwrap();
        let s = load(dir.path());
        assert_eq!(s, Settings::default());
    }

    #[test]
    fn corrupt_file_falls_back_and_backs_up() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("settings.json");
        let bak = dir.path().join("settings.json.bak");
        std::fs::write(&bak, "old backup").unwrap();
        std::fs::write(&file, "{not json").unwrap();
        assert_eq!(load(dir.path()), Settings::default());
        assert!(!file.exists());
        assert_eq!(std::fs::read_to_string(&bak).unwrap(), "{not json");
    }

    #[test]
    fn password_never_in_settings_json() {
        let json = serde_json::to_string(&sample()).unwrap();
        assert!(!json.to_lowercase().contains("password"));
    }
}
