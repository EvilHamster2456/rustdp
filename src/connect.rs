//! Запуск подключения (процесс xfreerdp) и окно журнала.

use std::io::{BufRead, BufReader};
use std::process::{Child, Command, Stdio};
use std::rc::Rc;
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

use gtk::glib;
use gtk::prelude::*;

use crate::args::{build_args, build_args_masked};
use crate::model::SessionProfile;
use crate::store::{Settings, resolve_freerdp};
use crate::widgets;

/// Запущенное подключение (процесс + окно журнала).
pub struct SpawnedConnection {
    pub id: String,
    pub profile_id: String,
    pub child: Arc<Mutex<Option<Child>>>,
    pub window: gtk::Window,
}

impl SpawnedConnection {
    pub fn is_running(&self) -> bool {
        self.child.lock().map(|g| g.is_some()).unwrap_or(false)
    }

    /// Мягко останавливает подключение: SIGTERM, при необходимости SIGKILL.
    pub fn stop(&self) {
        request_stop(&self.child);
    }
}

/// События, передаваемые из потоков чтения вывода в GUI.
enum ConnEvent {
    Out(String),
    Err(String),
    Exited {
        code: Option<i32>,
        signal: Option<i32>,
    },
}

/// Текст завершения с ошибкой: код возврата процесса.
///
/// Код возврата `xfreerdp` не совпадает с кодом ошибки FreeRDP
/// (`ERRCONNECT_CONNECT_FAILED` — это `0x00020006`, а процесс при отказе
/// соединения возвращает, например, `141`), поэтому расшифровку берём из
/// журнала: см. [`diagnose_log`].
fn exit_text(code: i32) -> String {
    let hex = format!("0x{code:X}");
    format!("Завершено с ошибкой (код {code}, {hex})")
}

/// Расшифровка кода ошибки `ERRCONNECT_*`.
///
/// Значения FreeRDP 3.x — `0x0002_00NN` (проверено на 3.32.0:
/// `ERRCONNECT_DNS_NAME_NOT_FOUND` = `0x00020005`,
/// `ERRCONNECT_CONNECT_FAILED` = `0x00020006`,
/// `ERRCONNECT_CONNECT_CANCELLED` = `0x0002000B`).
///
/// Коды `ERRINFO_*` из Error Info PDU сюда не входят: у них та же
/// младшая часть, и в общем пространстве значений они бы перекрывались.
/// Для них используем символические имена из журнала ([`symbol_desc`]).
fn disconnect_reason(code: i32) -> Option<&'static str> {
    const BASE: i32 = 0x0002_0000;
    let map: &[(i32, &str)] = &[
        (0x01, "сбой до начала подключения"),
        (0x02, "неопределённая ошибка подключения"),
        (0x03, "сбой после установления подключения"),
        (0x04, "ошибка разрешения DNS"),
        (0x05, "DNS-имя не найдено"),
        (0x06, "не удалось установить подключение"),
        (0x07, "ошибка инициализации MCS"),
        (0x08, "сбой установления TLS-соединения"),
        (0x09, "ошибка аутентификации (проверьте логин и пароль)"),
        (0x0A, "недостаточно привилегий"),
        (0x0B, "подключение отменено"),
        (0x0C, "сбой согласования безопасности"),
        (0x0D, "сбой транспортного соединения"),
        (0x0E, "срок действия пароля истёк"),
        (0x0F, "срок действия пароля, скорее всего, истёк"),
        (0x10, "сертификат клиента отозван"),
        (0x11, "KDC (контроллер домена) недоступен"),
        (0x12, "учётная запись отключена"),
        (0x13, "требуется смена пароля"),
        (0x14, "ошибка входа в систему"),
        (0x15, "неверный пароль"),
        (0x16, "в доступе отказано"),
        (0x17, "ограничение учётной записи"),
        (0x18, "учётная запись заблокирована"),
        (0x19, "срок действия учётной записи истёк"),
        (0x1A, "тип входа не разрешён"),
        (0x1B, "отсутствуют или не указаны учётные данные"),
        (0x1C, "таймаут активации"),
        (0x1D, "цель загружается (ожидается повторная попытка)"),
        (0x1E, "сервер требует гибридную аутентификацию"),
    ];
    map.iter()
        .find(|(low, _)| BASE | low == code)
        .map(|(_, desc)| *desc)
}

/// Разобранная из журнала диагностика ошибки подключения.
#[derive(Default)]
struct LogDiagnosis {
    /// Символическое имя кода (`ERRCONNECT_*` / `ERRINFO_*`).
    symbol: Option<String>,
    /// Числовой код FreeRDP из журнала (`0x0002…`).
    code: Option<String>,
    /// Расшифровка кода (из символа или из числа) — без повторов.
    description: Option<String>,
    /// Причина из строки `failed with error: …`.
    cause: Option<String>,
    /// Опция, которую не принял разбор командной строки, и её значение.
    parse_failure: Option<(String, String)>,
    /// Клиент не понял саму опцию (`Unexpected keyword`).
    unknown_option: Option<String>,
    /// Клиент напечатал подсказку по использованию — командная строка отклонена.
    usage_banner: bool,
}

impl LogDiagnosis {
    /// Текст для пользователя (или `None`, если в журнале ничего не нашли).
    fn render(&self) -> Option<String> {
        if let Some((option, value)) = &self.parse_failure {
            let mut text = format!(
                "FreeRDP отклонил параметр командной строки: {option} = «{value}» — \
                 подключение не выполнено, проверьте это значение"
            );
            if let Some(cause) = &self.cause {
                text.push_str(&format!(" ({cause})"));
            }
            return Some(text);
        }

        if let Some(unknown) = &self.unknown_option {
            return Some(format!(
                "FreeRDP не принял командную строку: {unknown} — проверьте \
                 дополнительные аргументы"
            ));
        }
        if self.usage_banner {
            return Some(
                "FreeRDP отклонил параметры командной строки — проверьте значения \
                 опций и дополнительные аргументы"
                    .to_string(),
            );
        }

        let mut text = match (&self.symbol, &self.code) {
            (Some(symbol), Some(code)) => format!("{symbol} ({code})"),
            (Some(symbol), None) => symbol.clone(),
            (None, Some(code)) => code.clone(),
            (None, None) => String::new(),
        };
        if let Some(description) = &self.description {
            if !text.is_empty() {
                text.push_str(": ");
            }
            text.push_str(description);
        }
        if let Some(cause) = &self.cause {
            if !text.is_empty() {
                text.push_str("; причина: ");
            }
            text.push_str(cause);
        }
        (!text.is_empty()).then_some(text)
    }
}

/// Ищет в журнале последнюю ошибку FreeRDP: символическое имя, числовой код,
/// причину и сообщение разбора командной строки.
fn diagnose_log(buffer: &gtk::TextBuffer) -> LogDiagnosis {
    diagnose_text(&buffer.text(&buffer.start_iter(), &buffer.end_iter(), false))
}

/// Разбор текста журнала (отделено от `TextBuffer` для тестов).
fn diagnose_text(text: &str) -> LogDiagnosis {
    let mut out = LogDiagnosis::default();

    for line in text.lines() {
        let lower = line.to_lowercase();
        if lower.contains("unexpected keyword") {
            let position = line
                .split_once(" at index ")
                .and_then(|(_, rest)| rest.split_whitespace().next())
                .unwrap_or("");
            out.unknown_option = Some(if position.is_empty() {
                "неизвестная опция".to_string()
            } else {
                format!("неизвестная опция (позиция {position})")
            });
        }
        if lower.contains("to show full command line help") {
            out.usage_banner = true;
        }
        if let Some(i) = lower.find("command line parsing failed") {
            out.usage_banner = true;
            let tail = line[i + "command line parsing failed".len()..].trim();
            out.parse_failure = Some(parse_failure_details(tail));
        }
        if let Some(i) = lower.find("failed with error:") {
            let rest = &line[i + "failed with error:".len()..];
            // Отбрасываем числовой код в конце строки: `… failed [111]`.
            let rest = rest.split(" [").next().unwrap_or(rest).trim();
            if !rest.is_empty() {
                out.cause = Some(rest.to_string());
            }
        }
        for tok in line.split_whitespace() {
            if tok.starts_with("ERRCONNECT_") || tok.starts_with("ERRINFO_") {
                out.symbol = Some(tok.to_string());
                if let Some(desc) = symbol_desc(tok) {
                    out.description = Some(desc.to_string());
                }
            }
            // Числовой код FreeRDP: `ERRCONNECT_CONNECT_FAILED [0x00020006]`.
            if let Some(hex) = tok.strip_prefix("[0x").and_then(|t| t.strip_suffix(']'))
                && let Ok(code) = i32::from_str_radix(hex, 16)
                && let Some(desc) = disconnect_reason(code)
            {
                out.code = Some(format!("0x{code:08X}"));
                out.description.get_or_insert_with(|| desc.to_string());
            }
        }
    }
    out
}

/// Разбирает хвост сообщения парсера: `at 'kbd' value 'layout:us' [-1002]`.
fn parse_failure_details(tail: &str) -> (String, String) {
    let option = tail
        .split_once("at '")
        .and_then(|(_, rest)| rest.split_once('\''))
        .map(|(name, _)| name.to_string());
    let value = tail
        .split_once("value '")
        .and_then(|(_, rest)| rest.split_once('\''))
        .map(|(value, _)| value.to_string());
    match (option, value) {
        (Some(option), Some(value)) => (format!("/{option}"), value),
        (Some(option), None) => (format!("/{option}"), String::new()),
        _ => ("(неизвестная опция)".to_string(), tail.to_string()),
    }
}

/// Расшифровка символического кода ошибки FreeRDP (`ERRCONNECT_*` / `ERRINFO_*`).
fn symbol_desc(name: &str) -> Option<&'static str> {
    use std::collections::HashMap;
    let map: &[(&str, &str)] = &[
        // Ошибки подключения (ERRCONNECT_*).
        (
            "ERRCONNECT_PRE_CONNECT_FAILED",
            "сбой до начала подключения",
        ),
        (
            "ERRCONNECT_CONNECT_UNDEFINED",
            "неопределённая ошибка подключения",
        ),
        (
            "ERRCONNECT_POST_CONNECT_FAILED",
            "сбой после установления подключения",
        ),
        ("ERRCONNECT_DNS_ERROR", "ошибка разрешения DNS"),
        ("ERRCONNECT_DNS_NAME_NOT_FOUND", "DNS-имя не найдено"),
        (
            "ERRCONNECT_CONNECT_FAILED",
            "не удалось установить подключение",
        ),
        (
            "ERRCONNECT_MCS_CONNECT_INITIAL_ERROR",
            "ошибка инициализации MCS",
        ),
        (
            "ERRCONNECT_TLS_CONNECT_FAILED",
            "сбой установления TLS-соединения",
        ),
        ("ERRCONNECT_AUTHENTICATION_FAILED", "ошибка аутентификации"),
        (
            "ERRCONNECT_INSUFFICIENT_PRIVILEGES",
            "недостаточно привилегий",
        ),
        ("ERRCONNECT_CONNECT_CANCELLED", "подключение отменено"),
        (
            "ERRCONNECT_SECURITY_NEGO_CONNECT_FAILED",
            "сбой согласования безопасности",
        ),
        (
            "ERRCONNECT_CONNECT_TRANSPORT_FAILED",
            "сбой транспортного соединения",
        ),
        ("ERRCONNECT_PASSWORD_EXPIRED", "срок действия пароля истёк"),
        (
            "ERRCONNECT_PASSWORD_CERTAINLY_EXPIRED",
            "срок действия пароля, скорее всего, истёк",
        ),
        ("ERRCONNECT_CLIENT_REVOKED", "сертификат клиента отозван"),
        (
            "ERRCONNECT_KDC_UNREACHABLE",
            "KDC (контроллер домена) недоступен",
        ),
        ("ERRCONNECT_ACCOUNT_DISABLED", "учётная запись отключена"),
        ("ERRCONNECT_PASSWORD_MUST_CHANGE", "требуется смена пароля"),
        ("ERRCONNECT_LOGON_FAILURE", "ошибка входа в систему"),
        ("ERRCONNECT_WRONG_PASSWORD", "неверный пароль"),
        ("ERRCONNECT_ACCESS_DENIED", "в доступе отказано"),
        (
            "ERRCONNECT_ACCOUNT_RESTRICTION",
            "ограничение учётной записи",
        ),
        (
            "ERRCONNECT_ACCOUNT_LOCKED_OUT",
            "учётная запись заблокирована",
        ),
        (
            "ERRCONNECT_ACCOUNT_EXPIRED",
            "срок действия учётной записи истёк",
        ),
        ("ERRCONNECT_LOGON_TYPE_NOT_GRANTED", "тип входа не разрешён"),
        (
            "ERRCONNECT_NO_OR_MISSING_CREDENTIALS",
            "отсутствуют или не указаны учётные данные",
        ),
        ("ERRCONNECT_ACTIVATION_TIMEOUT", "таймаут активации"),
        (
            "ERRCONNECT_TARGET_BOOTING",
            "цель загружается (ожидается повторная попытка)",
        ),
        (
            "ERRCONNECT_HYBRID_REQUIRED_BY_SERVER",
            "сервер требует гибридную аутентификацию",
        ),
        // Коды разъединения (ERRINFO_*).
        (
            "ERRINFO_RPC_INITIATED_DISCONNECT",
            "разъединение инициировано сервером (RPC)",
        ),
        (
            "ERRINFO_RPC_INITIATED_LOGOFF",
            "выход из системы инициирован сервером (RPC)",
        ),
        ("ERRINFO_IDLE_TIMEOUT", "истёк таймаут простоя"),
        ("ERRINFO_LOGON_TIMEOUT", "истёк таймаут входа в систему"),
        (
            "ERRINFO_DISCONNECTED_BY_OTHER_CONNECTION",
            "сессия разорвана из-за другого подключения",
        ),
        ("ERRINFO_OUT_OF_MEMORY", "недостаточно памяти"),
        (
            "ERRINFO_SERVER_DENIED_CONNECTION",
            "сервер отклонил подключение",
        ),
        (
            "ERRINFO_SERVER_INSUFFICIENT_PRIVILEGES",
            "недостаточно привилегий на сервере",
        ),
        (
            "ERRINFO_SERVER_FRESH_CREDENTIALS_REQUIRED",
            "требуются повторные учётные данные",
        ),
        (
            "ERRINFO_RPC_INITIATED_DISCONNECT_BY_USER",
            "разъединение инициировано пользователем (RPC)",
        ),
        (
            "ERRINFO_LOGOFF_BY_USER",
            "выход из системы по инициативе пользователя",
        ),
        (
            "ERRINFO_CLOSE_STACK_ON_DRIVER_NOT_READY",
            "драйвер не готов, стек закрыт",
        ),
        (
            "ERRINFO_SERVER_DWM_CRASH",
            "сбой диспетчера окон рабочего стола (DWM)",
        ),
        (
            "ERRINFO_CLOSE_STACK_ON_DRIVER_FAILURE",
            "сбой драйвера, стек закрыт",
        ),
        (
            "ERRINFO_CLOSE_STACK_ON_DRIVER_IFACE_FAILURE",
            "сбой интерфейса драйвера, стек закрыт",
        ),
        ("ERRINFO_SERVER_WINLOGON_CRASH", "сбой winlogon на сервере"),
        ("ERRINFO_SERVER_CSRSS_CRASH", "сбой CSRSS на сервере"),
        (
            "ERRINFO_LICENSE_INTERNAL",
            "внутренняя ошибка лицензирования",
        ),
        (
            "ERRINFO_LICENSE_NO_LICENSE_SERVER",
            "лицензионный сервер недоступен",
        ),
        ("ERRINFO_LICENSE_NO_LICENSE", "нет лицензии"),
        (
            "ERRINFO_LICENSE_BAD_CLIENT_MSG",
            "некорректное сообщение клиента лицензированию",
        ),
        (
            "ERRINFO_LICENSE_HWID_DOESNT_MATCH_LICENSE",
            "HWID не совпадает с лицензией",
        ),
        (
            "ERRINFO_LICENSE_BAD_CLIENT_LICENSE",
            "недействительная лицензия клиента",
        ),
        (
            "ERRINFO_LICENSE_CANT_FINISH_PROTOCOL",
            "не удалось завершить протокол лицензирования",
        ),
        (
            "ERRINFO_LICENSE_CLIENT_ENDED_PROTOCOL",
            "клиент прервал протокол лицензирования",
        ),
        (
            "ERRINFO_LICENSE_BAD_CLIENT_ENCRYPTION",
            "неверное шифрование лицензии",
        ),
        (
            "ERRINFO_LICENSE_CANT_UPGRADE_LICENSE",
            "невозможно обновить лицензию",
        ),
        (
            "ERRINFO_LICENSE_NO_REMOTE_CONNECTIONS",
            "удалённые подключения не разрешены",
        ),
    ];
    static MAP: std::sync::OnceLock<HashMap<&'static str, &'static str>> =
        std::sync::OnceLock::new();
    MAP.get_or_init(|| map.iter().copied().collect())
        .get(name)
        .copied()
}

/// Сколько строк журнала держим в буфере: `TextView` не ограничивает
/// размер сам, а при `/log-level:TRACE` журнал растёт неограниченно.
const LOG_MAX_LINES: i32 = 4000;

/// Добавляет строку в журнал и подрезает слишком длинный буфер.
fn append_log(buffer: &gtk::TextBuffer, line: &str, tag: Option<&gtk::TextTag>) {
    let mut iter = buffer.end_iter();
    let text = format!("{line}\n");
    match tag {
        Some(tag) => buffer.insert_with_tags(&mut iter, &text, &[tag]),
        None => buffer.insert(&mut iter, &text),
    }
    let excess = buffer.line_count() - LOG_MAX_LINES;
    if excess > 0 {
        let mut start = buffer.start_iter();
        let mut end = buffer.start_iter();
        if end.forward_lines(excess) {
            buffer.delete(&mut start, &mut end);
        }
    }
}

/// Мягкая остановка процесса: SIGTERM, через 3 секунды — SIGKILL.
fn request_stop(child: &Arc<Mutex<Option<Child>>>) {
    let pid = child
        .lock()
        .ok()
        .and_then(|guard| guard.as_ref().map(|c| c.id() as libc::pid_t));
    let Some(pid) = pid else {
        return;
    };
    unsafe {
        libc::kill(pid, libc::SIGTERM);
    }
    let child = child.clone();
    thread::spawn(move || {
        thread::sleep(Duration::from_secs(3));
        if let Ok(mut guard) = child.lock()
            && let Some(c) = guard.as_mut()
        {
            let _ = c.kill();
        }
    });
}

/// Обратный вызов кнопки «Перезапустить»: профиль и пароль.
pub type RestartCallback = Box<dyn Fn(&SessionProfile, Option<String>) + 'static>;

/// Обратные вызовы окна подключения.
pub struct ConnectionEvents {
    /// Процесс завершился (аргумент — идентификатор подключения).
    pub on_exited: Box<dyn Fn(&str) + 'static>,
    /// Окно журнала закрыто.
    pub on_closed: Box<dyn Fn(&str) + 'static>,
    /// Нажата кнопка «Перезапустить».
    pub on_restarted: RestartCallback,
}

/// Запускает подключение и открывает окно журнала.
///
/// Окно журнала уведомляет приложение о закрытии через `on_closed(id)`.
/// Кнопка «Перезапустить» вызывает `on_restarted` с профилем и паролем.
/// `warnings` — предупреждения проверки профиля: показываются в шапке журнала.
pub fn start_connection(
    parent: &impl IsA<gtk::Window>,
    profile: &SessionProfile,
    password: Option<String>,
    settings: &Settings,
    warnings: &[String],
    show_log: bool,
    events: ConnectionEvents,
) -> Result<SpawnedConnection, String> {
    let ConnectionEvents {
        on_exited,
        on_closed,
        on_restarted,
    } = events;
    let on_exited: Rc<dyn Fn(&str)> = Rc::new(on_exited);
    let on_closed: Rc<dyn Fn(&str)> = Rc::new(on_closed);
    let binary = resolve_freerdp(settings)
        .ok_or_else(|| "Не найден клиент FreeRDP. Укажите путь к нему в настройках.".to_string())?;

    let args = build_args(profile, password.as_deref());
    // Скрытый режим: аргументы передаются через переменную окружения,
    // чтобы командная строка (в том числе пароль) не была видна в /proc.
    let can_hide = settings.hide_cmdline && args.iter().all(|a| !a.contains('\n'));

    let mut all_warnings: Vec<String> = warnings.to_vec();
    if settings.hide_cmdline && !can_hide {
        all_warnings.push(
            "аргументы переданы в командной строке процесса: пароль может быть виден \
             в списке процессов (в дополнительных аргументах есть перевод строки)"
                .to_string(),
        );
    }

    let mut cmd = Command::new(&binary);
    if can_hide {
        cmd.arg("/args-from:env:RUSTDP_ARGS")
            .env("RUSTDP_ARGS", args.join("\n"));
    } else {
        cmd.args(&args);
    }
    cmd.stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());

    let mut child = cmd
        .spawn()
        .map_err(|e| format!("Не удалось запустить {}: {e}", binary.display()))?;

    let stdout = child.stdout.take();
    let stderr = child.stderr.take();
    let child = Arc::new(Mutex::new(Some(child)));

    // --- Окно журнала --------------------------------------------------------
    let window = gtk::Window::builder()
        .title(format!("{} — подключение", profile.name))
        .transient_for(parent)
        .default_width(760)
        .default_height(440)
        .build();

    let header = gtk::HeaderBar::new();
    let status_label = gtk::Label::builder()
        .label("Запуск…")
        .css_classes(["dim-label"])
        .build();
    header.set_title_widget(Some(&status_label));

    let copy_btn = gtk::Button::builder()
        .icon_name("edit-copy-symbolic")
        .tooltip_text("Копировать журнал в буфер обмена")
        .build();
    header.pack_start(&copy_btn);

    let restart_btn = gtk::Button::builder()
        .label("Перезапустить")
        .css_classes(["suggested-action"])
        .visible(false)
        .build();
    header.pack_end(&restart_btn);

    let stop_btn = gtk::Button::builder()
        .label("Остановить")
        .css_classes(["destructive-action"])
        .build();
    header.pack_end(&stop_btn);

    window.set_titlebar(Some(&header));

    let text_view = gtk::TextView::builder()
        .editable(false)
        .cursor_visible(false)
        .monospace(true)
        .wrap_mode(gtk::WrapMode::None)
        .left_margin(8)
        .right_margin(8)
        .top_margin(8)
        .bottom_margin(8)
        .css_classes(["log-view"])
        .build();
    let buffer = text_view.buffer();
    let err_tag = buffer
        .create_tag(Some("err"), &[("foreground", &"rgb(183,28,28)")])
        .expect("тег err");
    let ok_tag = buffer
        .create_tag(Some("ok"), &[("foreground", &"rgb(46,125,50)")])
        .expect("тег ok");
    let end_mark = buffer.create_mark(None, &buffer.end_iter(), false);

    let scrolled = gtk::ScrolledWindow::builder()
        .hscrollbar_policy(gtk::PolicyType::Automatic)
        .vscrollbar_policy(gtk::PolicyType::Automatic)
        .hexpand(true)
        .vexpand(true)
        .build();
    scrolled.set_child(Some(&text_view));
    window.set_child(Some(&scrolled));

    // Шапка журнала: точная команда (с замаскированными паролями).
    let preview_args = build_args_masked(profile, password.as_deref(), true);
    let mut intro = if can_hide {
        format!("$ {} /args-from:env:RUSTDP_ARGS\n", binary.display())
    } else {
        format!("${}\n", binary.display())
    };
    if can_hide {
        intro.push_str("  (аргументы переданы через переменную окружения RUSTDP_ARGS):\n");
        for a in &preview_args {
            intro.push_str("    ");
            intro.push_str(a);
            intro.push('\n');
        }
    } else {
        intro.push_str("  (команда: ");
        intro.push_str(&binary.display().to_string());
        intro.push(' ');
        intro.push_str(&preview_args.join(" "));
        intro.push_str(")\n");
    }
    if !all_warnings.is_empty() {
        intro.push('\n');
        for warning in &all_warnings {
            intro.push_str("! ");
            intro.push_str(warning);
            intro.push('\n');
        }
    }
    intro.push('\n');
    buffer.insert(&mut buffer.iter_at_offset(0), &intro);

    // --- Канал событий в GUI --------------------------------------------------
    // std::sync::mpsc + периодический опрос из главного цикла GTK.
    let (tx, rx) = std::sync::mpsc::channel::<ConnEvent>();
    let rx = std::cell::RefCell::new(rx);
    let conn_id = uuid::Uuid::new_v4().to_string();

    if let Some(out) = stdout {
        let tx = tx.clone();
        thread::spawn(move || {
            for line in BufReader::new(out).lines() {
                match line {
                    Ok(l) => {
                        if tx.send(ConnEvent::Out(l)).is_err() {
                            break;
                        }
                    }
                    Err(_) => break,
                }
            }
        });
    }
    if let Some(err) = stderr {
        let tx = tx.clone();
        thread::spawn(move || {
            for line in BufReader::new(err).lines() {
                match line {
                    Ok(l) => {
                        if tx.send(ConnEvent::Err(l)).is_err() {
                            break;
                        }
                    }
                    Err(_) => break,
                }
            }
        });
    }
    // Поток отслеживания завершения процесса.
    {
        let tx = tx.clone();
        let child = child.clone();
        thread::spawn(move || {
            loop {
                thread::sleep(Duration::from_millis(120));
                let mut guard = match child.lock() {
                    Ok(g) => g,
                    Err(_) => break,
                };
                match guard.as_mut() {
                    None => break,
                    Some(c) => match c.try_wait() {
                        Ok(Some(status)) => {
                            *guard = None;
                            drop(guard);
                            use std::os::unix::process::ExitStatusExt;
                            let _ = tx.send(ConnEvent::Exited {
                                code: status.code(),
                                signal: status.signal(),
                            });
                            break;
                        }
                        Ok(None) => {}
                        Err(_) => {
                            *guard = None;
                            drop(guard);
                            let _ = tx.send(ConnEvent::Exited {
                                code: None,
                                signal: None,
                            });
                            break;
                        }
                    },
                }
            }
        });
    }

    // Режим без окна журнала: скрытое окно не показываем, по завершении
    // процесса сообщаем об ошибке диалогом и снимаем запись о подключении.
    let headless_finish = {
        let on_closed = Rc::clone(&on_closed);
        let window_weak = window.downgrade();
        let finish_conn_id = conn_id.clone();
        move |failure: Option<String>| {
            if let Some(text) = failure {
                let parent = window_weak.upgrade().and_then(|w| w.transient_for());
                widgets::error_dialog(parent.as_ref(), "Подключение завершилось с ошибкой", &text);
            }
            on_closed(&finish_conn_id);
            if let Some(window) = window_weak.upgrade() {
                window.destroy();
            }
        }
    };

    // --- Обработка событий в GUI ----------------------------------------------
    {
        let buffer = buffer.clone();
        let text_view = text_view.clone();
        let status_label = status_label.clone();
        let stop_btn = stop_btn.clone();
        let restart_btn = restart_btn.clone();
        let window = window.clone();
        let on_exited = on_exited;
        let conn_id = conn_id.clone();
        glib::timeout_add_local(Duration::from_millis(120), move || {
            loop {
                let ev = rx.borrow_mut().try_recv();
                match ev {
                    Ok(event) => {
                        match event {
                            ConnEvent::Out(line) => {
                                if line.to_lowercase().contains("connected to") {
                                    status_label.set_text("Подключено");
                                    append_log(&buffer, &line, Some(&ok_tag));
                                } else {
                                    append_log(&buffer, &line, None);
                                }
                            }
                            ConnEvent::Err(line) => {
                                append_log(&buffer, &line, Some(&err_tag));
                            }
                            ConnEvent::Exited { code, signal } => {
                                let text = match (code, signal) {
                                    (Some(0), _) => "Сеанс завершён (код 0)".to_string(),
                                    (Some(c), _) => {
                                        // Код возврата процесса не совпадает с кодом
                                        // ошибки FreeRDP, поэтому расшифровку берём из журнала.
                                        let mut t = exit_text(c);
                                        if let Some(detail) = diagnose_log(&buffer).render() {
                                            t.push_str(" — ");
                                            t.push_str(&detail);
                                        }
                                        t
                                    }
                                    (None, Some(s)) if s == libc::SIGTERM => {
                                        "Остановлено".to_string()
                                    }
                                    (None, Some(s)) => format!("Завершено по сигналу {s}"),
                                    (None, None) => "Завершено".to_string(),
                                };
                                if show_log {
                                    append_log(&buffer, &format!("\n== {text} =="), Some(&ok_tag));
                                    status_label.set_text(&text);
                                    stop_btn.set_visible(false);
                                    restart_btn.set_visible(true);
                                    // Журнал мог быть спрятан («Оставить в
                                    // фоне»). При ошибке показываем его
                                    // снова, при штатном завершении — убираем
                                    // скрытое окно и запись о подключении.
                                    if !window.is_visible() {
                                        let failed = !matches!(
                                            (code, signal),
                                            (Some(0), _) | (None, Some(libc::SIGTERM))
                                        );
                                        if failed {
                                            window.present();
                                        } else {
                                            window.destroy();
                                        }
                                    }
                                } else {
                                    // Остановку по нашему SIGTERM ошибкой не считаем.
                                    let failure = match (code, signal) {
                                        (Some(0), _) => None,
                                        (None, Some(s)) if s == libc::SIGTERM => None,
                                        _ => Some(text.clone()),
                                    };
                                    headless_finish(failure);
                                }
                                on_exited(&conn_id);
                            }
                        }
                        text_view.scroll_mark_onscreen(&end_mark);
                    }
                    Err(std::sync::mpsc::TryRecvError::Empty) => break,
                    Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                        // Все потоки чтения и слежения завершились: очередь
                        // пуста, события больше не придут — источник таймера
                        // больше не нужен.
                        return glib::ControlFlow::Break;
                    }
                }
            }
            glib::ControlFlow::Continue
        });
    }

    // --- Кнопки ----------------------------------------------------------------
    {
        let tv = text_view.clone();
        copy_btn.connect_clicked(move |_| {
            let buf = tv.buffer();
            let text = buf.text(&buf.start_iter(), &buf.end_iter(), false);
            if let Some(display) = gtk::gdk::Display::default() {
                display.clipboard().set_text(&text);
            }
        });
    }
    {
        let child = child.clone();
        stop_btn.connect_clicked(move |_| request_stop(&child));
    }
    {
        let profile = profile.clone();
        let password = password.clone();
        // Слабая ссылка: замыкание живёт на кнопке внутри самого окна,
        // сильная ссылка не дала бы освободить окно после закрытия.
        let window_weak = window.downgrade();
        restart_btn.connect_clicked(move |_| {
            if let Some(window) = window_weak.upgrade() {
                window.destroy();
            }
            on_restarted(&profile, password.clone());
        });
    }

    // --- Закрытие окна -----------------------------------------------------------
    {
        let child = child.clone();
        let window = window.clone();
        window.connect_close_request(move |win| {
            let running = child.lock().map(|g| g.is_some()).unwrap_or(false);
            if !running {
                return glib::Propagation::Proceed;
            }
            let child = child.clone();
            let win = win.clone();
            let win_hide = win.clone();
            widgets::confirm_dialog(
                Some(&win),
                "Подключение активно",
                "Остановить подключение или оставить его работать в фоне?",
                &["Отмена", "Оставить в фоне", "Остановить"],
                0,
                move |choice| match choice {
                    2 => {
                        request_stop(&child);
                        win_hide.destroy();
                    }
                    1 => {
                        // Не уничтожаем окно: подключение продолжает
                        // работать, и запись о нём должна остаться в списке
                        // (бейдж, «Остановить подключение», повторное
                        // открытие журнала). Уничтожение вызвало бы
                        // on_closed и потеряло подключение из виду.
                        win_hide.set_visible(false);
                    }
                    _ => {}
                },
            );
            glib::Propagation::Stop
        });
    }
    {
        let on_closed = Rc::clone(&on_closed);
        let conn_id = conn_id.clone();
        // GTK 4 не испускает ::destroy при gtk_window_destroy(), поэтому о
        // закрытии окна сообщает ::unrealize (окно журнала всегда показывается).
        window.connect_unrealize(move |_| on_closed(&conn_id));
    }

    if show_log {
        window.present();
    }
    Ok(SpawnedConnection {
        id: conn_id,
        profile_id: profile.id.clone(),
        child,
        window,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn diagnoses_connect_failure() {
        let text = "[ERROR][com.freerdp.core] - [get_next_addrinfo]: ERRCONNECT_CONNECT_FAILED [0x00020006]\n\
                    [ERROR][com.freerdp.core] - [freerdp_tcp_connect_timeout]: connect to localhost:1 \
                    failed with error: В соединении отказано [111]";
        let rendered = diagnose_text(text).render().unwrap();
        assert_eq!(
            rendered,
            "ERRCONNECT_CONNECT_FAILED (0x00020006): не удалось установить подключение; \
             причина: В соединении отказано"
        );
    }

    #[test]
    fn diagnoses_command_line_failure() {
        let text = "[ERROR][com.freerdp.client.common.cmdline] - [parse_command_line]: \
                    Command line parsing failed at 'gfx' value 'AVC444' [-1000]";
        let rendered = diagnose_text(text).render().unwrap();
        assert!(rendered.contains("отклонил параметр"), "{rendered}");
        assert!(rendered.contains("/gfx"), "{rendered}");
        assert!(rendered.contains("AVC444"), "{rendered}");
    }

    #[test]
    fn diagnoses_unknown_option() {
        let text = "[ERROR][com.winpr.commandline] - [CommandLineParseArgumentsA]: Failed at index 1 \
                    [<censored>]: Unexpected keyword\n\n\
                    xfreerdp3 - A Free Remote Desktop Protocol Implementation\n\
                    To show full command line help type";
        let rendered = diagnose_text(text).render().unwrap();
        assert!(
            rendered.contains("неизвестная опция (позиция 1)"),
            "{rendered}"
        );
        assert!(rendered.contains("дополнительные аргументы"), "{rendered}");
    }

    #[test]
    fn diagnoses_usage_banner_without_details() {
        let text = "xfreerdp3 - A Free Remote Desktop Protocol Implementation\n\
                    To show full command line help type\nxfreerdp3 /?";
        let rendered = diagnose_text(text).render().unwrap();
        assert!(
            rendered.contains("отклонил параметры командной строки"),
            "{rendered}"
        );
    }

    #[test]
    fn diagnoses_dns_failure_without_cause() {
        let text = "[ERROR][com.freerdp.core] - ERRCONNECT_DNS_NAME_NOT_FOUND [0x00020005]";
        let rendered = diagnose_text(text).render().unwrap();
        assert!(rendered.contains("DNS-имя не найдено"), "{rendered}");
        assert!(rendered.contains("0x00020005"), "{rendered}");
    }

    #[test]
    fn no_diagnosis_for_plain_output() {
        assert!(diagnose_text("").render().is_none());
        assert!(
            diagnose_text("Подключение установлено\n")
                .render()
                .is_none()
        );
    }

    #[test]
    fn unknown_error_code_is_not_invented() {
        // Код возврата процесса (141) не является кодом FreeRDP: описания быть не должно.
        assert!(disconnect_reason(141).is_none());
        assert_eq!(
            disconnect_reason(0x0002_0006),
            Some("не удалось установить подключение")
        );
        assert_eq!(
            disconnect_reason(0x0000_0006),
            None,
            "ERRINFO-коды не перекрывают ERRCONNECT"
        );
    }
}
