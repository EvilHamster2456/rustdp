//! Загрузка и сохранение сессий, настроек и паролей.
//!
//! * Сессии — `~/.config/rustdp/sessions.toml`
//! * Настройки — `~/.config/rustdp/settings.toml`
//! * Пароли — системное хранилище ключей (Secret Service на Linux,
//!   Keychain на macOS, Credential Manager на Windows) либо, по выбору
//!   пользователя, в файле сессий.

use std::fs;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::model::{PasswordStorage, SessionProfile};

/// Идентификатор приложения (используется также как D-Bus/GTK application id).
pub const APP_ID: &str = "io.github.rustdp.RustDP";
/// Имя службы в системном хранилище ключей.
const KEYRING_SERVICE: &str = "rustdp";

// ---------------------------------------------------------------------------
// Пути
// ---------------------------------------------------------------------------

/// Каталог конфигурации приложения (создаётся при необходимости).
pub fn config_dir() -> PathBuf {
    let base = dirs::config_dir().unwrap_or_else(|| PathBuf::from("."));
    let dir = base.join("rustdp");
    let _ = fs::create_dir_all(&dir);
    dir
}

pub fn sessions_path() -> PathBuf {
    config_dir().join("sessions.toml")
}

pub fn settings_path() -> PathBuf {
    config_dir().join("settings.toml")
}

// ---------------------------------------------------------------------------
// Сессии
// ---------------------------------------------------------------------------

#[derive(Serialize, Deserialize, Default)]
struct SessionsFile {
    #[serde(default)]
    sessions: Vec<SessionProfile>,
}

/// Загружает сохранённые сессии.
///
/// При ошибке разбора возвращает её текст, чтобы приложение могло
/// показать предупреждение (файл не перезаписывается до сохранения).
pub fn load_sessions() -> Result<Vec<SessionProfile>, String> {
    let path = sessions_path();
    let text = match fs::read_to_string(&path) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(format!("Не удалось прочитать {}: {e}", path.display())),
    };
    let file: SessionsFile = toml::from_str(&text)
        .map_err(|e| format!("Ошибка в {}: {e}", path.display()))?;
    Ok(file.sessions)
}

/// Подготавливает сессии к записи: пароли сохраняются только для профилей
/// с режимом `PasswordStorage::ConfigFile`, для остальных обнуляются.
fn sessions_file_for_save(sessions: &[SessionProfile]) -> SessionsFile {
    let mut clean: Vec<SessionProfile> = sessions.to_vec();
    for p in &mut clean {
        if p.password_storage != PasswordStorage::ConfigFile {
            p.password = None;
        }
    }
    SessionsFile { sessions: clean }
}

/// Сохраняет сессии в TOML.
pub fn save_sessions(sessions: &[SessionProfile]) -> Result<(), String> {
    let file = sessions_file_for_save(sessions);
    let text = toml::to_string_pretty(&file)
        .map_err(|e| format!("Не удалось сериализовать сессии: {e}"))?;

    let path = sessions_path();
    let tmp = path.with_extension("toml.tmp");
    fs::write(&tmp, text)
        .and_then(|_| fs::rename(&tmp, &path))
        .map_err(|e| format!("Не удалось записать {}: {e}", path.display()))?;
    Ok(())
}

// ---------------------------------------------------------------------------
// Пароли в системном хранилище ключей
// ---------------------------------------------------------------------------

/// Доступно ли системное хранилище ключей.
pub fn keyring_available() -> bool {
    keyring::Entry::store_status().is_ok()
}

fn keyring_entry(profile_id: &str) -> Result<keyring::Entry, String> {
    keyring::Entry::new(KEYRING_SERVICE, profile_id)
        .map_err(|e| format!("Хранилище ключей недоступно: {e}"))
}

/// Записывает пароль профиля в системное хранилище ключей.
pub fn save_password_to_keyring(profile_id: &str, password: &str) -> Result<(), String> {
    keyring_entry(profile_id)?.set_password(password).map_err(|e| e.to_string())
}

/// Читает пароль профиля из хранилища ключей (если сохранён).
pub fn load_password_from_keyring(profile_id: &str) -> Option<String> {
    let entry = keyring_entry(profile_id).ok()?;
    match entry.get_password() {
        Ok(p) => Some(p),
        Err(keyring::Error::NoEntry) => None,
        Err(_) => None,
    }
}

/// Удаляет пароль профиля из хранилища ключей (ошибки игнорируются).
pub fn delete_password_from_keyring(profile_id: &str) {
    if let Ok(entry) = keyring_entry(profile_id) {
        let _ = entry.delete_credential();
    }
}

/// Возвращает сохранённый пароль профиля согласно выбранному режиму хранения.
pub fn stored_password(profile: &SessionProfile) -> Option<String> {
    match profile.password_storage {
        PasswordStorage::SystemKeyring => load_password_from_keyring(&profile.id),
        PasswordStorage::ConfigFile => profile.password.clone(),
        PasswordStorage::DoNotSave => None,
    }
}

// ---------------------------------------------------------------------------
// Настройки приложения
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    /// Путь к клиенту FreeRDP. Пустая строка — определять автоматически.
    pub freerdp_binary: String,
    /// Передавать аргументы через переменную окружения (`/args-from:env:`),
    /// чтобы командная строка с паролем не была видна в списке процессов.
    pub hide_cmdline: bool,
    /// Спрашивать подтверждение при выходе с активными подключениями.
    pub confirm_quit_active: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            freerdp_binary: String::new(),
            hide_cmdline: true,
            confirm_quit_active: true,
        }
    }
}

pub fn load_settings() -> Settings {
    let path = settings_path();
    let Ok(text) = fs::read_to_string(&path) else {
        return Settings::default();
    };
    toml::from_str(&text).unwrap_or_default()
}

pub fn save_settings(settings: &Settings) -> Result<(), String> {
    let text = toml::to_string_pretty(settings)
        .map_err(|e| format!("Не удалось сериализовать настройки: {e}"))?;
    fs::write(settings_path(), text)
        .map_err(|e| format!("Не удалось записать настройки: {e}"))?;
    Ok(())
}

// ---------------------------------------------------------------------------
// Поиск FreeRDP
// ---------------------------------------------------------------------------

/// Ищает исполняемый файл в PATH.
fn which(name: &str) -> Option<PathBuf> {
    let path = std::env::var_os("PATH")?;
    for dir in std::env::split_paths(&path) {
        let candidate = dir.join(name);
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    None
}

/// Определяет путь к клиенту FreeRDP: настройка пользователя или PATH.
pub fn resolve_freerdp(settings: &Settings) -> Option<PathBuf> {
    if !settings.freerdp_binary.trim().is_empty() {
        let p = PathBuf::from(settings.freerdp_binary.trim());
        if p.is_file() {
            return Some(p);
        }
        // Возможно, указано просто имя — ищем в PATH.
        if let Some(found) = which(settings.freerdp_binary.trim()) {
            return Some(found);
        }
        return None;
    }
    ["xfreerdp3", "xfreerdp", "sdl-freerdp", "wlfreerdp"]
        .iter()
        .find_map(|name| which(name))
}

// ---------------------------------------------------------------------------
// Тесты
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sessions_roundtrip() {
        // Проверяем сериализацию/десериализацию в памяти:
        // пароль не должен попадать в TOML при режиме «не сохранять».
        let mut p = SessionProfile::new("Тест");
        p.host = "192.168.0.1".into();
        p.username = Some("user".into());
        p.password = Some("secret".into());
        p.password_storage = PasswordStorage::DoNotSave;

        let text = toml::to_string_pretty(&sessions_file_for_save(&[p])).unwrap();
        assert!(!text.contains("secret"), "пароль не должен попасть в TOML");

        let parsed: SessionsFile = toml::from_str(&text).unwrap();
        assert_eq!(parsed.sessions.len(), 1);
        assert_eq!(parsed.sessions[0].host, "192.168.0.1");
        assert_eq!(parsed.sessions[0].name, "Тест");
    }

    #[test]
    fn sessions_with_config_password() {
        let mut p = SessionProfile::new("p");
        p.host = "h".into();
        p.password = Some("cfgpass".into());
        p.password_storage = PasswordStorage::ConfigFile;
        let text = toml::to_string_pretty(&sessions_file_for_save(&[p])).unwrap();
        assert!(text.contains("cfgpass"));
        let parsed: SessionsFile = toml::from_str(&text).unwrap();
        assert_eq!(parsed.sessions[0].password, Some("cfgpass".into()));
    }
}
