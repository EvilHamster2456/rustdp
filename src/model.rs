//! Модель профиля сессии RustDP.
//!
//! Поля покрывают опции xfreerdp3 (FreeRDP 3.x). Правила:
//! * `Option<bool>` — трёхпозиционный переключатель:
//!   `None` — не передавать флаг (значение FreeRDP по умолчанию),
//!   `Some(true)` — `+флаг`, `Some(false)` — `-флаг`.
//! * `bool` — флаги, которые включаются только через `+флаг`.
//! * `Option<T>` — значение не передаётся, если `None`.
//! * `extra_args` — произвольные аргументы, добавляемые как есть:
//!   таким образом доступен ВЕС функционал FreeRDP, включая опции,
//!   для которых нет отдельных элементов UI.

use serde::{Deserialize, Serialize};

// ---------------------------------------------------------------------------
// Перечисления
// ---------------------------------------------------------------------------

/// Способ хранения пароля.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum PasswordStorage {
    /// Не сохранять пароль (запрашивается при подключении).
    #[default]
    DoNotSave,
    /// Системное хранилище ключей (Secret Service / ключница ОС).
    SystemKeyring,
    /// В файле сессий в открытом виде (небезопасно).
    ConfigFile,
}

/// Режим определения размера экрана удалённого стола.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum SizeMode {
    /// По умолчанию FreeRDP (1024x768).
    #[default]
    Default,
    /// `+dynamic-resolution` — разрешение меняется при изменении окна.
    DynamicResolution,
    /// `+smart-sizing` — удалённый стол масштабируется под размер окна.
    SmartSizing,
    /// `/w:` + `/h:` — фиксированный размер.
    Fixed,
    /// `/size:NN%` — процент от размера экрана.
    Percent,
}

/// Программный рендеринг GDI (`/gdi:`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum GdiMode {
    Sw,
    Hw,
}

/// Тип сетевого подключения (`/network:`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum NetworkType {
    Invalid,
    Modem,
    Broadband,
    BroadbandLow,
    BroadbandHigh,
    Wan,
    Lan,
    Auto,
}

/// Кодек графики RDP8 (`/gfx:`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum GfxCodec {
    Progressive,
    Rfx,
    Avc420,
    Avc444,
}

/// Протокол безопасности (`/sec:`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SecurityProtocol {
    /// Согласование (по умолчанию).
    Negotiate,
    Rdp,
    Tls,
    Nla,
    Ext,
    Aad,
}

/// Политика доверия сертификату сервера (`/cert:`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum CertPolicy {
    /// Стандартное поведение (интерактивный запрос).
    #[default]
    Default,
    /// TOFU — принять при первом подключении, отвергать при изменении.
    Tofu,
    /// Игнорировать все проверки (небезопасно).
    Ignore,
    /// Отвергать автоматически.
    Deny,
    /// Сверять с указанным именем.
    Name,
}

/// Версия TLS, форсируемая при подключении (`/tls:enforce:`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum TlsEnforce {
    Ssl3,
    V1_0,
    V1_1,
    V1_2,
    V1_3,
}

/// Предпочтение версии IP (`/ipv4`, `/ipv6`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "kebab-case")]
pub enum IpPreference {
    #[default]
    Default,
    Ipv4,
    Ipv4Force,
    Ipv6,
    Ipv6Force,
}

/// Направление буфера обмена и файлов (`/clipboard:direction-to:`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Direction {
    All,
    Local,
    Remote,
    Off,
}

/// Режим звука (`/audio-mode:`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum AudioMode {
    /// Не воспроизводить звук.
    None,
    /// Звук на клиенте (перенаправление).
    Redirect,
    /// Звук на сервере.
    Server,
}

// ---------------------------------------------------------------------------
// Подструктуры опций
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct DisplayOpts {
    /// Полноэкранный режим (`+f`).
    pub fullscreen: bool,
    /// Оформление окна клиента; `Some(false)` → `-decorations`.
    pub decorations: Option<bool>,
    /// Заголовок окна (`/t:`).
    pub title: Option<String>,
    pub size_mode: SizeMode,
    pub width: Option<u32>,
    pub height: Option<u32>,
    /// Процент от экрана для `SizeMode::Percent`.
    pub percent: Option<u32>,
    /// Несколько мониторов (`/multimon[:force]`).
    pub multimon: bool,
    pub multimon_force: bool,
    /// Растянуть на все мониторы (`+span`).
    pub span: bool,
    /// Список мониторов (`/monitors:0,1`).
    pub monitors: Option<String>,
    /// Использовать рабочую область (`+workarea`).
    pub workarea: bool,
    /// Ориентация экрана в градусах (`/orientation:`).
    pub orientation: Option<u16>,
    /// Глубина цвета (`/bpp:`).
    pub bpp: Option<u32>,
    /// Масштаб (`/scale:100|140|180`).
    pub scale: Option<u32>,
    /// Рендеринг GDI (`/gdi:sw|hw`).
    pub gdi: Option<GdiMode>,
    /// Захват клавиатуры; `Some(false)` → `-grab-keyboard`.
    pub grab_keyboard: Option<bool>,
    /// Переключение полного экрана по Ctrl+Alt+Enter; `Some(false)` → `-toggle-fullscreen`.
    pub toggle_fullscreen: Option<bool>,
    /// Позиция окна (`/window-position:XxY`).
    pub window_position: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct PerformanceOpts {
    /// Обои; `Some(false)` → `-wallpaper`.
    pub wallpaper: Option<bool>,
    /// Сглаживание шрифтов; `Some(false)` → `-fonts`.
    pub fonts: Option<bool>,
    /// Темы; `Some(false)` → `-themes`.
    pub themes: Option<bool>,
    /// Композиция рабочего стола (`+aero`).
    pub aero: bool,
    /// Полное перетаскивание окон (`+window-drag`).
    pub window_drag: bool,
    /// Анимация меню (`+menu-anims`).
    pub menu_anims: bool,
    /// Сжатие; `Some(false)` → `-compression`.
    pub compression: Option<bool>,
    pub compression_level: Option<u8>,
    /// Тип соединения (`/network:`).
    pub network: Option<NetworkType>,
    /// RemoteFX (`+rfx`).
    pub rfx: bool,
    pub rfx_mode: Option<String>,
    /// NSCodec (`+nsc`).
    pub nsc: bool,
    /// JPEG (`+jpeg`).
    pub jpeg: bool,
    pub jpeg_quality: Option<u8>,
    /// Видеоканал (`+video`).
    pub video: bool,
    /// Графический конвейер RDP8 (`/gfx:`).
    pub gfx: bool,
    pub gfx_codec: Option<GfxCodec>,
    pub gfx_thin_client: Option<bool>,
    /// Количество подтверждений кадров (`/frame-ack:`).
    pub frame_ack: Option<u32>,
    /// Асинхронные обновления (`+async-update`).
    pub async_update: bool,
    /// Асинхронные каналы (`+async-channels`).
    pub async_channels: bool,
    /// Не проверять объявленные RDP-ордера (`+relax-order-checks`).
    pub relax_order_checks: bool,
    /// Подавление вывода при свёрнутом окне; `Some(false)` → `-suppress-output`.
    pub suppress_output: Option<bool>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct InputOpts {
    /// Раскладка клавиатуры (`/kbd:layout:`).
    pub kbd_layout: Option<String>,
    /// Язык клавиатуры (`/kbd:lang:`).
    pub kbd_lang: Option<String>,
    /// Функциональная клавиша (`/kbd:fn-key:`).
    pub kbd_fn_key: Option<u32>,
    /// Тип клавиатуры (`/kbd:type:`).
    pub kbd_type: Option<u32>,
    /// Подтип клавиатуры (`/kbd:subtype:`).
    pub kbd_subtype: Option<u32>,
    /// Unicode-ввод (`/kbd:unicode:`).
    pub kbd_unicode: Option<bool>,
    /// Относительные движения мыши (`/mouse:relative:`).
    pub mouse_relative: Option<bool>,
    /// Захват мыши (`/mouse:grab:`).
    pub mouse_grab: Option<bool>,
    /// События движения мыши; `Some(false)` → `-mouse-motion`.
    pub mouse_motion: Option<bool>,
    /// Мультисенсорный ввод (`+multitouch`).
    pub multitouch: bool,
    /// Обрабатывать жесты локально (`+gestures`).
    pub gestures: bool,
    /// Передавать физические кнопки указателя (`+unmap-buttons`).
    pub unmap_buttons: bool,
    /// Не давать сессии заблокироваться (`/prevent-session-lock:`), секунды.
    pub prevent_session_lock: Option<u32>,
    /// Часовой пояс Windows (`/timezone:`).
    pub timezone: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct SoundOpts {
    /// Бэкенд (sys).
    pub sys: Option<String>,
    /// Устройство (dev).
    pub dev: Option<String>,
    /// Задержка (latency), мс.
    pub latency: Option<u32>,
    /// Качество (quality).
    pub quality: Option<u32>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct MicOpts {
    pub sys: Option<String>,
    pub dev: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct DriveShare {
    /// Имя общего ресурса.
    pub name: String,
    /// Локальный путь.
    pub path: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct SerialOpts {
    pub name: Option<String>,
    pub path: Option<String>,
    pub driver: Option<String>,
    pub permissive: bool,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct ParallelOpts {
    pub name: Option<String>,
    pub path: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct UsbOpts {
    /// `auto` — перенаправлять все подключённые устройства.
    pub auto_redirect: bool,
    /// Список `id:vid:pid#...`.
    pub ids: Option<String>,
    /// Список `addr:bus:addr#...`.
    pub addrs: Option<String>,
    /// Отладочный вывод.
    pub debug: bool,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct DeviceOpts {
    /// Буфер обмена; `Some(false)` → `-clipboard`.
    pub clipboard: Option<bool>,
    /// Направление буфера обмена (`/clipboard:direction-to:`).
    pub clipboard_direction: Option<Direction>,
    /// Передача файлов через буфер обмена (`/clipboard:files-to:`).
    pub clipboard_files: Option<Direction>,
    /// Режим звука (`/audio-mode:`).
    pub audio_mode: Option<AudioMode>,
    /// Перенаправление аудиовыхода (`/sound:`).
    pub sound: bool,
    pub sound_opts: SoundOpts,
    /// Перенаправление микрофона (`/microphone:`).
    pub microphone: bool,
    pub mic_opts: MicOpts,
    /// Перенаправляемые каталоги (`/drive:name,path`).
    pub drives: Vec<DriveShare>,
    /// Все точки монтирования как общие ресурсы (`+drives`).
    pub all_drives: bool,
    /// Домашний каталог как общий ресурс (`+home-drive`).
    pub home_drive: bool,
    /// Перенаправление принтера (`/printer:`).
    pub printer: bool,
    pub printer_name: Option<String>,
    pub printer_driver: Option<String>,
    pub printer_default: bool,
    /// Последовательный порт (`/serial:`).
    pub serial: Option<SerialOpts>,
    /// Параллельный порт (`/parallel:`).
    pub parallel: Option<ParallelOpts>,
    /// Смарт-карты (`/smartcard:`), фильтр по имени устройства.
    pub smartcard: Option<String>,
    /// Смарт-карты перенаправляются (флаг без фильтра).
    pub smartcard_enabled: bool,
    /// USB (`/usb:`).
    pub usb: Option<UsbOpts>,
    /// Канал SSH-агента (`+ssh-agent`).
    pub ssh_agent: bool,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct GatewayOpts {
    pub host: String,
    pub port: Option<u16>,
    pub username: Option<String>,
    pub domain: Option<String>,
    pub password: Option<String>,
    /// `direct|detect`.
    pub usage_method: Option<String>,
    /// `rpc|http|auto`.
    pub gw_type: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct NetworkOpts {
    /// Протокол безопасности (`/sec:`).
    pub security_protocol: Option<SecurityProtocol>,
    /// Шлюз RD (`/gateway:`).
    pub gateway: Option<GatewayOpts>,
    /// Прокси (`/proxy:`, полный URL).
    pub proxy: Option<String>,
    /// Политика сертификата (`/cert:`).
    pub cert_policy: CertPolicy,
    /// Имя для сверки сертификата (`/cert:name:`).
    pub cert_name: Option<String>,
    /// Отпечаток сертификата (`/cert:fingerprint:`).
    pub cert_fingerprint: Option<String>,
    /// Уровень безопасности TLS (`/tls:seclevel:`).
    pub tls_seclevel: Option<u8>,
    /// Форсировать версию TLS (`/tls:enforce:`).
    pub tls_enforce: Option<TlsEnforce>,
    /// Таймаут подключения, мс (`/timeout:`).
    pub timeout: Option<u64>,
    /// Автопереподключение (`+auto-reconnect`).
    pub auto_reconnect: bool,
    pub auto_reconnect_max_retries: Option<u32>,
    /// Режим ограниченного администратора (`+restricted-admin`).
    pub restricted_admin: bool,
    /// Pass-the-hash (`/pth:`).
    pub pth: Option<String>,
    pub ip_preference: IpPreference,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct RemoteAppOpts {
    /// RemoteApp (`/app:`).
    pub enabled: bool,
    /// Программа: путь или псевдоним.
    pub program: Option<String>,
    pub cmd: Option<String>,
    pub file: Option<String>,
    pub guid: Option<String>,
    pub icon: Option<String>,
    pub name: Option<String>,
    pub workdir: Option<String>,
    pub hidef: Option<bool>,
    /// Альтернативная оболочка (`/shell:`).
    pub shell: Option<String>,
    /// Рабочий каталог оболочки (`/shell-dir:`).
    pub shell_dir: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct MiscOpts {
    /// Консольная (административная) сессия (`+admin`).
    pub admin_session: bool,
    /// Имя узла клиента (`/client-hostname:`).
    pub client_hostname: Option<String>,
    /// Номер сборки клиента (`/client-build-number:`).
    pub client_build: Option<u32>,
    /// Информация балансировщика (`/load-balance-info:`).
    pub load_balance_info: Option<String>,
    /// Уровень журнала FreeRDP (`/log-level:`).
    pub log_level: Option<String>,
}

// ---------------------------------------------------------------------------
// Профиль сессии
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct SessionProfile {
    /// Уникальный идентификатор (UUID).
    pub id: String,
    /// Отображаемое имя.
    pub name: String,
    /// Группа в списке сессий (необязательно).
    pub group: Option<String>,
    /// Не открывать окно журнала для этой сессии.
    pub hide_log: bool,
    /// Адрес сервера (хост|IP|URL).
    pub host: String,
    /// Порт (если не указан в `host`).
    pub port: Option<u16>,
    pub username: Option<String>,
    pub domain: Option<String>,
    pub password_storage: PasswordStorage,
    /// Пароль. Сохраняется в файл сессий только при
    /// `PasswordStorage::ConfigFile`; в остальных случаях — только в памяти.
    pub password: Option<String>,
    pub display: DisplayOpts,
    pub performance: PerformanceOpts,
    pub input: InputOpts,
    pub devices: DeviceOpts,
    pub network: NetworkOpts,
    pub remote_app: RemoteAppOpts,
    pub misc: MiscOpts,
    /// Произвольные аргументы xfreerdp, добавляемые к команде как есть.
    pub extra_args: Vec<String>,
}

impl Default for SessionProfile {
    fn default() -> Self {
        Self {
            id: uuid::Uuid::new_v4().to_string(),
            name: String::new(),
            group: None,
            hide_log: false,
            host: String::new(),
            port: None,
            username: None,
            domain: None,
            password_storage: PasswordStorage::DoNotSave,
            password: None,
            display: DisplayOpts::default(),
            performance: PerformanceOpts::default(),
            input: InputOpts::default(),
            devices: DeviceOpts::default(),
            network: NetworkOpts::default(),
            remote_app: RemoteAppOpts::default(),
            misc: MiscOpts::default(),
            extra_args: Vec::new(),
        }
    }
}

impl SessionProfile {
    /// Новый профиль с разумными значениями по умолчанию.
    pub fn new(name: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            display: DisplayOpts {
                size_mode: SizeMode::DynamicResolution,
                ..Default::default()
            },
            network: NetworkOpts {
                // TOFU — как в SSH: принять сертификат при первом подключении.
                cert_policy: CertPolicy::Tofu,
                auto_reconnect: true,
                ..Default::default()
            },
            ..Default::default()
        }
    }

    /// Задана ли у сессии непустая группа.
    pub fn has_group(&self) -> bool {
        self.group
            .as_deref()
            .map(str::trim)
            .is_some_and(|group| !group.is_empty())
    }

    /// Краткая подпись для списка: «host • user@domain».
    pub fn subtitle(&self) -> String {
        let mut parts = vec![self.host.clone()];
        if let Some(port) = self.port
            && !(self.host.contains(':') && !self.host.starts_with('['))
        {
            parts[0].push_str(&format!(":{port}"));
        }
        if let Some(user) = &self.username {
            match &self.domain {
                Some(dom) if !dom.is_empty() => parts.push(format!("{dom}\\{user}")),
                _ => parts.push(user.clone()),
            }
        }
        parts.join("  •  ")
    }
}
