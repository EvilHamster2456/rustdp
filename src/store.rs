//! Загрузка и сохранение сессий, настроек и паролей.
//!
//! * Сессии — `~/.config/rustdp/sessions.toml`
//! * Настройки — `~/.config/rustdp/settings.toml`
//! * Пароли — системное хранилище ключей (Secret Service на Linux,
//!   Keychain на macOS, Credential Manager на Windows) либо, по выбору
//!   пользователя, в файле сессий.

use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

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
///
/// Права — `0700`: в каталоге может лежать `sessions.toml` с паролем
/// в открытом виде (режим «файл конфигурации»).
pub fn config_dir() -> PathBuf {
    let base = dirs::config_dir()
        .or_else(|| dirs::home_dir().map(|home| home.join(".config")))
        .unwrap_or_else(|| {
            eprintln!(
                "rustdp: не удалось определить каталог конфигурации (нет HOME/XDG_CONFIG_HOME), \
                 используется текущий каталог"
            );
            PathBuf::from(".")
        });
    let dir = base.join("rustdp");
    if let Err(e) = fs::create_dir_all(&dir) {
        eprintln!("rustdp: не удалось создать {}: {e}", dir.display());
    }
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(&dir, fs::Permissions::from_mode(0o700));
    }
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
/// При ошибке разбора возвращает её текст и **не трогает** исходный файл,
/// оставляя рядом копию `sessions.toml.bak`, чтобы последующее сохранение
/// не затерло данные пользователя.
pub fn load_sessions() -> Result<Vec<SessionProfile>, String> {
    load_sessions_at(&sessions_path())
}

/// То же для произвольного пути (используется в тестах).
pub fn load_sessions_at(path: &Path) -> Result<Vec<SessionProfile>, String> {
    let text = match fs::read_to_string(path) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(format!("Не удалось прочитать {}: {e}", path.display())),
    };
    match toml::from_str::<SessionsFile>(&text) {
        Ok(file) => Ok(file.sessions),
        Err(e) => {
            let backup = backup_path(path);
            let note = match fs::copy(path, &backup) {
                Ok(_) => format!(
                    "Исходный файл сохранён как {} — после исправления его можно вернуть на место.",
                    backup.display()
                ),
                Err(err) => format!(
                    "Резервную копию {} создать не удалось: {err}",
                    backup.display()
                ),
            };
            Err(format!("Ошибка в {}: {e}\n\n{note}", path.display()))
        }
    }
}

/// Путь резервной копии: `sessions.toml` → `sessions.toml.bak`.
fn backup_path(path: &Path) -> PathBuf {
    let mut name = path.file_name().unwrap_or_default().to_os_string();
    name.push(".bak");
    path.with_file_name(name)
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

/// Сохраняет сессии в TOML (атомарно, права `0600`).
pub fn save_sessions(sessions: &[SessionProfile]) -> Result<(), String> {
    save_sessions_at(&sessions_path(), sessions)
}

/// То же для произвольного пути (используется в тестах).
pub fn save_sessions_at(path: &Path, sessions: &[SessionProfile]) -> Result<(), String> {
    let file = sessions_file_for_save(sessions);
    let text = toml::to_string_pretty(&file)
        .map_err(|e| format!("Не удалось сериализовать сессии: {e}"))?;

    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
    {
        let _ = fs::create_dir_all(parent);
    }
    let tmp = path.with_extension("toml.tmp");
    write_private(&tmp, &text)
        .and_then(|_| fs::rename(&tmp, path))
        .map_err(|e| format!("Не удалось записать {}: {e}", path.display()))?;
    Ok(())
}

/// Записывает файл с правами `0600`: в нём могут быть пароли.
fn write_private(path: &Path, text: &str) -> std::io::Result<()> {
    use std::io::Write;
    use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};

    let mut file = fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .open(path)?;
    // `create(true)` не меняет права уже существующего файла.
    file.set_permissions(fs::Permissions::from_mode(0o600))?;
    file.write_all(text.as_bytes())?;
    file.sync_all()?;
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
    keyring_entry(profile_id)?
        .set_password(password)
        .map_err(|e| e.to_string())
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
    /// Свёрнутые группы в списке сессий (пустая строка — «Без группы»).
    pub collapsed_groups: Vec<String>,
    /// Открывать окно журнала при подключении.
    pub show_log: bool,
    /// Закрывать окно в область уведомлений вместо выхода.
    pub close_to_tray: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            freerdp_binary: String::new(),
            hide_cmdline: true,
            confirm_quit_active: true,
            collapsed_groups: Vec::new(),
            show_log: true,
            close_to_tray: true,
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
    write_private(&settings_path(), &text)
        .map_err(|e| format!("Не удалось записать настройки: {e}"))?;
    Ok(())
}

// ---------------------------------------------------------------------------
// Поиск FreeRDP
// ---------------------------------------------------------------------------

/// Проверяет, что путь — исполняемый файл.
fn is_executable(path: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    match fs::metadata(path) {
        Ok(meta) => meta.is_file() && meta.permissions().mode() & 0o111 != 0,
        Err(_) => false,
    }
}

/// Ищет исполняемый файл в PATH.
fn which(name: &str) -> Option<PathBuf> {
    let path = std::env::var_os("PATH")?;
    for dir in std::env::split_paths(&path) {
        if dir.as_os_str().is_empty() {
            continue;
        }
        let candidate = dir.join(name);
        if is_executable(&candidate) {
            return Some(candidate);
        }
    }
    None
}

/// Определяет путь к клиенту FreeRDP: настройка пользователя или PATH.
pub fn resolve_freerdp(settings: &Settings) -> Option<PathBuf> {
    if !settings.freerdp_binary.trim().is_empty() {
        let p = PathBuf::from(settings.freerdp_binary.trim());
        if is_executable(&p) {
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
// Возможности клиента
// ---------------------------------------------------------------------------

/// Поддерживает ли клиент кодеки H.264 (`/gfx:AVC420`, `/gfx:AVC444`).
///
/// FreeRDP, собранный без H.264, отвергает такое значение вместе со всей
/// командной строкой, поэтому перед подключением стоит проверить поддержку.
/// Результат (`None` — проверить не удалось) кэшируется для каждого клиента.
pub fn client_supports_gfx_avc(binary: &Path) -> Option<bool> {
    static CACHE: OnceLock<Mutex<std::collections::HashMap<PathBuf, Option<bool>>>> =
        OnceLock::new();
    let cache = CACHE.get_or_init(|| Mutex::new(std::collections::HashMap::new()));
    if let Ok(map) = cache.lock()
        && let Some(known) = map.get(binary)
    {
        return *known;
    }
    let result = probe_gfx_avc(binary);
    if let Ok(mut map) = cache.lock() {
        map.insert(binary.to_path_buf(), result);
    }
    result
}

fn read_all<R: Read + Send + 'static>(mut reader: R) -> std::thread::JoinHandle<String> {
    std::thread::spawn(move || {
        let mut buf = String::new();
        let _ = reader.read_to_string(&mut buf);
        buf
    })
}

/// Запускает клиент с `/gfx:AVC444` и смотрит, дошло ли дело до подключения.
///
/// Адрес заведомо недоступен (`127.0.0.1:1`) — если разбор опций прошёл,
/// клиент быстро завершится с ошибкой соединения. `None` — проверить
/// не удалось (клиент не запустился или не ответил за отведённое время).
fn probe_gfx_avc(binary: &Path) -> Option<bool> {
    let mut child = Command::new(binary)
        .args([
            "/gfx:AVC444",
            "/v:127.0.0.1",
            "/port:1",
            "/timeout:1",
            "/cert:ignore",
            "/log-level:ERROR",
        ])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .ok()?;

    let stdout = child.stdout.take().map(read_all);
    let stderr = child.stderr.take().map(read_all);

    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        match child.try_wait() {
            Ok(Some(_)) => break,
            Ok(None) => {}
            Err(_) => {
                let _ = child.kill();
                return None;
            }
        }
        if Instant::now() > deadline {
            let _ = child.kill();
            let _ = child.wait();
            return None;
        }
        std::thread::sleep(Duration::from_millis(50));
    }

    let mut output = String::new();
    if let Some(handle) = stdout {
        output.push_str(&handle.join().unwrap_or_default());
    }
    if let Some(handle) = stderr {
        output.push_str(&handle.join().unwrap_or_default());
    }
    Some(!output.contains("parsing failed"))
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
    // ---- Проверки прав, резервных копий и поиска клиента -------------------

    fn tmp_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("rustdp-test-{tag}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn saved_file_is_private() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tmp_dir("perms");
        let path = dir.join("sessions.toml");
        save_sessions_at(&path, &[SessionProfile::new("x")]).unwrap();
        let mode = fs::metadata(&path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600, "права {mode:o}");

        // Перезапись уже существующего файла тоже сужает права.
        fs::set_permissions(&path, fs::Permissions::from_mode(0o644)).unwrap();
        save_sessions_at(&path, &[SessionProfile::new("y")]).unwrap();
        let mode = fs::metadata(&path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600, "права после перезаписи {mode:o}");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn corrupt_file_keeps_backup_and_fails() {
        let dir = tmp_dir("corrupt");
        let path = dir.join("sessions.toml");
        fs::write(&path, "это не toml").unwrap();

        let err = load_sessions_at(&path).unwrap_err();
        assert!(err.contains("bak"), "{err}");
        assert!(path.exists(), "исходный файл должен остаться на месте");
        let backup = dir.join("sessions.toml.bak");
        assert_eq!(fs::read_to_string(&backup).unwrap(), "это не toml");

        save_sessions_at(&path, &[SessionProfile::new("ok")]).unwrap();
        assert_eq!(load_sessions_at(&path).unwrap().len(), 1);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn nested_options_roundtrip_through_file() {
        use crate::model::{DriveShare, GfxCodec, RemoteAppOpts};

        let dir = tmp_dir("nested");
        let path = dir.join("sessions.toml");

        let mut p = SessionProfile::new("nested");
        p.host = "rdp.example.com".into();
        p.group = Some("Рабочие".into());
        p.performance.gfx = true;
        p.performance.gfx_codec = Some(GfxCodec::Avc444);
        p.devices.drives = vec![DriveShare {
            name: "home".into(),
            path: "/home/user".into(),
        }];
        p.remote_app = RemoteAppOpts {
            enabled: true,
            program: Some("||notepad".into()),
            ..Default::default()
        };

        save_sessions_at(&path, std::slice::from_ref(&p)).unwrap();
        let text = fs::read_to_string(&path).unwrap();
        // Вложенные таблицы должны быть записаны как [sessions.<имя>],
        // иначе они молча потеряются при чтении.
        assert!(text.contains("[sessions.performance]"), "{text}");
        assert!(text.contains("[sessions.devices]"), "{text}");

        let loaded = load_sessions_at(&path).unwrap();
        assert_eq!(loaded.len(), 1);
        assert_eq!(loaded[0].performance.gfx_codec, Some(GfxCodec::Avc444));
        assert_eq!(loaded[0].devices.drives[0].path, "/home/user");
        assert_eq!(loaded[0].group.as_deref(), Some("Рабочие"));
        assert!(loaded[0].has_group());
        assert_eq!(loaded[0].remote_app.program.as_deref(), Some("||notepad"));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn settings_roundtrip_with_groups_and_log_flag() {
        let dir = tmp_dir("settings");
        let path = dir.join("settings.toml");
        // save_settings пишет по фиксированному пути, поэтому проверяем
        // сериализацию и разбор напрямую.
        let settings = Settings {
            hide_cmdline: false,
            show_log: false,
            collapsed_groups: vec!["Рабочие".into(), String::new()],
            ..Default::default()
        };
        let text = toml::to_string_pretty(&settings).unwrap();
        let parsed: Settings = toml::from_str(&text).unwrap();
        assert!(!parsed.show_log);
        assert!(!parsed.hide_cmdline);
        assert_eq!(
            parsed.collapsed_groups,
            vec!["Рабочие".to_string(), String::new()]
        );

        // Старый файл без новых полей читается с разумными значениями по умолчанию.
        let old: Settings = toml::from_str("freerdp_binary = \"\"").unwrap();
        assert!(old.show_log, "журнал включён по умолчанию");
        assert!(old.collapsed_groups.is_empty());
        let _ = fs::remove_dir_all(&dir);
        let _ = path;
    }

    #[test]
    fn missing_file_is_empty() {
        let dir = tmp_dir("missing");
        assert!(load_sessions_at(&dir.join("nope.toml")).unwrap().is_empty());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn non_executable_binary_is_rejected() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tmp_dir("exec");
        let fake = dir.join("xfreerdp3");
        fs::write(&fake, b"#!/bin/sh\n").unwrap();
        let settings = Settings {
            freerdp_binary: fake.display().to_string(),
            ..Default::default()
        };
        assert!(resolve_freerdp(&settings).is_none(), "не-исполняемый файл");
        fs::set_permissions(&fake, fs::Permissions::from_mode(0o755)).unwrap();
        assert_eq!(resolve_freerdp(&settings), Some(fake));
        let _ = fs::remove_dir_all(&dir);
    }
}
