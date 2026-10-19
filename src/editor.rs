//! Редактор профиля сессии: основные опции xfreerdp на вкладках.

use std::cell::RefCell;
use std::rc::Rc;

use gtk::glib;
use gtk::prelude::*;

use crate::args::{ProfileProblem, build_args_masked, errors, validate_profile};
use crate::model::*;
use crate::store;
use crate::widgets;

/// Замыкание, записывающее значение виджета в профиль.
type Setter = Box<dyn Fn(&mut SessionProfile)>;

/// Хук пересборки предпросмотра и проверки значений.
type UpdateHook = Rc<RefCell<Option<Box<dyn Fn()>>>>;

/// Редактор сессии.
pub struct Editor {
    window: gtk::Window,
    /// Замыкания для сбора значений всех полей.
    setters: Rc<RefCell<Vec<Setter>>>,
    /// Хук обновления предпросмотра (устанавливается после построения UI).
    update_hook: UpdateHook,
    /// Исходный профиль (с него начинается сбор).
    base: SessionProfile,
    /// Имя клиента FreeRDP для предпросмотра команды.
    binary_name: String,

    password_entry: gtk::Entry,
    size_mode: gtk::DropDown,
    width_spin: gtk::SpinButton,
    height_spin: gtk::SpinButton,
    percent_spin: gtk::SpinButton,
    preview: gtk::TextView,
    /// Результат проверки значений профиля (ошибки и предупреждения).
    validation: gtk::Label,
    /// Сильная ссылка на редактор, пока живо окно (см. `hold_alive`).
    keeper: Rc<RefCell<Option<Rc<Editor>>>>,
    extra_args_view: gtk::TextView,
    drives_box: gtk::ListBox,
    cancel_btn: gtk::Button,
    save_btn: gtk::Button,
}

impl Editor {
    /// Открывает редактор профиля.
    ///
    /// `on_save` вызывается с обновлённым профилем после успешного сохранения.
    pub fn open(
        parent: &impl IsA<gtk::Window>,
        profile: SessionProfile,
        groups: Vec<String>,
        on_save: Box<dyn Fn(SessionProfile) + 'static>,
    ) {
        let binary_name = store::resolve_freerdp(&store::load_settings())
            .map(|p| p.display().to_string())
            .unwrap_or_else(|| "xfreerdp3".into());

        let editor = Rc::new(Self::build(parent, profile, groups, binary_name));
        Editor::wire(&editor, on_save);
        editor.hold_alive();
        editor.window.present();
    }

    /// Держит редактор живым, пока живо его окно.
    ///
    /// Обработчики кнопок держат только слабые ссылки: сильные образовали бы
    /// цикл «окно → кнопка → редактор → окно», из-за которого ни окно, ни
    /// виджеты никогда не освобождались бы. Но тогда редактор должен кто-то
    /// удерживать — иначе он освобождается сразу после открытия и кнопки
    /// молча перестают работать.
    ///
    /// Сильную ссылку кладём в `keeper` и обнуляем её, когда окно закрывается,
    /// разрывая цикл. Момент закрытия определяем по `::unrealize`: GTK 4
    /// не испускает `::destroy` при `gtk_window_destroy()`.
    fn hold_alive(self: &Rc<Self>) {
        *self.keeper.borrow_mut() = Some(Rc::clone(self));
        let keeper = self.keeper.clone();
        self.window.connect_unrealize(move |_| {
            *keeper.borrow_mut() = None;
        });
    }

    /// Отпускает сильную ссылку на редактор (окно закрыто).
    fn release(&self) {
        *self.keeper.borrow_mut() = None;
    }

    // -----------------------------------------------------------------------
    // Построение интерфейса
    // -----------------------------------------------------------------------

    fn build(
        parent: &impl IsA<gtk::Window>,
        profile: SessionProfile,
        groups: Vec<String>,
        binary_name: String,
    ) -> Editor {
        let window = gtk::Window::builder()
            .title(if profile.name.is_empty() {
                "Новая сессия".to_string()
            } else {
                format!("Сессия — {}", profile.name)
            })
            .transient_for(parent)
            .modal(true)
            .default_width(800)
            .default_height(640)
            .build();

        let header = gtk::HeaderBar::new();
        let cancel_btn = gtk::Button::with_label("Отмена");
        let save_btn = gtk::Button::builder()
            .label("Сохранить")
            .css_classes(["suggested-action"])
            .build();
        header.pack_start(&cancel_btn);
        header.pack_end(&save_btn);
        window.set_titlebar(Some(&header));

        let notebook = gtk::Notebook::new();
        window.set_child(Some(&notebook));

        // Специальные виджеты создаются заранее — их значения нужны и для
        // сбора профиля, и для предпросмотра команды.
        // Пароль может быть уже в профиле (например, из импортированной
        // команды) — тогда показываем его, даже если он не сохраняется на диск.
        let stored_pw = store::stored_password(&profile)
            .or_else(|| profile.password.clone())
            .unwrap_or_default();
        let password_entry = widgets::password_entry(&stored_pw);

        let d = &profile.display;
        let size_mode = widgets::combo(
            &[
                "По умолчанию (1024×768)",
                "Динамическое разрешение",
                "Масштабирование под окно",
                "Фиксированный размер",
                "Процент экрана",
            ],
            match d.size_mode {
                SizeMode::Default => 0,
                SizeMode::DynamicResolution => 1,
                SizeMode::SmartSizing => 2,
                SizeMode::Fixed => 3,
                SizeMode::Percent => 4,
            },
        );
        let width_spin = widgets::spin(d.width.unwrap_or(1280) as f64, 16.0, 32768.0, 1.0);
        let height_spin = widgets::spin(d.height.unwrap_or(720) as f64, 16.0, 32768.0, 1.0);
        let percent_spin = widgets::spin(d.percent.unwrap_or(100) as f64, 10.0, 100.0, 5.0);

        let extra_args_view = widgets::text_view(&profile.extra_args.join("\n"), true);
        let preview = widgets::text_view("", true);
        let validation = gtk::Label::builder()
            .label("")
            .visible(false)
            .wrap(true)
            .xalign(0.0)
            .css_classes(["dim-label"])
            .build();
        let drives_box = gtk::ListBox::new();
        drives_box.set_selection_mode(gtk::SelectionMode::None);
        drives_box.set_css_classes(&["boxed-list"]);

        let editor = Editor {
            window,
            setters: Rc::new(RefCell::new(Vec::new())),
            update_hook: Rc::new(RefCell::new(None)),
            base: profile.clone(),
            binary_name,
            password_entry,
            size_mode,
            width_spin,
            height_spin,
            percent_spin,
            preview,
            validation,
            keeper: Rc::new(RefCell::new(None)),
            extra_args_view,
            drives_box,
            cancel_btn,
            save_btn,
        };

        // ---- Вкладка «Основные» ------------------------------------------------
        {
            let page = widgets::form_page();
            editor.f_entry(
                &page,
                "Название",
                "Например: Рабочий сервер",
                &profile.name,
                |p, v| p.name = v,
            );
            editor.f_entry(
                &page,
                "Адрес сервера",
                "хост, IP, URL или vsock://…",
                &profile.host,
                |p, v| p.host = v,
            );
            editor.f_spin_opt(
                &page,
                "Порт",
                "0 — стандартный порт 3389",
                0.0,
                65535.0,
                1.0,
                profile.port.map(|v| v as f64),
                |p, v| p.port = v.map(|x| x as u16),
            );
            editor.f_opt_entry(
                &page,
                "Имя пользователя",
                "user или ДОМЕН\\user",
                profile.username.as_deref(),
                |p, v| p.username = v,
            );
            editor.f_opt_entry(
                &page,
                "Домен",
                "",
                profile.domain.as_deref(),
                |p, v| p.domain = v,
            );

            // Группа: свободный ввод плюс выбор из уже существующих.
            let group_entry = widgets::entry(
                "Например: Рабочие",
                profile.group.as_deref().unwrap_or_default(),
            );
            let group_box = gtk::Box::builder()
                .orientation(gtk::Orientation::Horizontal)
                .spacing(6)
                .build();
            group_box.append(&group_entry);
            if !groups.is_empty() {
                let mut options = vec!["Из существующих…"];
                options.extend(groups.iter().map(String::as_str));
                let picker = widgets::combo(&options, 0);
                {
                    let entry = group_entry.clone();
                    let groups = groups.clone();
                    picker.connect_selected_notify(move |c| {
                        let selected = c.selected() as usize;
                        if selected > 0
                            && let Some(group) = groups.get(selected - 1)
                        {
                            entry.set_text(group);
                            c.set_selected(0);
                        }
                    });
                }
                group_box.append(&picker);
            }
            page.append(&widgets::row_for(
                &page,
                "Группа",
                &group_box,
                Some("Имя группы в списке сессий; пусто — без группы"),
            ));
            editor.register_setter({
                let entry = group_entry.clone();
                move |p| {
                    let group = entry.text().trim().to_string();
                    p.group = if group.is_empty() { None } else { Some(group) };
                }
            });

            // Журнал: для этой сессии окно можно не открывать.
            let hide_log_switch = widgets::switch(profile.hide_log);
            page.append(&widgets::row_for(
                &page,
                "Не открывать журнал",
                &hide_log_switch,
                Some("Не показывать окно с выводом клиента для этой сессии (даже если журнал включён в настройках)"),
            ));
            editor.register_setter({
                let switch = hide_log_switch.clone();
                move |p| {
                    p.hide_log = switch.is_active();
                }
            });

            page.append(&widgets::row_for(
                &page,
                "Пароль",
                &editor.password_entry,
                None,
            ));
            editor.register_setter({
                let e = editor.password_entry.clone();
                move |p| {
                    p.password = if e.text().is_empty() {
                        None
                    } else {
                        Some(e.text().to_string())
                    }
                }
            });
            editor.f_combo(&page, "Хранение пароля",
                "«Системное хранилище» — Secret Service (gnome-keyring и совместимые); «файл конфигурации» — пароль хранится в sessions.toml в открытом виде",
                &[
                    "Не сохранять",
                    "Системное хранилище ключей",
                    "Файл конфигурации (небезопасно)",
                ],
                match profile.password_storage {
                    PasswordStorage::DoNotSave => 0,
                    PasswordStorage::SystemKeyring => 1,
                    PasswordStorage::ConfigFile => 2,
                },
                |p, i| {
                    p.password_storage = match i {
                        1 => PasswordStorage::SystemKeyring,
                        2 => PasswordStorage::ConfigFile,
                        _ => PasswordStorage::DoNotSave,
                    }
                });
            let hint = gtk::Label::builder()
                .label("Если пароль не сохранён, он запрашивается при каждом подключении.")
                .css_classes(["dim-label"])
                .halign(gtk::Align::Start)
                .wrap(true)
                .build();
            page.append(&hint);
            editor.add_tab(&notebook, "Основные", &page);
        }

        // ---- Вкладка «Экран» -----------------------------------------------------
        {
            let page = widgets::form_page();
            editor.f_switch(
                &page,
                "Полный экран",
                "Запуск в полноэкранном режиме (+f); переключение — Ctrl+Alt+Enter",
                d.fullscreen,
                |p, v| p.display.fullscreen = v,
            );
            editor.f_tri(
                &page,
                "Оформление окна",
                "Отключите, чтобы убрать рамку и заголовок окна клиента",
                d.decorations,
                |p, v| p.display.decorations = v,
            );
            editor.f_opt_entry(
                &page,
                "Заголовок окна",
                "Произвольный текст (/t:)",
                d.title.as_deref(),
                |p, v| p.display.title = v,
            );

            widgets::section(&page, "Размер удалённого стола");
            page.append(&widgets::row_for(&page, "Режим", &editor.size_mode, None));
            page.append(&widgets::row_for(
                &page,
                "Ширина",
                &editor.width_spin,
                Some("Режимы «масштабирование» и «фиксированный размер»"),
            ));
            page.append(&widgets::row_for(
                &page,
                "Высота",
                &editor.height_spin,
                None,
            ));
            page.append(&widgets::row_for(
                &page,
                "Процент",
                &editor.percent_spin,
                Some("Только для режима «процент экрана»"),
            ));
            editor.register_setter({
                let mode = editor.size_mode.clone();
                let w = editor.width_spin.clone();
                let h = editor.height_spin.clone();
                let pc = editor.percent_spin.clone();
                move |p| {
                    p.display.size_mode = match mode.selected() {
                        1 => SizeMode::DynamicResolution,
                        2 => SizeMode::SmartSizing,
                        3 => SizeMode::Fixed,
                        4 => SizeMode::Percent,
                        _ => SizeMode::Default,
                    };
                    p.display.width = if w.value() as i64 > 0 {
                        Some(w.value() as u32)
                    } else {
                        None
                    };
                    p.display.height = if h.value() as i64 > 0 {
                        Some(h.value() as u32)
                    } else {
                        None
                    };
                    p.display.percent = if pc.value() as i64 > 0 {
                        Some(pc.value() as u32)
                    } else {
                        None
                    };
                }
            });

            widgets::section(&page, "Мониторы");
            editor.f_switch(
                &page,
                "Несколько мониторов",
                "Использовать все мониторы (+multimon)",
                d.multimon,
                |p, v| p.display.multimon = v,
            );
            editor.f_switch(
                &page,
                "Принудительно",
                "Игнорировать ограничения сервера (/multimon:force)",
                d.multimon_force,
                |p, v| p.display.multimon_force = v,
            );
            editor.f_opt_entry(
                &page,
                "Мониторы",
                "Список через запятую, например 0,1",
                d.monitors.as_deref(),
                |p, v| p.display.monitors = v,
            );
            editor.f_switch(
                &page,
                "Растянуть на мониторы",
                "Замостить экран по мониторам (+span)",
                d.span,
                |p, v| p.display.span = v,
            );
            editor.f_switch(
                &page,
                "Рабочая область",
                "Занять рабочую область без панелей (+workarea)",
                d.workarea,
                |p, v| p.display.workarea = v,
            );

            widgets::section(&page, "Параметры экрана");
            editor.f_combo(
                &page,
                "Ориентация",
                "Поворот экрана",
                &["По умолчанию", "0°", "90°", "180°", "270°"],
                match d.orientation {
                    Some(0) => 1,
                    Some(90) => 2,
                    Some(180) => 3,
                    Some(270) => 4,
                    _ => 0,
                },
                |p, i| {
                    p.display.orientation = match i {
                        1 => Some(0),
                        2 => Some(90),
                        3 => Some(180),
                        4 => Some(270),
                        _ => None,
                    }
                },
            );
            editor.f_combo(
                &page,
                "Глубина цвета",
                "Бит на пиксель (/bpp:)",
                &[
                    "По умолчанию",
                    "8 бит",
                    "15 бит",
                    "16 бит",
                    "24 бита",
                    "32 бита",
                ],
                match d.bpp {
                    Some(8) => 1,
                    Some(15) => 2,
                    Some(16) => 3,
                    Some(24) => 4,
                    Some(32) => 5,
                    _ => 0,
                },
                |p, i| {
                    p.display.bpp = match i {
                        1 => Some(8),
                        2 => Some(15),
                        3 => Some(16),
                        4 => Some(24),
                        5 => Some(32),
                        _ => None,
                    }
                },
            );
            editor.f_combo(
                &page,
                "Масштаб",
                "Масштабирование изображения (/scale:). Клиент принимает только 100, 140 и 180%",
                &["По умолчанию", "100%", "140%", "180%"],
                match d.scale {
                    Some(100) => 1,
                    Some(140) => 2,
                    Some(180) => 3,
                    _ => 0,
                },
                |p, i| {
                    p.display.scale = match i {
                        1 => Some(100),
                        2 => Some(140),
                        3 => Some(180),
                        _ => None,
                    }
                },
            );
            editor.f_combo(
                &page,
                "Рендеринг GDI",
                "Программная или аппаратная отрисовка (/gdi:)",
                &["По умолчанию", "Программный (sw)", "Аппаратный (hw)"],
                match d.gdi {
                    Some(GdiMode::Sw) => 1,
                    Some(GdiMode::Hw) => 2,
                    None => 0,
                },
                |p, i| {
                    p.display.gdi = match i {
                        1 => Some(GdiMode::Sw),
                        2 => Some(GdiMode::Hw),
                        _ => None,
                    }
                },
            );
            editor.f_tri(
                &page,
                "Захват клавиатуры",
                "Отключите, чтобы локальные комбинации клавиш не уходили на сервер",
                d.grab_keyboard,
                |p, v| p.display.grab_keyboard = v,
            );
            editor.f_tri(
                &page,
                "Ctrl+Alt+Enter",
                "Горячая клавиша переключения полного экрана",
                d.toggle_fullscreen,
                |p, v| p.display.toggle_fullscreen = v,
            );
            editor.f_opt_entry(
                &page,
                "Позиция окна",
                "Например 100x50",
                d.window_position.as_deref(),
                |p, v| p.display.window_position = v,
            );

            editor.add_tab(&notebook, "Экран", &page);
        }

        // ---- Вкладка «Производительность» --------------------------------------
        {
            let page = widgets::form_page();
            let pf = &profile.performance;

            widgets::section(&page, "Визуальные эффекты");
            editor.f_tri(
                &page,
                "Обои рабочего стола",
                "",
                pf.wallpaper,
                |p, v| p.performance.wallpaper = v,
            );
            editor.f_tri(
                &page,
                "Сглаживание шрифтов",
                "",
                pf.fonts,
                |p, v| p.performance.fonts = v,
            );
            editor.f_tri(
                &page,
                "Темы оформления",
                "",
                pf.themes,
                |p, v| p.performance.themes = v,
            );
            editor.f_switch(&page, "Композиция (Aero)", "", pf.aero, |p, v| {
                p.performance.aero = v
            });
            editor.f_switch(
                &page,
                "Перетаскивание окон",
                "",
                pf.window_drag,
                |p, v| p.performance.window_drag = v,
            );
            editor.f_switch(
                &page,
                "Анимация меню",
                "",
                pf.menu_anims,
                |p, v| p.performance.menu_anims = v,
            );

            widgets::section(&page, "Сжатие и сеть");
            editor.f_tri(&page, "Сжатие", "", pf.compression, |p, v| {
                p.performance.compression = v
            });
            editor.f_combo(
                &page,
                "Уровень сжатия",
                "",
                &["По умолчанию", "0", "1", "2"],
                pf.compression_level.map(|l| l as usize + 1).unwrap_or(0),
                |p, i| {
                    p.performance.compression_level = if i == 0 { None } else { Some(i as u8 - 1) }
                },
            );
            editor.f_combo(
                &page,
                "Тип соединения",
                "Подсказка серверу о скорости канала (/network:)",
                &[
                    "Автоопределение",
                    "Модем",
                    "Широкополосное",
                    "Широкополосное (низкое)",
                    "Широкополосное (высокое)",
                    "WAN",
                    "LAN",
                    "Неверное",
                ],
                match pf.network {
                    Some(NetworkType::Modem) => 1,
                    Some(NetworkType::Broadband) => 2,
                    Some(NetworkType::BroadbandLow) => 3,
                    Some(NetworkType::BroadbandHigh) => 4,
                    Some(NetworkType::Wan) => 5,
                    Some(NetworkType::Lan) => 6,
                    Some(NetworkType::Invalid) => 7,
                    _ => 0,
                },
                |p, i| {
                    p.performance.network = match i {
                        1 => Some(NetworkType::Modem),
                        2 => Some(NetworkType::Broadband),
                        3 => Some(NetworkType::BroadbandLow),
                        4 => Some(NetworkType::BroadbandHigh),
                        5 => Some(NetworkType::Wan),
                        6 => Some(NetworkType::Lan),
                        7 => Some(NetworkType::Invalid),
                        _ => None,
                    }
                },
            );

            widgets::section(&page, "Кодеки");
            editor.f_switch(&page, "RemoteFX", "", pf.rfx, |p, v| p.performance.rfx = v);
            editor.f_combo(
                &page,
                "Режим RemoteFX",
                "",
                &["Изображение", "Видео"],
                if pf.rfx_mode.as_deref() == Some("video") {
                    1
                } else {
                    0
                },
                |p, i| p.performance.rfx_mode = if i == 1 { Some("video".into()) } else { None },
            );
            editor.f_switch(&page, "NSCodec", "", pf.nsc, |p, v| p.performance.nsc = v);
            editor.f_switch(&page, "JPEG", "", pf.jpeg, |p, v| p.performance.jpeg = v);
            editor.f_spin_opt(
                &page,
                "Качество JPEG",
                "0 — по умолчанию; 1–100 — качество",
                0.0,
                100.0,
                1.0,
                pf.jpeg_quality.map(|v| v as f64),
                |p, v| p.performance.jpeg_quality = v.map(|x| x as u8),
            );
            editor.f_switch(
                &page,
                "Видеоканал",
                "Оптимизированная передача видео (+video)",
                pf.video,
                |p, v| p.performance.video = v,
            );
            editor.f_switch(
                &page,
                "Конвейер RDP8 (GFX)",
                "Протокол GFX (/gfx:)",
                pf.gfx,
                |p, v| p.performance.gfx = v,
            );
            editor.f_combo(&page, "Кодек GFX",
                "AVC420/AVC444 требуют сборки FreeRDP с поддержкой H.264 — без неё клиент отклонит команду",
                &["Без кодека", "Progressive", "RFX", "AVC420 (H.264)", "AVC444 (H.264)"],
                match pf.gfx_codec {
                    Some(GfxCodec::Progressive) => 1,
                    Some(GfxCodec::Rfx) => 2,
                    Some(GfxCodec::Avc420) => 3,
                    Some(GfxCodec::Avc444) => 4,
                    None => 0,
                },
                |p, i| {
                    p.performance.gfx_codec = match i {
                        1 => Some(GfxCodec::Progressive),
                        2 => Some(GfxCodec::Rfx),
                        3 => Some(GfxCodec::Avc420),
                        4 => Some(GfxCodec::Avc444),
                        _ => None,
                    }
                });
            editor.f_tri(&page, "GFX thin-client", "", pf.gfx_thin_client, |p, v| {
                p.performance.gfx_thin_client = v
            });
            editor.f_spin_opt(
                &page,
                "Подтверждения кадров",
                "Количество подтверждений кадров (/frame-ack:)",
                0.0,
                10000.0,
                1.0,
                pf.frame_ack.map(|v| v as f64),
                |p, v| p.performance.frame_ack = v.map(|x| x as u32),
            );

            widgets::section(&page, "Дополнительно");
            editor.f_switch(
                &page,
                "Асинхронные обновления",
                "",
                pf.async_update,
                |p, v| p.performance.async_update = v,
            );
            editor.f_switch(
                &page,
                "Асинхронные каналы",
                "",
                pf.async_channels,
                |p, v| p.performance.async_channels = v,
            );
            editor.f_switch(
                &page,
                "Ослабленные проверки",
                "Не проверять анонсированные ордера (для проблемных серверов)",
                pf.relax_order_checks,
                |p, v| p.performance.relax_order_checks = v,
            );
            editor.f_tri(
                &page,
                "Подавление вывода",
                "Не отрисовывать удалённый стол при свёрнутом окне",
                pf.suppress_output,
                |p, v| p.performance.suppress_output = v,
            );

            editor.add_tab(&notebook, "Производительность", &page);
        }

        // ---- Вкладка «Устройства» -------------------------------------------------
        {
            let page = widgets::form_page();
            let dv = &profile.devices;

            editor.f_tri(
                &page,
                "Буфер обмена",
                "Обмен буфером обмена с удалённым столом",
                dv.clipboard,
                |p, v| p.devices.clipboard = v,
            );
            editor.f_combo(
                &page,
                "Направление",
                "Ограничение направления передачи",
                &[
                    "По умолчанию",
                    "В обе стороны",
                    "Только к клиенту",
                    "Только к серверу",
                    "Выключено",
                ],
                combo_dir(dv.clipboard_direction),
                combo_dir_setter(),
            );
            editor.f_combo(
                &page,
                "Передача файлов",
                "Файлы через буфер обмена",
                &[
                    "По умолчанию",
                    "Разрешено",
                    "Только к клиенту",
                    "Только к серверу",
                    "Выключено",
                ],
                combo_dir(dv.clipboard_files),
                combo_dir_files_setter(),
            );

            widgets::section(&page, "Звук");
            editor.f_combo(
                &page,
                "Режим звука",
                "Где воспроизводится звук (/audio-mode:)",
                &[
                    "По умолчанию",
                    "Не воспроизводить",
                    "На клиенте",
                    "На сервере",
                ],
                match dv.audio_mode {
                    Some(AudioMode::None) => 1,
                    Some(AudioMode::Redirect) => 2,
                    Some(AudioMode::Server) => 3,
                    None => 0,
                },
                |p, i| {
                    p.devices.audio_mode = match i {
                        1 => Some(AudioMode::None),
                        2 => Some(AudioMode::Redirect),
                        3 => Some(AudioMode::Server),
                        _ => None,
                    }
                },
            );

            let sound_box =
                editor.subsection(&page, "Перенаправление аудиовыхода (/sound:)", dv.sound);
            editor.f_opt_entry(
                &sound_box,
                "Бэкенд (sys)",
                "pulse, alsa, oss, pipewire…",
                dv.sound_opts.sys.as_deref(),
                |p, v| p.devices.sound_opts.sys = v,
            );
            editor.f_opt_entry(
                &sound_box,
                "Устройство (dev)",
                "",
                dv.sound_opts.dev.as_deref(),
                |p, v| p.devices.sound_opts.dev = v,
            );
            editor.f_spin_opt(
                &sound_box,
                "Задержка (мс)",
                "0 — по умолчанию",
                0.0,
                1000.0,
                10.0,
                dv.sound_opts.latency.map(|v| v as f64),
                |p, v| p.devices.sound_opts.latency = v.map(|x| x as u32),
            );
            editor.f_spin_opt(
                &sound_box,
                "Качество",
                "0 — по умолчанию",
                0.0,
                2.0,
                1.0,
                dv.sound_opts.quality.map(|v| v as f64),
                |p, v| p.devices.sound_opts.quality = v.map(|x| x as u32),
            );
            editor.register_setter({
                let b = sound_box.clone();
                move |p| p.devices.sound = b.is_sensitive()
            });

            let mic_box = editor.subsection(&page, "Микрофон (/microphone:)", dv.microphone);
            editor.f_opt_entry(
                &mic_box,
                "Бэкенд (sys)",
                "pulse, alsa, oss…",
                dv.mic_opts.sys.as_deref(),
                |p, v| p.devices.mic_opts.sys = v,
            );
            editor.f_opt_entry(
                &mic_box,
                "Устройство (dev)",
                "",
                dv.mic_opts.dev.as_deref(),
                |p, v| p.devices.mic_opts.dev = v,
            );
            editor.register_setter({
                let b = mic_box.clone();
                move |p| p.devices.microphone = b.is_sensitive()
            });

            widgets::section(&page, "Каталоги");
            editor.build_drives_section(&page, &profile);
            editor.f_switch(
                &page,
                "Все точки монтирования",
                "Перенаправить все смонтированные диски (+drives)",
                dv.all_drives,
                |p, v| p.devices.all_drives = v,
            );
            editor.f_switch(
                &page,
                "Домашний каталог",
                "Общий доступ к домашнему каталогу (+home-drive)",
                dv.home_drive,
                |p, v| p.devices.home_drive = v,
            );

            widgets::section(&page, "Порты и периферия");
            let printer_box = editor.subsection(&page, "Принтер (/printer:)", dv.printer);
            editor.f_opt_entry(
                &printer_box,
                "Имя",
                "Имя локального принтера",
                dv.printer_name.as_deref(),
                |p, v| p.devices.printer_name = v,
            );
            editor.f_opt_entry(
                &printer_box,
                "Драйвер",
                "Драйвер на сервере",
                dv.printer_driver.as_deref(),
                |p, v| p.devices.printer_driver = v,
            );
            editor.f_switch(
                &printer_box,
                "Принтер по умолчанию",
                "",
                dv.printer_default,
                |p, v| p.devices.printer_default = v,
            );
            editor.register_setter({
                let b = printer_box.clone();
                move |p| p.devices.printer = b.is_sensitive()
            });

            let serial = profile.devices.serial.clone().unwrap_or_default();
            let serial_box = editor.subsection(
                &page,
                "Последовательный порт (/serial:)",
                profile.devices.serial.is_some(),
            );
            editor.f_opt_entry(
                &serial_box,
                "Имя",
                "Например COM1",
                serial.name.as_deref(),
                |p, v| p.devices.serial.get_or_insert_with(Default::default).name = v,
            );
            editor.f_opt_entry(
                &serial_box,
                "Путь",
                "Например /dev/ttyS0",
                serial.path.as_deref(),
                |p, v| p.devices.serial.get_or_insert_with(Default::default).path = v,
            );
            editor.f_opt_entry(
                &serial_box,
                "Драйвер",
                "SerCx2, SerCx или Serial",
                serial.driver.as_deref(),
                |p, v| p.devices.serial.get_or_insert_with(Default::default).driver = v,
            );
            editor.f_switch(
                &serial_box,
                "Нестрогий режим",
                "permissive",
                serial.permissive,
                |p, v| {
                    p.devices
                        .serial
                        .get_or_insert_with(Default::default)
                        .permissive = v
                },
            );
            editor.register_setter({
                let b = serial_box.clone();
                move |p| {
                    if !b.is_sensitive() {
                        p.devices.serial = None;
                    }
                }
            });

            let parallel = profile.devices.parallel.clone().unwrap_or_default();
            let parallel_box = editor.subsection(
                &page,
                "Параллельный порт (/parallel:)",
                profile.devices.parallel.is_some(),
            );
            editor.f_opt_entry(
                &parallel_box,
                "Имя",
                "",
                parallel.name.as_deref(),
                |p, v| p.devices.parallel.get_or_insert_with(Default::default).name = v,
            );
            editor.f_opt_entry(
                &parallel_box,
                "Путь",
                "/dev/lp0",
                parallel.path.as_deref(),
                |p, v| p.devices.parallel.get_or_insert_with(Default::default).path = v,
            );
            editor.register_setter({
                let b = parallel_box.clone();
                move |p| {
                    if !b.is_sensitive() {
                        p.devices.parallel = None;
                    }
                }
            });

            let smartcard_box =
                editor.subsection(&page, "Смарт-карты (/smartcard:)", dv.smartcard_enabled);
            editor.f_opt_entry(
                &smartcard_box,
                "Фильтр устройств",
                "Перенаправлять карты, содержащие эти подстроки в имени",
                dv.smartcard.as_deref(),
                |p, v| p.devices.smartcard = v,
            );
            editor.register_setter({
                let b = smartcard_box.clone();
                move |p| {
                    p.devices.smartcard_enabled = b.is_sensitive();
                    if !b.is_sensitive() {
                        p.devices.smartcard = None;
                    }
                }
            });

            let usb = profile.devices.usb.clone().unwrap_or_default();
            let usb_box = editor.subsection(&page, "USB (/usb:)", profile.devices.usb.is_some());
            editor.f_switch(
                &usb_box,
                "Автоперенаправление",
                "Перенаправлять все подключённые USB-устройства (auto)",
                usb.auto_redirect,
                |p, v| {
                    p.devices
                        .usb
                        .get_or_insert_with(Default::default)
                        .auto_redirect = v
                },
            );
            editor.f_opt_entry(
                &usb_box,
                "Идентификаторы (id)",
                "vid:pid#…",
                usb.ids.as_deref(),
                |p, v| p.devices.usb.get_or_insert_with(Default::default).ids = v,
            );
            editor.f_opt_entry(
                &usb_box,
                "Адреса (addr)",
                "bus:addr#…",
                usb.addrs.as_deref(),
                |p, v| p.devices.usb.get_or_insert_with(Default::default).addrs = v,
            );
            editor.f_switch(
                &usb_box,
                "Отладка",
                "Подробный журнал USB-канала (dbg)",
                usb.debug,
                |p, v| p.devices.usb.get_or_insert_with(Default::default).debug = v,
            );
            editor.register_setter({
                let b = usb_box.clone();
                move |p| {
                    if !b.is_sensitive() {
                        p.devices.usb = None;
                    }
                }
            });

            editor.f_switch(
                &page,
                "SSH-агент",
                "Перенаправление локального SSH-агента (+ssh-agent)",
                dv.ssh_agent,
                |p, v| p.devices.ssh_agent = v,
            );

            editor.add_tab(&notebook, "Устройства", &page);
        }

        // ---- Вкладка «Сеть и безопасность» ----------------------------------------
        {
            let page = widgets::form_page();
            let n = &profile.network;

            widgets::section(&page, "Протокол безопасности");
            editor.f_combo(
                &page,
                "Протокол",
                "«Согласование» — выбор наилучшего общего протокола (/sec:)",
                &[
                    "Согласование (по умолчанию)",
                    "RDP (стандартный)",
                    "TLS",
                    "NLA (CredSSP)",
                    "EXT",
                    "AAD",
                ],
                match n.security_protocol {
                    Some(SecurityProtocol::Rdp) => 1,
                    Some(SecurityProtocol::Tls) => 2,
                    Some(SecurityProtocol::Nla) => 3,
                    Some(SecurityProtocol::Ext) => 4,
                    Some(SecurityProtocol::Aad) => 5,
                    _ => 0,
                },
                |p, i| {
                    p.network.security_protocol = match i {
                        1 => Some(SecurityProtocol::Rdp),
                        2 => Some(SecurityProtocol::Tls),
                        3 => Some(SecurityProtocol::Nla),
                        4 => Some(SecurityProtocol::Ext),
                        5 => Some(SecurityProtocol::Aad),
                        _ => None,
                    }
                },
            );

            widgets::section(&page, "Шлюз удалённых рабочих столов");
            let gw = n.gateway.clone().unwrap_or_default();
            let gw_enabled = n
                .gateway
                .as_ref()
                .map(|g| !g.host.is_empty())
                .unwrap_or(false);
            let gw_box = editor.subsection(&page, "Использовать шлюз (/gateway:)", gw_enabled);
            editor.f_entry(
                &gw_box,
                "Адрес шлюза",
                "gateway.corp.io",
                &gw.host,
                |p, v| p.network.gateway.get_or_insert_with(Default::default).host = v,
            );
            editor.f_spin_opt(
                &gw_box,
                "Порт шлюза",
                "0 — по умолчанию (443)",
                0.0,
                65535.0,
                1.0,
                gw.port.map(|v| v as f64),
                |p, v| {
                    p.network.gateway.get_or_insert_with(Default::default).port =
                        v.map(|x| x as u16)
                },
            );
            editor.f_opt_entry(
                &gw_box,
                "Пользователь",
                "",
                gw.username.as_deref(),
                |p, v| {
                    p.network
                        .gateway
                        .get_or_insert_with(Default::default)
                        .username = v
                },
            );
            editor.f_opt_entry(&gw_box, "Домен", "", gw.domain.as_deref(), |p, v| {
                p.network
                    .gateway
                    .get_or_insert_with(Default::default)
                    .domain = v
            });
            editor.f_password_row(
                &gw_box,
                "Пароль шлюза",
                gw.password.as_deref().unwrap_or(""),
                |p, v| {
                    p.network
                        .gateway
                        .get_or_insert_with(Default::default)
                        .password = v
                },
            );
            editor.f_combo(
                &gw_box,
                "Метод",
                "Не задан — выбор клиента",
                &[
                    "По умолчанию",
                    "Прямое (direct)",
                    "Автоопределение (detect)",
                ],
                match gw.usage_method.as_deref() {
                    Some("detect") => 2,
                    Some("direct") => 1,
                    _ => 0,
                },
                |p, i| {
                    p.network
                        .gateway
                        .get_or_insert_with(Default::default)
                        .usage_method = match i {
                        1 => Some("direct".into()),
                        2 => Some("detect".into()),
                        _ => None,
                    }
                },
            );
            editor.f_combo(
                &gw_box,
                "Тип",
                "Не задан — выбор клиента",
                &["По умолчанию", "HTTP", "RPC", "Авто"],
                match gw.gw_type.as_deref() {
                    Some("http") => 1,
                    Some("rpc") => 2,
                    Some("auto") => 3,
                    _ => 0,
                },
                |p, i| {
                    p.network
                        .gateway
                        .get_or_insert_with(Default::default)
                        .gw_type = match i {
                        1 => Some("http".into()),
                        2 => Some("rpc".into()),
                        3 => Some("auto".into()),
                        _ => None,
                    }
                },
            );
            editor.register_setter({
                let b = gw_box.clone();
                move |p| {
                    if !b.is_sensitive() {
                        p.network.gateway = None;
                    }
                }
            });

            widgets::section(&page, "Прокси");
            editor.f_opt_entry(
                &page,
                "Прокси-сервер",
                "http://user:pass@host:port или socks5://host:port",
                n.proxy.as_deref(),
                |p, v| p.network.proxy = v,
            );

            widgets::section(&page, "Сертификат сервера");
            editor.f_combo(
                &page,
                "Политика",
                "TOFU — принять при первом подключении и отвергать при изменении (как в SSH)",
                &[
                    "Стандартная (запрос)",
                    "TOFU (рекомендуется)",
                    "Игнорировать все проверки",
                    "Отвергать автоматически",
                    "Сверять по имени",
                ],
                match n.cert_policy {
                    CertPolicy::Tofu => 1,
                    CertPolicy::Ignore => 2,
                    CertPolicy::Deny => 3,
                    CertPolicy::Name => 4,
                    CertPolicy::Default => 0,
                },
                |p, i| {
                    p.network.cert_policy = match i {
                        1 => CertPolicy::Tofu,
                        2 => CertPolicy::Ignore,
                        3 => CertPolicy::Deny,
                        4 => CertPolicy::Name,
                        _ => CertPolicy::Default,
                    }
                },
            );
            editor.f_opt_entry(
                &page,
                "Имя сертификата",
                "Альтернативное имя для сверки",
                n.cert_name.as_deref(),
                |p, v| p.network.cert_name = v,
            );
            editor.f_opt_entry(
                &page,
                "Отпечаток",
                "Например sha256:aa:bb:…",
                n.cert_fingerprint.as_deref(),
                |p, v| p.network.cert_fingerprint = v,
            );

            widgets::section(&page, "TLS");
            editor.f_combo(
                &page,
                "Уровень безопасности",
                "0–5; ниже — для старых серверов (по умолчанию 1)",
                &["По умолчанию", "0", "1", "2", "3", "4", "5"],
                match n.tls_seclevel {
                    Some(level) if level <= 5 => level as usize + 1,
                    _ => 0,
                },
                |p, i| p.network.tls_seclevel = if i == 0 { None } else { Some((i - 1) as u8) },
            );
            editor.f_combo(
                &page,
                "Версия TLS",
                "Форсировать версию протокола для проблемных серверов",
                &[
                    "По умолчанию",
                    "SSL 3.0",
                    "TLS 1.0",
                    "TLS 1.1",
                    "TLS 1.2",
                    "TLS 1.3",
                ],
                match n.tls_enforce {
                    Some(TlsEnforce::Ssl3) => 1,
                    Some(TlsEnforce::V1_0) => 2,
                    Some(TlsEnforce::V1_1) => 3,
                    Some(TlsEnforce::V1_2) => 4,
                    Some(TlsEnforce::V1_3) => 5,
                    None => 0,
                },
                |p, i| {
                    p.network.tls_enforce = match i {
                        1 => Some(TlsEnforce::Ssl3),
                        2 => Some(TlsEnforce::V1_0),
                        3 => Some(TlsEnforce::V1_1),
                        4 => Some(TlsEnforce::V1_2),
                        5 => Some(TlsEnforce::V1_3),
                        _ => None,
                    }
                },
            );

            widgets::section(&page, "Надёжность");
            editor.f_switch(
                &page,
                "Автопереподключение",
                "+auto-reconnect",
                n.auto_reconnect,
                |p, v| p.network.auto_reconnect = v,
            );
            editor.f_spin_opt(
                &page,
                "Попыток переподключения",
                "0 — значение клиента по умолчанию",
                0.0,
                1000.0,
                1.0,
                n.auto_reconnect_max_retries.map(|v| v as f64),
                |p, v| p.network.auto_reconnect_max_retries = v.map(|x| x as u32),
            );
            editor.f_spin_opt(
                &page,
                "Таймаут, мс",
                "0 — по умолчанию; увеличьте для медленных каналов",
                0.0,
                60000.0,
                500.0,
                n.timeout.map(|v| v as f64),
                |p, v| p.network.timeout = v.map(|x| x as u64),
            );
            editor.f_combo(
                &page,
                "Версия IP",
                "Предпочтение при разрешении имени",
                &[
                    "По умолчанию",
                    "IPv4",
                    "IPv4 (принудительно)",
                    "IPv6",
                    "IPv6 (принудительно)",
                ],
                match n.ip_preference {
                    IpPreference::Ipv4 => 1,
                    IpPreference::Ipv4Force => 2,
                    IpPreference::Ipv6 => 3,
                    IpPreference::Ipv6Force => 4,
                    IpPreference::Default => 0,
                },
                |p, i| {
                    p.network.ip_preference = match i {
                        1 => IpPreference::Ipv4,
                        2 => IpPreference::Ipv4Force,
                        3 => IpPreference::Ipv6,
                        4 => IpPreference::Ipv6Force,
                        _ => IpPreference::Default,
                    }
                },
            );

            widgets::section(&page, "Аутентификация");
            editor.f_switch(
                &page,
                "Ограниченный администратор",
                "Режим restricted admin",
                n.restricted_admin,
                |p, v| p.network.restricted_admin = v,
            );
            editor.f_password_row(
                &page,
                "Pass-the-hash",
                n.pth.as_deref().unwrap_or(""),
                |p, v| p.network.pth = v.filter(|s| !s.is_empty()),
            );

            editor.add_tab(&notebook, "Сеть", &page);
        }

        // ---- Вкладка «Ввод и локаль» ------------------------------------------------
        {
            let page = widgets::form_page();
            let inp = &profile.input;

            widgets::section(&page, "Клавиатура");
            editor.f_opt_entry(&page, "Раскладка",
                "Hex-идентификатор, например 0x00000409 (список: xfreerdp3 /list:kbd). Имена FreeRDP 3 не принимает",
                inp.kbd_layout.as_deref(), |p, v| p.input.kbd_layout = v);
            editor.f_opt_entry(
                &page,
                "Язык",
                "Например 0x409",
                inp.kbd_lang.as_deref(),
                |p, v| p.input.kbd_lang = v,
            );
            editor.f_spin_opt(
                &page,
                "Функциональная клавиша",
                "0 — по умолчанию",
                0.0,
                255.0,
                1.0,
                inp.kbd_fn_key.map(|v| v as f64),
                |p, v| p.input.kbd_fn_key = v.map(|x| x as u32),
            );
            editor.f_spin_opt(
                &page,
                "Тип клавиатуры",
                "0 — по умолчанию",
                0.0,
                255.0,
                1.0,
                inp.kbd_type.map(|v| v as f64),
                |p, v| p.input.kbd_type = v.map(|x| x as u32),
            );
            editor.f_spin_opt(
                &page,
                "Подтип клавиатуры",
                "0 — по умолчанию",
                0.0,
                255.0,
                1.0,
                inp.kbd_subtype.map(|v| v as f64),
                |p, v| p.input.kbd_subtype = v.map(|x| x as u32),
            );
            editor.f_tri(&page, "Unicode-ввод", "", inp.kbd_unicode, |p, v| {
                p.input.kbd_unicode = v
            });

            widgets::section(&page, "Мышь");
            editor.f_tri(
                &page,
                "Относительные координаты",
                "Пересылать относительные перемещения",
                inp.mouse_relative,
                |p, v| p.input.mouse_relative = v,
            );
            editor.f_tri(
                &page,
                "Захват мыши",
                "Захватывать курсор в окне",
                inp.mouse_grab,
                |p, v| p.input.mouse_grab = v,
            );
            editor.f_tri(
                &page,
                "События движения",
                "",
                inp.mouse_motion,
                |p, v| p.input.mouse_motion = v,
            );
            editor.f_switch(
                &page,
                "Мультисенсорный ввод",
                "",
                inp.multitouch,
                |p, v| p.input.multitouch = v,
            );
            editor.f_switch(
                &page,
                "Жесты локально",
                "Обрабатывать мультитач локально",
                inp.gestures,
                |p, v| p.input.gestures = v,
            );
            editor.f_switch(
                &page,
                "Физические кнопки",
                "Передавать реальные кнопки указателя (+unmap-buttons)",
                inp.unmap_buttons,
                |p, v| p.input.unmap_buttons = v,
            );

            widgets::section(&page, "Прочее");
            editor.f_spin_opt(
                &page,
                "Не блокировать сессию",
                "Интервал в секундах; 0 — выключено",
                0.0,
                3600.0,
                30.0,
                inp.prevent_session_lock.map(|v| v as f64),
                |p, v| p.input.prevent_session_lock = v.map(|x| x as u32),
            );
            editor.f_opt_entry(
                &page,
                "Часовой пояс",
                "Имя из /list:timezones, например Russian Standard Time",
                inp.timezone.as_deref(),
                |p, v| p.input.timezone = v,
            );

            editor.add_tab(&notebook, "Ввод", &page);
        }

        // ---- Вкладка «Приложения» ----------------------------------------------------
        {
            let page = widgets::form_page();
            let ra = &profile.remote_app;

            widgets::section(&page, "Удалённое приложение (RemoteApp)");
            let app_box = editor.subsection(&page, "Запускать приложение (/app:)", ra.enabled);
            editor.f_opt_entry(
                &app_box,
                "Программа",
                "Путь на сервере или псевдоним ||alias",
                ra.program.as_deref(),
                |p, v| p.remote_app.program = v,
            );
            editor.f_opt_entry(
                &app_box,
                "Аргументы (cmd)",
                "",
                ra.cmd.as_deref(),
                |p, v| p.remote_app.cmd = v,
            );
            editor.f_opt_entry(
                &app_box,
                "Файл (file)",
                "",
                ra.file.as_deref(),
                |p, v| p.remote_app.file = v,
            );
            editor.f_opt_entry(&app_box, "GUID", "", ra.guid.as_deref(), |p, v| {
                p.remote_app.guid = v
            });
            editor.f_opt_entry(
                &app_box,
                "Значок",
                "Путь к файлу значка",
                ra.icon.as_deref(),
                |p, v| p.remote_app.icon = v,
            );
            editor.f_opt_entry(
                &app_box,
                "Имя",
                "Отображаемое имя",
                ra.name.as_deref(),
                |p, v| p.remote_app.name = v,
            );
            editor.f_opt_entry(
                &app_box,
                "Рабочий каталог",
                "",
                ra.workdir.as_deref(),
                |p, v| p.remote_app.workdir = v,
            );
            editor.f_tri(
                &app_box,
                "Скрыть полноэкранную кнопку",
                "",
                ra.hidef,
                |p, v| p.remote_app.hidef = v,
            );
            editor.register_setter({
                let b = app_box.clone();
                move |p| p.remote_app.enabled = b.is_sensitive()
            });

            widgets::section(&page, "Оболочка");
            editor.f_opt_entry(
                &page,
                "Альтернативная оболочка",
                "Запускается вместо explorer.exe (/shell:)",
                ra.shell.as_deref(),
                |p, v| p.remote_app.shell = v,
            );
            editor.f_opt_entry(
                &page,
                "Каталог оболочки",
                "",
                ra.shell_dir.as_deref(),
                |p, v| p.remote_app.shell_dir = v,
            );

            editor.add_tab(&notebook, "Приложения", &page);
        }

        // ---- Вкладка «Дополнительно» ---------------------------------------------------
        {
            let page = widgets::form_page();
            let misc = &profile.misc;

            widgets::section(&page, "Клиент");
            editor.f_switch(
                &page,
                "Консольная сессия",
                "Подключение к консоли сервера (+admin)",
                misc.admin_session,
                |p, v| p.misc.admin_session = v,
            );
            editor.f_opt_entry(
                &page,
                "Имя узла клиента",
                "Отправляется серверу (/client-hostname:)",
                misc.client_hostname.as_deref(),
                |p, v| p.misc.client_hostname = v,
            );
            editor.f_spin_opt(
                &page,
                "Номер сборки клиента",
                "0 — по умолчанию",
                0.0,
                65535.0,
                1.0,
                misc.client_build.map(|v| v as f64),
                |p, v| p.misc.client_build = v.map(|x| x as u32),
            );
            editor.f_opt_entry(
                &page,
                "Load balance info",
                "Информация для балансировщика",
                misc.load_balance_info.as_deref(),
                |p, v| p.misc.load_balance_info = v,
            );
            editor.f_combo(
                &page,
                "Уровень журнала",
                "Подробность журнала FreeRDP в окне подключения (/log-level:)",
                &[
                    "По умолчанию",
                    "OFF",
                    "FATAL",
                    "ERROR",
                    "WARN",
                    "INFO",
                    "DEBUG",
                    "TRACE",
                ],
                ["OFF", "FATAL", "ERROR", "WARN", "INFO", "DEBUG", "TRACE"]
                    .iter()
                    .position(|l| Some(*l) == misc.log_level.as_deref())
                    .map(|i| i + 1)
                    .unwrap_or(0),
                |p, i| {
                    p.misc.log_level = if i == 0 {
                        None
                    } else {
                        Some(
                            ["OFF", "FATAL", "ERROR", "WARN", "INFO", "DEBUG", "TRACE"][i - 1]
                                .into(),
                        )
                    }
                },
            );

            widgets::section(&page, "Дополнительные аргументы");
            let extra_label = gtk::Label::builder()
                .label("Произвольные аргументы xfreerdp — по одному в строке. Через них доступен весь функционал FreeRDP, для чего нет отдельных полей (например, /vmconnect:, /tune:, /azure:, /kerberos:, /rdp2tcp:).")
                .css_classes(["dim-label"])
                .halign(gtk::Align::Start)
                .wrap(true)
                .build();
            page.append(&extra_label);
            let extra_sw = gtk::ScrolledWindow::builder()
                .height_request(100)
                .hexpand(true)
                .build();
            extra_sw.set_child(Some(&editor.extra_args_view));
            page.append(&extra_sw);
            editor.register_setter({
                let view = editor.extra_args_view.clone();
                move |p| {
                    let buf = view.buffer();
                    p.extra_args = buf
                        .text(&buf.start_iter(), &buf.end_iter(), false)
                        .lines()
                        .map(|l| l.trim().to_string())
                        .filter(|l| !l.is_empty())
                        .collect();
                }
            });

            widgets::section(&page, "Предпросмотр команды");
            page.append(&editor.validation);
            let preview_sw = gtk::ScrolledWindow::builder()
                .height_request(120)
                .hexpand(true)
                .build();
            preview_sw.set_child(Some(&editor.preview));
            page.append(&preview_sw);
            let copy_btn = gtk::Button::with_label("Копировать команду");
            copy_btn.set_halign(gtk::Align::End);
            copy_btn.set_tooltip_text(Some(
                "Команда копируется с замаскированным паролем — для запуска вручную \
                 подставьте пароль сами",
            ));
            page.append(&copy_btn);
            {
                let setters = editor.setters.clone();
                let base = editor.base.clone();
                let binary = editor.binary_name.clone();
                let pw_entry = editor.password_entry.clone();
                copy_btn.connect_clicked(move |_| {
                    let mut p = base.clone();
                    for s in setters.borrow().iter() {
                        s(&mut p);
                    }
                    let pw = pw_entry.text().to_string();
                    let args = build_args_masked(
                        &p,
                        if pw.is_empty() {
                            None
                        } else {
                            Some(pw.as_str())
                        },
                        true,
                    );
                    let text = format!("{binary} {}", args.join(" "));
                    if let Some(display) = gtk::gdk::Display::default() {
                        display.clipboard().set_text(&text);
                    }
                });
            }

            editor.add_tab(&notebook, "Дополнительно", &page);
        }

        editor
    }

    // -----------------------------------------------------------------------
    // Соединение сигналов (после построения)
    // -----------------------------------------------------------------------

    fn wire(self: &Rc<Self>, on_save: Box<dyn Fn(SessionProfile) + 'static>) {
        let this = Rc::clone(self);

        // Кнопки заголовка.
        //
        // Ссылки на окно и на сам редактор — слабые: замыкания живут на
        // кнопках внутри окна, и сильные ссылки образовали бы цикл, из-за
        // которого окно и все виджеты никогда не освобождались бы.
        {
            let window_weak = this.window.downgrade();
            this.cancel_btn.connect_clicked(move |_| {
                if let Some(window) = window_weak.upgrade() {
                    window.destroy();
                }
            });
        }
        this.save_btn.connect_clicked({
            let this_weak = Rc::downgrade(&this);
            move |_| {
                if let Some(this) = this_weak.upgrade() {
                    this.save_and_close(on_save.as_ref());
                }
            }
        });

        // Чувствительность полей размера по выбранному режиму.
        {
            let mode = this.size_mode.clone();
            let w = this.width_spin.clone();
            let h = this.height_spin.clone();
            let pc = this.percent_spin.clone();
            let update = move || {
                let m = mode.selected();
                w.set_sensitive(matches!(m, 2 | 3));
                h.set_sensitive(matches!(m, 2 | 3));
                pc.set_sensitive(m == 4);
            };
            update();
            this.size_mode.connect_selected_notify({
                let hook = this.update_hook.clone();
                let update = update;
                move |_| {
                    update();
                    editor_fire_hook(&hook);
                }
            });
        }

        // Обновление предпросмотра при изменении спец-полей.
        this.password_entry.connect_changed({
            let hook = this.update_hook.clone();
            move |_| editor_fire_hook(&hook)
        });
        this.width_spin.connect_value_changed({
            let hook = this.update_hook.clone();
            move |_| editor_fire_hook(&hook)
        });
        this.height_spin.connect_value_changed({
            let hook = this.update_hook.clone();
            move |_| editor_fire_hook(&hook)
        });
        this.percent_spin.connect_value_changed({
            let hook = this.update_hook.clone();
            move |_| editor_fire_hook(&hook)
        });
        this.extra_args_view.buffer().connect_changed({
            let hook = this.update_hook.clone();
            move |_| editor_fire_hook(&hook)
        });

        // Хук обновления предпросмотра.
        let setters = this.setters.clone();
        let base = this.base.clone();
        let preview = this.preview.clone();
        let binary = this.binary_name.clone();
        let pw_entry = this.password_entry.clone();
        let validation = this.validation.clone();
        *this.update_hook.borrow_mut() = Some(Box::new(move || {
            let mut p = base.clone();
            for s in setters.borrow().iter() {
                s(&mut p);
            }
            let pw = pw_entry.text().to_string();
            let args = build_args_masked(
                &p,
                if pw.is_empty() {
                    None
                } else {
                    Some(pw.as_str())
                },
                true,
            );
            preview
                .buffer()
                .set_text(&format!("{binary} {}", args.join(" ")));

            // Живая проверка: ошибки блокируют сохранение и подключение.
            let problems = validate_profile(&p, None);
            if problems.is_empty() {
                validation.set_text("");
                validation.set_visible(false);
            } else {
                let text = problems
                    .iter()
                    .map(|problem| problem.render())
                    .collect::<Vec<_>>()
                    .join("\n");
                validation.set_text(&text);
                validation.set_visible(true);
            }
        }));
        editor_fire_hook(&this.update_hook);
    }

    /// Собирает профиль из всех полей.
    fn collect(&self) -> SessionProfile {
        let mut p = self.base.clone();
        for s in self.setters.borrow().iter() {
            s(&mut p);
        }
        p
    }

    /// Собирает профиль из полей и проверяет значения.
    ///
    /// Ошибки блокируют сохранение (FreeRDP отверг бы всю командную строку),
    /// предупреждения — нет.
    fn collect_checked(&self) -> Result<SessionProfile, Vec<ProfileProblem>> {
        let p = self.collect();
        let fatal: Vec<ProfileProblem> = errors(&validate_profile(&p, None))
            .into_iter()
            .cloned()
            .collect();
        if fatal.is_empty() { Ok(p) } else { Err(fatal) }
    }

    /// Проверяет профиль и сохраняет: пароль — в выбранное хранилище,
    /// профиль — через обратный вызов on_save.
    fn save_and_close(&self, on_save: &dyn Fn(SessionProfile)) {
        let mut p = match self.collect_checked() {
            Ok(p) => p,
            Err(fatal) => {
                let text = fatal
                    .iter()
                    .map(|problem| problem.render())
                    .collect::<Vec<_>>()
                    .join("\n");
                widgets::error_dialog(
                    Some(&self.window),
                    "Проверьте параметры сессии",
                    &format!("{text}\n\nИсправьте значения и сохраните ещё раз."),
                );
                return;
            }
        };
        let pw_text = self.password_entry.text().to_string();

        // Пароль согласно выбранному режиму хранения.
        match p.password_storage {
            PasswordStorage::SystemKeyring => {
                let result = if pw_text.is_empty() {
                    store::delete_password_from_keyring(&p.id);
                    Ok(())
                } else {
                    store::save_password_to_keyring(&p.id, &pw_text)
                };
                if let Err(e) = result {
                    widgets::error_dialog(
                        Some(&self.window),
                        "Хранилище ключей недоступно",
                        &format!(
                            "Пароль не сохранён: {e}\n\nВыберите другой способ хранения пароля."
                        ),
                    );
                    return;
                }
                p.password = None; // в файл сессий пароль не пишем
            }
            PasswordStorage::ConfigFile => {
                // Пароль уходит в файл — запись в хранилище ключей больше не нужна.
                store::delete_password_from_keyring(&p.id);
                p.password = if pw_text.is_empty() {
                    None
                } else {
                    Some(pw_text)
                };
            }
            PasswordStorage::DoNotSave => {
                store::delete_password_from_keyring(&p.id);
                p.password = None;
            }
        }

        on_save(p);
        self.window.destroy();
        // Если окно не было показано, ::unrealize не придёт — отпускаем
        // сильную ссылку явно, чтобы не оставлять цикл.
        self.release();
    }

    // -----------------------------------------------------------------------
    // Методы построения полей формы
    // -----------------------------------------------------------------------

    fn add_tab(&self, notebook: &gtk::Notebook, title: &str, page: &gtk::Box) {
        let label = gtk::Label::new(Some(title));
        let sw = gtk::ScrolledWindow::builder()
            .hscrollbar_policy(gtk::PolicyType::Never)
            .vexpand(true)
            .build();
        sw.set_child(Some(page));
        notebook.append_page(&sw, Some(&label));
    }

    fn register_setter(&self, setter: impl Fn(&mut SessionProfile) + 'static) {
        self.setters.borrow_mut().push(Box::new(setter));
    }

    /// Подсекция с выключателем, управляющим чувствительностью содержимого.
    fn subsection(&self, parent: &gtk::Box, title: &str, enabled: bool) -> gtk::Box {
        let switch = widgets::switch(enabled);
        parent.append(&widgets::row_for(parent, title, &switch, None));
        let sub = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(8)
            .margin_start(widgets::SUBSECTION_INDENT)
            .sensitive(enabled)
            .build();
        // Класс нужен строкам формы: по нему они сужают колонку подписи,
        // чтобы поля подсекции остались в общей колонке элементов.
        sub.add_css_class(widgets::SUBSECTION_CLASS);
        parent.append(&sub);
        switch.connect_state_set({
            let sub = sub.clone();
            move |_, state| {
                sub.set_sensitive(state);
                glib::Propagation::Proceed
            }
        });
        switch.connect_state_set({
            let hook = self.update_hook.clone();
            move |_, _| {
                editor_fire_hook(&hook);
                glib::Propagation::Proceed
            }
        });
        sub
    }

    fn f_entry(
        &self,
        parent: &gtk::Box,
        label: &str,
        ph: &str,
        init: &str,
        set: impl Fn(&mut SessionProfile, String) + 'static,
    ) {
        let e = widgets::entry(ph, init);
        parent.append(&widgets::row_for(parent, label, &e, None));
        e.connect_changed({
            let hook = self.update_hook.clone();
            move |_| editor_fire_hook(&hook)
        });
        self.register_setter({
            let e = e.clone();
            move |p| set(p, e.text().to_string())
        });
    }

    fn f_opt_entry(
        &self,
        parent: &gtk::Box,
        label: &str,
        ph: &str,
        init: Option<&str>,
        set: impl Fn(&mut SessionProfile, Option<String>) + 'static,
    ) {
        let e = widgets::entry(ph, init.unwrap_or(""));
        parent.append(&widgets::row_for(parent, label, &e, None));
        e.connect_changed({
            let hook = self.update_hook.clone();
            move |_| editor_fire_hook(&hook)
        });
        self.register_setter({
            let e = e.clone();
            move |p| {
                let t = e.text().to_string();
                let v = if t.trim().is_empty() { None } else { Some(t) };
                set(p, v);
            }
        });
    }

    fn f_password_row(
        &self,
        parent: &gtk::Box,
        label: &str,
        init: &str,
        set: impl Fn(&mut SessionProfile, Option<String>) + 'static,
    ) {
        let e = widgets::password_entry(init);
        parent.append(&widgets::row_for(parent, label, &e, None));
        e.connect_changed({
            let hook = self.update_hook.clone();
            move |_| editor_fire_hook(&hook)
        });
        self.register_setter({
            let e = e.clone();
            move |p| {
                let t = e.text().to_string();
                set(p, if t.trim().is_empty() { None } else { Some(t) });
            }
        });
    }

    fn f_switch(
        &self,
        parent: &gtk::Box,
        label: &str,
        tip: &str,
        init: bool,
        set: impl Fn(&mut SessionProfile, bool) + 'static,
    ) {
        let s = widgets::switch(init);
        let tip = if tip.is_empty() { None } else { Some(tip) };
        parent.append(&widgets::row_for(parent, label, &s, tip));
        s.connect_state_set({
            let hook = self.update_hook.clone();
            move |_, _| {
                editor_fire_hook(&hook);
                glib::Propagation::Proceed
            }
        });
        self.register_setter({
            let s = s.clone();
            move |p| set(p, s.is_active())
        });
    }

    fn f_tri(
        &self,
        parent: &gtk::Box,
        label: &str,
        tip: &str,
        init: Option<bool>,
        set: impl Fn(&mut SessionProfile, Option<bool>) + 'static,
    ) {
        let c = widgets::tri_combo(init);
        let tip = if tip.is_empty() { None } else { Some(tip) };
        parent.append(&widgets::row_for(parent, label, &c, tip));
        c.connect_selected_notify({
            let hook = self.update_hook.clone();
            move |_| editor_fire_hook(&hook)
        });
        self.register_setter({
            let c = c.clone();
            move |p| set(p, widgets::tri_value(&c))
        });
    }

    fn f_combo(
        &self,
        parent: &gtk::Box,
        label: &str,
        tip: &str,
        options: &[&str],
        active: usize,
        set: impl Fn(&mut SessionProfile, usize) + 'static,
    ) {
        let c = widgets::combo(options, active);
        let tip = if tip.is_empty() { None } else { Some(tip) };
        parent.append(&widgets::row_for(parent, label, &c, tip));
        c.connect_selected_notify({
            let hook = self.update_hook.clone();
            move |_| editor_fire_hook(&hook)
        });
        self.register_setter({
            let c = c.clone();
            move |p| set(p, c.selected() as usize)
        });
    }

    // Параметров столько же, сколько у соседних f_combo/f_tri/f_switch:
    // подпись, подсказка, диапазон и сеттер значения.
    #[allow(clippy::too_many_arguments)]
    fn f_spin_opt(
        &self,
        parent: &gtk::Box,
        label: &str,
        tip: &str,
        min: f64,
        max: f64,
        step: f64,
        init: Option<f64>,
        set: impl Fn(&mut SessionProfile, Option<i64>) + 'static,
    ) {
        let s = widgets::spin(init.unwrap_or(0.0), min, max, step);
        let tip = if tip.is_empty() { None } else { Some(tip) };
        parent.append(&widgets::row_for(parent, label, &s, tip));
        s.connect_value_changed({
            let hook = self.update_hook.clone();
            move |_| editor_fire_hook(&hook)
        });
        self.register_setter({
            let s = s.clone();
            move |p| {
                let v = s.value() as i64;
                set(p, if v == 0 { None } else { Some(v) })
            }
        });
    }

    /// Секция редактирования перенаправляемых каталогов (/drive:).
    fn build_drives_section(&self, page: &gtk::Box, profile: &SessionProfile) {
        page.append(&self.drives_box);

        let add_btn = gtk::Button::with_label("Добавить каталог");
        add_btn.set_halign(gtk::Align::Start);
        page.append(&add_btn);

        for drive in &profile.devices.drives {
            self.add_drive_row(&drive.name, &drive.path);
        }

        let list = self.drives_box.clone();
        let hook = self.update_hook.clone();
        add_btn.connect_clicked(move |_| {
            add_drive_row(&list, &hook, "", "");
        });

        self.register_setter({
            let list = self.drives_box.clone();
            move |p| {
                p.devices.drives = collect_drives(&list);
            }
        });
    }

    fn add_drive_row(&self, name: &str, path: &str) {
        add_drive_row(&self.drives_box, &self.update_hook, name, path);
    }
}

/// Вызывает хук обновления предпросмотра (если установлен).
fn editor_fire_hook(hook: &UpdateHook) {
    if let Some(f) = hook.borrow().as_ref() {
        f();
    }
}

/// Добавляет строку редактора каталогов.
fn add_drive_row(list: &gtk::ListBox, hook: &UpdateHook, name: &str, path: &str) {
    let name_e = widgets::entry("Имя", name);
    name_e.set_width_request(130);
    let path_e = widgets::entry("Локальный путь", path);
    path_e.set_hexpand(true);

    let folder_btn = gtk::Button::builder()
        .icon_name("folder-open-symbolic")
        .tooltip_text("Выбрать каталог")
        .build();
    {
        let path_e = path_e.clone();
        folder_btn.connect_clicked(move |btn| {
            let dialog = gtk::FileDialog::new();
            let path_e = path_e.clone();
            dialog.select_folder(
                btn.root().and_downcast_ref::<gtk::Window>(),
                None::<&gtk::gio::Cancellable>,
                move |res| {
                    if let Ok(file) = res
                        && let Some(p) = file.path()
                    {
                        path_e.set_text(p.display().to_string().as_str());
                    }
                },
            );
        });
    }

    let remove_btn = gtk::Button::builder()
        .icon_name("user-trash-symbolic")
        .tooltip_text("Убрать каталог")
        .build();

    let row_box = gtk::Box::builder()
        .orientation(gtk::Orientation::Horizontal)
        .spacing(6)
        .margin_start(6)
        .margin_end(6)
        .margin_top(6)
        .margin_bottom(6)
        .build();
    row_box.append(&name_e);
    row_box.append(&path_e);
    row_box.append(&folder_btn);
    row_box.append(&remove_btn);
    let row = gtk::ListBoxRow::builder().child(&row_box).build();
    list.append(&row);

    name_e.connect_changed({
        let hook = hook.clone();
        move |_| editor_fire_hook(&hook)
    });
    path_e.connect_changed({
        let hook = hook.clone();
        move |_| editor_fire_hook(&hook)
    });

    remove_btn.connect_clicked({
        let list = list.clone();
        let hook = hook.clone();
        move |_| {
            list.remove(&row);
            editor_fire_hook(&hook);
        }
    });
}

/// Собирает список каталогов из строк списка.
fn collect_drives(list: &gtk::ListBox) -> Vec<DriveShare> {
    let mut result = Vec::new();
    let children = list.observe_children();
    for i in 0..children.n_items() {
        let Some(row) = children.item(i).and_downcast::<gtk::ListBoxRow>() else {
            continue;
        };
        let Some(box_) = row.child().and_downcast::<gtk::Box>() else {
            continue;
        };
        let Some(name_e) = box_.first_child().and_downcast::<gtk::Entry>() else {
            continue;
        };
        let Some(path_e) = name_e.next_sibling().and_downcast::<gtk::Entry>() else {
            continue;
        };
        let name = name_e.text().trim().to_string();
        let path = path_e.text().trim().to_string();
        if !name.is_empty() && !path.is_empty() {
            result.push(DriveShare { name, path });
        }
    }
    result
}

// ---------------------------------------------------------------------------
// Комбинации «направление» для буфера обмена
// ---------------------------------------------------------------------------

fn combo_dir(d: Option<Direction>) -> usize {
    match d {
        Some(Direction::All) => 1,
        Some(Direction::Local) => 2,
        Some(Direction::Remote) => 3,
        Some(Direction::Off) => 4,
        None => 0,
    }
}

fn combo_dir_setter() -> impl Fn(&mut SessionProfile, usize) + 'static {
    |p, i| {
        p.devices.clipboard_direction = match i {
            1 => Some(Direction::All),
            2 => Some(Direction::Local),
            3 => Some(Direction::Remote),
            4 => Some(Direction::Off),
            _ => None,
        }
    }
}

fn combo_dir_files_setter() -> impl Fn(&mut SessionProfile, usize) + 'static {
    |p, i| {
        p.devices.clipboard_files = match i {
            1 => Some(Direction::All),
            2 => Some(Direction::Local),
            3 => Some(Direction::Remote),
            4 => Some(Direction::Off),
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::args::Severity;

    /// Проверяет весь путь сохранения профиля из редактора.
    ///
    /// Всё в одном тесте: GTK инициализируется только из одного потока,
    /// а cargo запускает каждый тест в отдельном потоке. Без дисплея тест
    /// просто пропускается.
    #[test]
    fn editor_save_flow() {
        if gtk::init().is_err() {
            eprintln!("нет дисплея — тест пропущен");
            return;
        }
        let parent = gtk::Window::new();
        let build = |profile: SessionProfile| -> Rc<Editor> {
            Rc::new(Editor::build(
                &parent,
                profile,
                Vec::new(),
                "xfreerdp3".into(),
            ))
        };

        // 1. Пустое название — ошибка, сохранение блокируется.
        let mut profile = SessionProfile::new("");
        profile.host = "rdp.example.com".into();
        let editor = build(profile);
        let problems = editor.collect_checked().unwrap_err();
        assert!(
            problems.iter().any(|p| p.field == "Название"),
            "{:?}",
            problems.iter().map(|p| p.render()).collect::<Vec<_>>()
        );

        // 2. Значение, которое FreeRDP отвергнет целиком.
        let mut profile = SessionProfile::new("bad");
        profile.host = "rdp.example.com".into();
        profile.input.kbd_layout = Some("us".into());
        let editor = build(profile);
        let problems = editor.collect_checked().unwrap_err();
        assert_eq!(problems.len(), 1, "{problems:?}");
        assert_eq!(problems[0].severity, Severity::Error);
        assert_eq!(problems[0].field, "Раскладка клавиатуры");

        // 3. Значение, которого нет в списке редактора, нормализуется при сборе.
        let mut profile = SessionProfile::new("scaled");
        profile.host = "rdp.example.com".into();
        profile.display.scale = Some(200);
        let editor = build(profile);
        let collected = editor
            .collect_checked()
            .expect("после нормализации профиль валиден");
        assert_eq!(
            collected.display.scale, None,
            "редактор не умеет показать 200% — значение сбрасывается"
        );

        // 4. Корректный профиль собирается как есть.
        let mut profile = SessionProfile::new("valid");
        profile.host = "rdp.example.com".into();
        profile.display.scale = Some(140);
        let editor = build(profile);
        let collected = editor
            .collect_checked()
            .expect("профиль должен быть валиден");
        assert_eq!(collected.name, "valid");
        assert_eq!(collected.display.scale, Some(140));

        // 5. Сохранение: пароль уходит в профиль только в режиме «файл».
        let mut profile = SessionProfile::new("save");
        profile.host = "rdp.example.com".into();
        profile.password_storage = PasswordStorage::ConfigFile;
        let editor = build(profile);
        // Сеттеры читают значения виджетов при сборе профиля.
        editor.password_entry.set_text("secret");

        let saved: Rc<RefCell<Option<SessionProfile>>> = Rc::new(RefCell::new(None));
        {
            let saved = saved.clone();
            editor.save_and_close(&move |p| *saved.borrow_mut() = Some(p));
        }
        let saved = saved.borrow().clone().expect("on_save должен быть вызван");
        assert_eq!(saved.name, "save");
        assert_eq!(saved.password.as_deref(), Some("secret"));
        assert_eq!(saved.password_storage, PasswordStorage::ConfigFile);

        // 6. Кнопка «Сохранить» и время жизни редактора.
        //
        // В Editor::open сильную ссылку на редактор держит окно (keep-alive),
        // а обработчики кнопок — только слабые. Проверяем именно клик по
        // кнопке: если владельца нет, редактор освободится и клик будет
        // молча проигнорирован.
        let parent = gtk::Window::new();
        let mut profile = SessionProfile::new("by-button");
        profile.host = "rdp.example.com".into();
        let editor = Rc::new(Editor::build(
            &parent,
            profile,
            Vec::new(),
            "xfreerdp3".into(),
        ));
        let saved_by_button: Rc<RefCell<Option<SessionProfile>>> = Rc::new(RefCell::new(None));
        {
            let saved = saved_by_button.clone();
            Editor::wire(&editor, Box::new(move |p| *saved.borrow_mut() = Some(p)));
        }
        editor.hold_alive(); // так же, как в Editor::open
        let save_btn = editor.save_btn.clone();
        let weak = Rc::downgrade(&editor);
        // Editor::open сам ссылку не хранит — роняем её, как это делает он.
        drop(editor);
        assert!(
            weak.upgrade().is_some(),
            "редактор должен жить, пока живо окно"
        );
        save_btn.emit_clicked();
        assert!(
            saved_by_button.borrow().is_some(),
            "клик по «Сохранить» должен сохранять профиль"
        );
        // Цикл «окно → keep-alive → редактор → окно» разрывается при закрытии:
        // иначе редактор и всё дерево виджетов оставались бы в памяти.
        assert!(
            weak.upgrade().is_none(),
            "после закрытия окна редактор должен освобождаться"
        );
    }
}
