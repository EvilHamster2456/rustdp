//! RustDP — графический клиент для подключений к удалённым рабочим столам
//! через FreeRDP.

mod app;
mod args;
mod connect;
mod editor;
mod model;
mod store;
mod widgets;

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
";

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

    // `--connect <id|host>` — сразу подключиться к сохранённой сессии
    // (удобно для ярлыков на рабочем столе).
    // `--new-session` — открыть редактор новой сессии.
    let mut initial_connect: Option<String> = None;
    let mut new_session = false;
    let mut it = cli_args.iter();
    while let Some(a) = it.next() {
        if a == "--connect" {
            initial_connect = it.next().cloned();
            if initial_connect.is_none() {
                eprintln!(
                    "Ошибка: параметр --connect требует цель подключения.\n\n\
                     {USAGE}"
                );
                std::process::exit(2);
            }
        } else if a == "--new-session" {
            new_session = true;
        }
    }

    let app = gtk::Application::builder()
        .application_id(store::APP_ID)
        .build();

    {
        let initial_connect = initial_connect.clone();
        app.connect_activate(move |app| {
            widgets::load_css();
            let ui = app::App::new(app);
            if let Some(target) = &initial_connect {
                ui.connect_by_target(target);
            } else if new_session {
                ui.new_session();
            }
        });
    }

    // Свои аргументы не передаём GTK, чтобы случайные параметры
    // не мешали запуску.
    let empty: Vec<String> = Vec::new();
    app.run_with_args(&empty);
}
