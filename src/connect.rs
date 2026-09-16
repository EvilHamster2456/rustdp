//! Запуск подключения (процесс xfreerdp) и окно журнала.

use std::io::{BufRead, BufReader};
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

use gtk::glib;
use gtk::prelude::*;

use crate::args::{build_args, build_args_masked};
use crate::model::SessionProfile;
use crate::store::{resolve_freerdp, Settings};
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
        let Some(pid) = self
            .child
            .lock()
            .ok()
            .and_then(|g| g.as_ref().map(|c| c.id() as libc::pid_t))
        else {
            return;
        };
        unsafe {
            libc::kill(pid, libc::SIGTERM);
        }
        // Если процесс не завершился за 3 секунды — SIGKILL.
        let child = self.child.clone();
        thread::spawn(move || {
            thread::sleep(Duration::from_secs(3));
            if let Ok(mut g) = child.lock() {
                if let Some(c) = g.as_mut() {
                    let _ = c.kill();
                }
            }
        });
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

/// Текст завершения с ошибкой: код выхода и его расшифровка
/// (коды разъединения FreeRDP — `ERRINFO_*`).
fn exit_text(code: i32) -> String {
    let hex = format!("0x{code:X}");
    match disconnect_reason(code) {
        Some(desc) => format!("Завершено с ошибкой (код {code}, {hex}) — {desc}"),
        None => format!("Завершено с ошибкой (код {code}, {hex})"),
    }
}

/// Расшифровка кода ошибки FreeRDP.
///
/// На этапе установки соединения `xfreerdp` возвращает код из семейства
/// `ERRCONNECT_*` (0x01–0x1E); при разрыве установленной сессии —
/// код разъединения `ERRINFO_*` из Error Info PDU. Малый диапазон трактуем
/// как ошибку подключения, так как она типична для «неудачной сессии».
fn disconnect_reason(code: i32) -> Option<&'static str> {
    use std::collections::HashMap;
    let map: &[(i32, &str)] = &[
        // Ошибки подключения (ERRCONNECT_*).
        (0x0000_0001, "сбой до начала подключения"),
        (0x0000_0002, "неопределённая ошибка подключения"),
        (0x0000_0003, "сбой после установления подключения"),
        (0x0000_0004, "ошибка разрешения DNS"),
        (0x0000_0005, "DNS-имя не найдено"),
        (0x0000_0006, "не удалось установить подключение"),
        (0x0000_0007, "ошибка инициализации MCS"),
        (0x0000_0008, "сбой установления TLS-соединения"),
        (
            0x0000_0009,
            "ошибка аутентификации (проверьте логин и пароль)",
        ),
        (0x0000_000A, "недостаточно привилегий"),
        (0x0000_000B, "подключение отменено"),
        (0x0000_000C, "сбой согласования безопасности"),
        (0x0000_000D, "сбой транспортного соединения"),
        (0x0000_000E, "срок действия пароля истёк"),
        (0x0000_000F, "срок действия пароля, скорее всего, истёк"),
        (0x0000_0010, "сертификат клиента отозван"),
        (0x0000_0011, "KDC (контроллер домена) недоступен"),
        (0x0000_0012, "учётная запись отключена"),
        (0x0000_0013, "требуется смена пароля"),
        (0x0000_0014, "ошибка входа в систему"),
        (0x0000_0015, "неверный пароль"),
        (0x0000_0016, "в доступе отказано"),
        (0x0000_0017, "ограничение учётной записи"),
        (0x0000_0018, "учётная запись заблокирована"),
        (0x0000_0019, "срок действия учётной записи истёк"),
        (0x0000_001A, "тип входа не разрешён"),
        (0x0000_001B, "отсутствуют или не указаны учётные данные"),
        (0x0000_001C, "таймаут активации"),
        (
            0x0000_001D,
            "цель загружается (ожидается повторная попытка)",
        ),
        (0x0000_001E, "сервер требует гибридную аутентификацию"),
        // Коды разъединения (ERRINFO_*, Error Info PDU).
        (0x0000_0001, "разъединение инициировано сервером (RPC)"),
        (0x0000_0002, "выход из системы инициирован сервером (RPC)"),
        (0x0000_0003, "истёк таймаут простоя"),
        (0x0000_0004, "истёк таймаут входа в систему"),
        (0x0000_0005, "сессия разорвана из-за другого подключения"),
        (0x0000_0006, "недостаточно памяти"),
        (0x0000_0007, "сервер отклонил подключение"),
        (0x0000_0009, "недостаточно привилегий на сервере"),
        (0x0000_000A, "требуются повторные учётные данные"),
        (0x0000_000B, "разъединение инициировано пользователем (RPC)"),
        (0x0000_000C, "выход из системы по инициативе пользователя"),
        (0x0000_000F, "драйвер не готов, стек закрыт"),
        (0x0000_0010, "сбой диспетчера окон рабочего стола (DWM)"),
        (0x0000_0011, "сбой драйвера, стек закрыт"),
        (0x0000_0012, "сбой интерфейса драйвера, стек закрыт"),
        (0x0000_0017, "сбой winlogon на сервере"),
        (0x0000_0018, "сбой CSRSS на сервере"),
        // Ошибки лицензирования (ERRINFO_LICENSE_*).
        (0x0000_0100, "внутренняя ошибка лицензирования"),
        (0x0000_0101, "лицензионный сервер недоступен"),
        (0x0000_0102, "нет лицензии"),
        (0x0000_0103, "некорректное сообщение клиента лицензированию"),
        (0x0000_0104, "HWID не совпадает с лицензией"),
        (0x0000_0105, "недействительная лицензия клиента"),
        (0x0000_0106, "не удалось завершить протокол лицензирования"),
        (0x0000_0107, "клиент прервал протокол лицензирования"),
        (0x0000_0108, "неверное шифрование лицензии"),
        (0x0000_0109, "невозможно обновить лицензию"),
        (0x0000_010A, "удалённые подключения не разрешены"),
    ];
    static MAP: std::sync::OnceLock<HashMap<i32, &'static str>> = std::sync::OnceLock::new();
    MAP.get_or_init(|| map.iter().copied().collect())
        .get(&code)
        .copied()
}

/// Ищет в журнале последнюю ошибку FreeRDP: символическое имя
/// (`ERRCONNECT_*` / `ERRINFO_*`) и причину из строки `failed with error: …`.
fn extract_log_error(buffer: &gtk::TextBuffer) -> Option<String> {
    let text = buffer.text(&buffer.start_iter(), &buffer.end_iter(), false);
    let mut symbol: Option<String> = None;
    let mut cause: Option<String> = None;
    for line in text.lines() {
        if let Some(i) = line.to_lowercase().find("failed with error:") {
            let rest = &line[i + "failed with error:".len()..];
            let rest = rest.split(" [").next().unwrap_or(rest).trim();
            if !rest.is_empty() {
                cause = Some(rest.to_string());
            }
        }
        for tok in line.split_whitespace() {
            if tok.starts_with("ERRCONNECT_") || tok.starts_with("ERRINFO_") {
                symbol = Some(tok.to_string());
            }
        }
    }
    let desc = symbol.as_deref().and_then(symbol_desc);
    match (desc, cause) {
        (Some(d), Some(c)) => Some(format!("{d}; {c}")),
        (Some(d), None) => Some(d.to_string()),
        (None, Some(c)) => Some(c),
        (None, None) => None,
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

/// Запускает подключение и открывает окно журнала.
///
/// Окно журнала уведомляет приложение о закрытии через `on_closed(id)`.
/// Кнопка «Перезапустить» вызывает `on_restarted` с профилем и паролем.
pub fn start_connection(
    parent: &impl IsA<gtk::Window>,
    profile: &SessionProfile,
    password: Option<String>,
    settings: &Settings,
    on_exited: Box<dyn Fn(&str) + 'static>,
    on_closed: Box<dyn Fn(&str) + 'static>,
    on_restarted: Box<dyn Fn(&SessionProfile, Option<String>) + 'static>,
) -> Result<SpawnedConnection, String> {
    let binary = resolve_freerdp(settings)
        .ok_or_else(|| "Не найден клиент FreeRDP. Укажите путь к нему в настройках.".to_string())?;

    let args = build_args(profile, password.as_deref());
    // Скрытый режим: аргументы передаются через переменную окружения,
    // чтобы командная строка (в том числе пароль) не была видна в /proc.
    let can_hide = settings.hide_cmdline && args.iter().all(|a| !a.contains('\n'));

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
        thread::spawn(move || loop {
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
                        break;
                    }
                },
            }
        });
    }

    // --- Обработка событий в GUI ----------------------------------------------
    {
        let buffer = buffer.clone();
        let text_view = text_view.clone();
        let status_label = status_label.clone();
        let stop_btn = stop_btn.clone();
        let restart_btn = restart_btn.clone();
        let on_exited = on_exited;
        let conn_id = conn_id.clone();
        let mut saw_exit = false;
        glib::timeout_add_local(Duration::from_millis(120), move || {
            loop {
                let ev = rx.borrow_mut().try_recv();
                match ev {
                    Ok(event) => {
                        let mut iter = buffer.end_iter();
                        match event {
                            ConnEvent::Out(line) => {
                                let is_conn = line.to_lowercase().contains("connected to");
                                if is_conn {
                                    status_label.set_text("Подключено");
                                    buffer.insert_with_tags(
                                        &mut iter,
                                        &format!("{line}\n"),
                                        &[&ok_tag],
                                    );
                                } else {
                                    buffer.insert(&mut iter, &format!("{line}\n"));
                                }
                            }
                            ConnEvent::Err(line) => {
                                buffer.insert_with_tags(
                                    &mut iter,
                                    &format!("{line}\n"),
                                    &[&err_tag],
                                );
                            }
                            ConnEvent::Exited { code, signal } => {
                                saw_exit = true;
                                let text = match (code, signal) {
                                    (Some(0), _) => "Сеанс завершён (код 0)".to_string(),
                                    (Some(c), _) => {
                                        // Код выхода процесса не всегда совпадает с кодом
                                        // FreeRDP (он печатается в журнале), поэтому дополняем
                                        // расшифровкой из последних строк лога.
                                        let mut t = exit_text(c);
                                        if let Some(detail) = extract_log_error(&buffer) {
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
                                buffer.insert_with_tags(
                                    &mut iter,
                                    &format!("\n== {text} ==\n"),
                                    &[&ok_tag],
                                );
                                status_label.set_text(&text);
                                stop_btn.set_visible(false);
                                restart_btn.set_visible(true);
                                on_exited(&conn_id);
                            }
                        }
                        text_view.scroll_mark_onscreen(&end_mark);
                    }
                    Err(std::sync::mpsc::TryRecvError::Empty) => break,
                    Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                        if saw_exit {
                            // Процесс завершён и все записи прочитаны —
                            // источник таймера больше не нужен.
                            return glib::ControlFlow::Break;
                        }
                        break;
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
        stop_btn.connect_clicked(move |_| {
            if let Ok(guard) = child.lock() {
                if let Some(c) = guard.as_ref() {
                    unsafe {
                        libc::kill(c.id() as libc::pid_t, libc::SIGTERM);
                    }
                }
            }
            // Страховка: SIGKILL через 3 секунды.
            let child = child.clone();
            thread::spawn(move || {
                thread::sleep(Duration::from_secs(3));
                if let Ok(mut g) = child.lock() {
                    if let Some(c) = g.as_mut() {
                        let _ = c.kill();
                    }
                }
            });
        });
    }
    {
        let profile = profile.clone();
        let password = password.clone();
        let window = window.clone();
        restart_btn.connect_clicked(move |_| {
            window.destroy();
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
            let win_destroy = win.clone();
            widgets::confirm_dialog(
                Some(&win),
                "Подключение активно",
                "Остановить подключение или оставить его работать в фоне?",
                &["Отмена", "Оставить в фоне", "Остановить"],
                0,
                move |choice| match choice {
                    2 => {
                        if let Ok(mut g) = child.lock() {
                            if let Some(c) = g.as_mut() {
                                let _ = c.kill();
                            }
                        }
                        win_destroy.destroy();
                    }
                    1 => win_destroy.destroy(),
                    _ => {}
                },
            );
            glib::Propagation::Stop
        });
    }
    {
        let on_closed = on_closed;
        let conn_id = conn_id.clone();
        window.connect_destroy(move |_| on_closed(&conn_id));
    }

    window.present();
    Ok(SpawnedConnection {
        id: conn_id,
        profile_id: profile.id.clone(),
        child,
        window,
    })
}
