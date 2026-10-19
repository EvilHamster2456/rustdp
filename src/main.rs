//! RustDP — графический клиент для подключений к удалённым рабочим столам
//! через FreeRDP.

mod app;
mod args;
mod connect;
mod editor;
mod model;
mod store;
mod tray;
mod widgets;

use std::cell::RefCell;
use std::rc::Rc;

use gtk::gio;
use gtk::glib;
use gtk::prelude::*;

const USAGE: &str = "\
RustDP — графический клиент для подключений к удалённым рабочим столам через FreeRDP.

Использование:
  rustdp [ПАРАМЕТРЫ]

Параметры:
  --connect <id|host>   Подключиться к сохранённой сессии по её id или адресу хоста.
  --new-session         Открыть редактор новой сессии.
  --help, -h            Показать эту справку.
  --version, -V         Показать версию.

Примеры:
  rustdp --connect server.corp.io      Подключиться к сессии по адресу хоста.
  rustdp --connect <profile-id>        Подключиться к сессии по её идентификатору.
  rustdp --new-session                 Создать новую сессию.

Если приложение уже запущено, второй запуск передаёт параметры работающему
экземпляру (через D-Bus) и просто поднимает его окно.
";

/// Разбирает только «свои» аргументы; остальные (например, от GTK) игнорирует.
///
/// `arguments` — аргументы без имени программы.
fn parse_startup(arguments: &[String]) -> Result<app::Startup, String> {
    let mut startup = app::Startup::default();
    let mut it = arguments.iter();
    while let Some(arg) = it.next() {
        match arg.as_str() {
            "--connect" => match it.next() {
                Some(target) => startup.target = Some(target.clone()),
                None => return Err("параметр --connect требует цель подключения".into()),
            },
            "--new-session" => startup.new_session = true,
            _ => {}
        }
    }
    Ok(startup)
}

fn main() {
    // Простые аргументы без запуска GUI.
    let cli_args: Vec<String> = std::env::args().skip(1).collect();
    if cli_args.iter().any(|a| a == "--version" || a == "-V") {
        println!("RustDP {}", env!("CARGO_PKG_VERSION"));
        return;
    }
    if cli_args.iter().any(|a| a == "--help" || a == "-h") {
        print!("{USAGE}");
        return;
    }
    if let Err(message) = parse_startup(&cli_args) {
        eprintln!("Ошибка: {message}.\n\n{USAGE}");
        std::process::exit(2);
    }

    let program = std::env::args().next().unwrap_or_else(|| "rustdp".into());
    let app = gtk::Application::builder()
        .application_id(store::APP_ID)
        .flags(gio::ApplicationFlags::HANDLES_COMMAND_LINE)
        .build();

    // Параметры нужно зарегистрировать в GLib: иначе разбор командной
    // строки GApplication завершится ошибкой «Unknown option».
    app.add_main_option(
        "connect",
        glib::Char::from(0),
        glib::OptionFlags::NONE,
        glib::OptionArg::String,
        "Подключиться к сохранённой сессии (id профиля или адрес сервера)",
        Some("ID|HOST"),
    );
    app.add_main_option(
        "new-session",
        glib::Char::from(0),
        glib::OptionFlags::NONE,
        glib::OptionArg::None,
        "Открыть редактор новой сессии",
        None,
    );

    // Запрос командной строки и уже созданное состояние приложения.
    // Второй запуск приходит в `command-line` работающего экземпляра,
    // поэтому запрос кладём в общую ячейку и активируем приложение.
    let pending: Rc<RefCell<app::Startup>> = Rc::new(RefCell::new(app::Startup::default()));
    let ui: Rc<RefCell<Option<Rc<app::App>>>> = Rc::new(RefCell::new(None));

    {
        let pending = pending.clone();
        app.connect_command_line(move |application, command_line| {
            let options = command_line.options_dict();
            let mut startup = app::Startup::default();
            if let Ok(Some(target)) = options.lookup::<String>("connect") {
                startup.target = Some(target);
            }
            if let Ok(Some(true)) = options.lookup::<bool>("new-session") {
                startup.new_session = true;
            }
            *pending.borrow_mut() = startup;
            application.activate();
            glib::ExitCode::SUCCESS
        });
    }

    {
        let pending = pending.clone();
        app.connect_activate(move |application| {
            widgets::load_css();
            // Окно создаётся один раз: повторная активация (второй запуск)
            // только поднимает уже открытое окно и выполняет новый запрос.
            let existing = ui.borrow().clone();
            let current = match existing {
                Some(existing) => {
                    existing.present();
                    existing
                }
                None => {
                    let created = app::App::new(application);
                    *ui.borrow_mut() = Some(created.clone());
                    created
                }
            };
            let startup = std::mem::take(&mut *pending.borrow_mut());
            current.apply_startup(&startup);
        });
    }

    // Свои аргументы передаём целиком (первым элементом — имя программы):
    // при активном экземпляре они уйдут ему через D-Bus.
    let mut argv = Vec::with_capacity(cli_args.len() + 1);
    argv.push(program);
    argv.extend(cli_args);
    app.run_with_args(&argv);
}
