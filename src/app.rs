//! Главное окно приложения: список сохранённых сессий, быстрое подключение,
//! импорт из командной строки, настройки.

use std::cell::RefCell;
use std::rc::Rc;

use gtk::gio;
use gtk::glib;
use gtk::prelude::*;

use crate::args::{Severity, errors, parse_command, validate_profile};
use crate::connect::{self, ConnectionEvents, SpawnedConnection};
use crate::editor::Editor;
use crate::model::{GfxCodec, PasswordStorage, SessionProfile};
use crate::store;
use crate::widgets;

/// Запрос из командной строки, применяемый после появления окна.
#[derive(Debug, Clone, Default)]
pub struct Startup {
    /// `--connect <id|host>`.
    pub target: Option<String>,
    /// `--new-session`.
    pub new_session: bool,
}

/// Состояние приложения: окно, список сессий и активные подключения.
pub struct App {
    window: gtk::ApplicationWindow,
    sessions: RefCell<Vec<SessionProfile>>,
    connections: RefCell<Vec<SpawnedConnection>>,
    list: gtk::ListBox,
    /// Идентификаторы профилей, отображаемых в списке (в порядке строк).
    /// Идентификаторы профилей по строкам списка (`None` — заголовок группы).
    row_ids: RefCell<Vec<Option<String>>>,
    subtitle: gtk::Label,
    filter: RefCell<String>,
    settings: RefCell<store::Settings>,
    /// Ошибка загрузки сессий (показывается после открытия окна).
    load_error: RefCell<Option<String>>,
    /// Свёрнутые группы (пустая строка — «Без группы»).
    collapsed: RefCell<std::collections::BTreeSet<String>>,
    /// Состояние значка в области уведомлений.
    tray_state: std::cell::Cell<TrayState>,
    /// Идёт настоящий выход (а не сворачивание в трей).
    quitting: std::cell::Cell<bool>,
}

/// Состояние значка в области уведомлений.
///
/// `Failed` запоминается до конца работы: повторные попытки регистрации
/// только подвешивали бы закрытие окна (а `Pending` не даёт запустить
/// вторую попытку, пока первая не завершилась).
#[derive(Clone, Copy, PartialEq, Eq)]
enum TrayState {
    Idle,
    Pending,
    Installed,
    Failed,
}

/// Асинхронно ждёт результат из `std::sync::mpsc`, не блокируя поток GTK:
/// канал опрашивается таймером (минимум 1 мс, интервал округляется вверх).
async fn wait_recv<T>(rx: std::sync::mpsc::Receiver<T>) -> Result<T, ()> {
    loop {
        match rx.try_recv() {
            Ok(value) => return Ok(value),
            Err(std::sync::mpsc::TryRecvError::Disconnected) => return Err(()),
            Err(std::sync::mpsc::TryRecvError::Empty) => {}
        }
        glib::timeout_future_milliseconds(50).await;
    }
}

impl App {
    /// Создаёт главное окно. Возвращает управление после `present()`.
    pub fn new(app: &gtk::Application) -> Rc<App> {
        let window = gtk::ApplicationWindow::builder()
            .title("RustDP")
            .application(app)
            .default_width(760)
            .default_height(540)
            // Имя совпадает с иконкой из пакета (hicolor/apps/rustdp.png).
            .icon_name("rustdp")
            .build();

        // --- Заголовок -------------------------------------------------------
        let header = gtk::HeaderBar::new();

        let title_box = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .valign(gtk::Align::Center)
            .build();
        let title = gtk::Label::builder()
            .label("RustDP")
            .css_classes(["title-4"])
            .build();
        let subtitle = gtk::Label::builder()
            .label("")
            .css_classes(["dim-label", "caption"])
            .build();
        title_box.append(&title);
        title_box.append(&subtitle);
        header.set_title_widget(Some(&title_box));

        let new_btn = gtk::Button::builder()
            .label("Новая сессия")
            .icon_name("list-add-symbolic")
            .css_classes(["suggested-action"])
            .build();
        header.pack_start(&new_btn);

        let menu = gio::Menu::new();
        let import_item = gio::MenuItem::new(Some("Импорт из командной строки"), None);
        import_item.set_action_and_target_value(Some("app.import"), None);
        menu.append_item(&import_item);
        let settings_item = gio::MenuItem::new(Some("Настройки"), None);
        settings_item.set_action_and_target_value(Some("app.settings"), None);
        menu.append_item(&settings_item);
        let quit_item = gio::MenuItem::new(Some("Выход"), None);
        quit_item.set_action_and_target_value(Some("app.quit"), None);
        menu.append_item(&quit_item);
        let about_item = gio::MenuItem::new(Some("О приложении"), None);
        about_item.set_action_and_target_value(Some("app.about"), None);
        menu.append_item(&about_item);
        let menu_btn = gtk::MenuButton::builder()
            .icon_name("open-menu-symbolic")
            .tooltip_text("Меню приложения")
            .menu_model(&menu)
            .build();
        header.pack_end(&menu_btn);

        let search = gtk::SearchEntry::builder()
            .placeholder_text("Поиск…")
            .width_request(200)
            // Не растягиваемся на всю высоту заголовка: в темах с высоким
            // headerbar поле поиска иначе выше остальных полей ввода.
            .valign(gtk::Align::Center)
            .build();
        header.pack_end(&search);

        window.set_titlebar(Some(&header));

        // --- Содержимое --------------------------------------------------------
        let content = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .build();

        // Панель быстрого подключения.
        let quick = gtk::Box::builder()
            .orientation(gtk::Orientation::Horizontal)
            .spacing(8)
            .margin_top(8)
            .margin_bottom(8)
            .margin_start(12)
            .margin_end(12)
            .build();
        let qc_host = widgets::entry("Адрес сервера", "");
        qc_host.set_hexpand(true);
        qc_host.set_activates_default(true);
        let qc_user = widgets::entry("Пользователь", "");
        qc_user.set_width_request(180);
        let qc_btn = gtk::Button::builder()
            .label("Подключиться")
            .icon_name("media-playback-start-symbolic")
            .css_classes(["suggested-action"])
            .build();
        qc_btn.set_receives_default(true);
        quick.append(&qc_host);
        quick.append(&qc_user);
        quick.append(&qc_btn);
        let qc_hint = gtk::Label::builder()
            .label("Подключение без сохранения сессии")
            .css_classes(["dim-label", "caption"])
            .halign(gtk::Align::Start)
            .margin_start(12)
            .margin_bottom(4)
            .build();
        content.append(&quick);
        content.append(&qc_hint);
        content.append(&gtk::Separator::new(gtk::Orientation::Horizontal));

        // Список сессий.
        let list = gtk::ListBox::new();
        list.set_selection_mode(gtk::SelectionMode::None);
        list.set_css_classes(&["background"]);
        list.set_placeholder(Some(&empty_placeholder()));
        let list_sw = gtk::ScrolledWindow::builder()
            .vexpand(true)
            .hscrollbar_policy(gtk::PolicyType::Never)
            .build();
        list_sw.set_child(Some(&list));
        content.append(&list_sw);
        window.set_child(Some(&content));

        // --- Данные -------------------------------------------------------------
        let (sessions, load_error) = match store::load_sessions() {
            Ok(s) => (s, None),
            Err(e) => (Vec::new(), Some(e)),
        };
        let settings = store::load_settings();
        let collapsed: std::collections::BTreeSet<String> =
            settings.collapsed_groups.iter().cloned().collect();

        let this = Rc::new(App {
            window: window.clone(),
            sessions: RefCell::new(sessions),
            connections: RefCell::new(Vec::new()),
            list: list.clone(),
            row_ids: RefCell::new(Vec::new()),
            subtitle: subtitle.clone(),
            filter: RefCell::new(String::new()),
            settings: RefCell::new(settings),
            load_error: RefCell::new(load_error),
            collapsed: RefCell::new(collapsed),
            tray_state: std::cell::Cell::new(TrayState::Idle),
            quitting: std::cell::Cell::new(false),
        });

        register_actions(&this);
        register_menu_actions(&this, app);

        // Новая сессия.
        {
            let this = this.clone();
            new_btn.connect_clicked(move |_| this.new_session());
        }

        // Поиск: пересобираем список по фильтру.
        {
            let this = this.clone();
            search.connect_search_changed(move |e| {
                *this.filter.borrow_mut() = e.text().to_lowercase();
                this.refresh();
            });
        }

        // Двойной щелчок по строке — подключение.
        {
            let this = this.clone();
            list.connect_row_activated(move |_, row| {
                let idx = row.index() as usize;
                // Заимствование снимаем до connect_profile: тот может
                // синхронно вызвать refresh(), который берёт row_ids
                // изменяемо (иначе — паника RefCell).
                let id = this.row_ids.borrow().get(idx).cloned().flatten();
                if let Some(id) = id {
                    this.connect_profile(&id);
                }
            });
        }

        // Быстрое подключение.
        {
            let this = this.clone();
            let host = qc_host.clone();
            let user = qc_user.clone();
            let go = move || {
                let host_text = host.text().trim().to_string();
                if host_text.is_empty() {
                    widgets::error_dialog(
                        Some(&this.window),
                        "Не указан адрес",
                        "Введите адрес сервера в поле быстрого подключения.",
                    );
                    return;
                }
                let mut p = SessionProfile::new(&host_text);
                p.host = host_text;
                let user_text = user.text().trim().to_string();
                if !user_text.is_empty() {
                    p.username = Some(user_text);
                }
                this.launch(p, None, false);
            };
            {
                let go = go.clone();
                qc_btn.connect_clicked(move |_| go());
            }
            {
                let go = go.clone();
                qc_host.connect_activate(move |_| go());
            }
            {
                let go = go.clone();
                qc_user.connect_activate(move |_| go());
            }
        }

        // Выход с активными подключениями.
        {
            let this = this.clone();
            window.connect_close_request(move |win| {
                let running = this.running_connections();
                let confirm = this.settings.borrow().confirm_quit_active;

                // По умолчанию «Закрыть» прячет окно в трей; настоящий выход —
                // через меню «Выход» или с выключенной настройкой.
                if !this.quitting.get() && this.settings.borrow().close_to_tray {
                    if running > 0 && confirm {
                        // Сворачивание не завершает сеансы, но предупредить
                        // нужно: иначе окно исчезает, а подключения остаются
                        // работать без ведома пользователя.
                        let this = this.clone();
                        let win = win.clone();
                        widgets::confirm_dialog(
                            Some(&win),
                            "Есть активные подключения",
                            &format!(
                                "Активных подключений: {running}. Свернуть окно в трей, \
                                 оставив их работать, или остановить?"
                            ),
                            &["Отмена", "Свернуть в трей", "Остановить и свернуть"],
                            0,
                            move |choice| match choice {
                                1 | 2 => {
                                    // Диалог мог открыться из меню «Выход»:
                                    // отмена или сворачивание отменяют и сам
                                    // выход, иначе следующий «Закрыть» ушёл бы
                                    // в настоящий выход без предупреждения.
                                    this.quitting.set(false);
                                    if choice == 2 {
                                        for c in this.connections.borrow().iter() {
                                            c.stop();
                                        }
                                    }
                                    this.hide_to_tray();
                                }
                                _ => {
                                    this.quitting.set(false);
                                }
                            },
                        );
                        return glib::Propagation::Stop;
                    }
                    if this.hide_to_tray() {
                        return glib::Propagation::Stop;
                    }
                }

                if running == 0 || !confirm {
                    return glib::Propagation::Proceed;
                }
                let this = this.clone();
                let win = win.clone();
                let win_destroy = win.clone();
                widgets::confirm_dialog(
                    Some(&win),
                    "Есть активные подключения",
                    &format!(
                        "Активных подключений: {running}. Остановить их перед выходом? \
                         Сеансы, оставленные в фоне, продолжат работать после закрытия окна."
                    ),
                    &["Отмена", "Выйти, не останавливая", "Остановить и выйти"],
                    0,
                    move |choice| match choice {
                        1 => win_destroy.destroy(),
                        2 => {
                            for c in this.connections.borrow().iter() {
                                c.stop();
                            }
                            win_destroy.destroy();
                        }
                        _ => {}
                    },
                );
                glib::Propagation::Stop
            });
        }

        this.refresh();
        window.present();

        // Ошибку загрузки показываем после отображения окна.
        if let Some(err) = this.load_error.borrow().clone() {
            widgets::error_dialog(
                Some(&this.window),
                "Не удалось загрузить сохранённые сессии",
                &format!(
                    "{err}\n\nПроверьте файл {}.",
                    store::sessions_path().display()
                ),
            );
        }

        this
    }

    // -----------------------------------------------------------------------
    // Список сессий
    // -----------------------------------------------------------------------

    /// Пересобирает список с учётом поискового фильтра.
    fn refresh(self: &Rc<Self>) {
        while let Some(child) = self.list.first_child() {
            self.list.remove(&child);
        }
        let mut row_ids: Vec<Option<String>> = Vec::new();
        let filter = self.filter.borrow().clone();
        {
            let sessions = self.sessions.borrow();
            let connections = self.connections.borrow();
            // Заголовки групп показываем только если группы вообще используются.
            let show_headers = sessions.iter().any(SessionProfile::has_group);
            for group in group_sessions(&sessions, &filter, &self.collapsed.borrow()) {
                if show_headers {
                    self.list.append(&self.build_group_header(
                        group.name.as_deref(),
                        group.sessions.len(),
                        group.collapsed,
                    ));
                    row_ids.push(None);
                }
                if group.collapsed {
                    continue;
                }
                for profile in group.sessions {
                    let active = connections
                        .iter()
                        .any(|c| c.profile_id == profile.id && c.is_running());
                    self.list.append(&self.build_row(profile, active));
                    row_ids.push(Some(profile.id.clone()));
                }
            }
        }
        *self.row_ids.borrow_mut() = row_ids;

        let total = self.sessions.borrow().len();
        let active = self
            .connections
            .borrow()
            .iter()
            .filter(|c| c.is_running())
            .count();
        let text = if active > 0 {
            format!("{} · активно: {}", sessions_count(total), active)
        } else {
            sessions_count(total)
        };
        self.subtitle.set_text(&text);
    }

    /// Заголовок группы в списке.
    fn build_group_header(
        self: &Rc<Self>,
        name: Option<&str>,
        count: usize,
        collapsed: bool,
    ) -> gtk::ListBoxRow {
        let arrow = gtk::Image::builder()
            .icon_name(if collapsed {
                "pan-end-symbolic"
            } else {
                "pan-down-symbolic"
            })
            .pixel_size(12)
            .build();
        let mut text = name.unwrap_or("Без группы").to_string();
        if collapsed {
            // Показываем, сколько сессий скрыто.
            text.push_str(&format!(" · {count}"));
        }
        let label = gtk::Label::builder()
            .label(text)
            .halign(gtk::Align::Start)
            .xalign(0.0)
            .css_classes(["group-header"])
            .build();
        let content = gtk::Box::builder()
            .orientation(gtk::Orientation::Horizontal)
            .spacing(6)
            .build();
        content.append(&arrow);
        content.append(&label);

        let button = gtk::Button::builder()
            .child(&content)
            .halign(gtk::Align::Start)
            .margin_start(8)
            .margin_top(6)
            .css_classes(["flat", "group-header-button"])
            .tooltip_text(if collapsed {
                "Развернуть группу"
            } else {
                "Свернуть группу"
            })
            .build();
        {
            // Кнопка держит только слабую ссылку на приложение: сильная
            // образовала бы цикл с окном, которое живёт весь сеанс всё равно.
            let this = self.clone();
            let key = name.unwrap_or_default().to_string();
            button.connect_clicked(move |_| this.toggle_group(&key));
        }

        // Правый клик по заголовку — переименование и удаление группы.
        if let Some(group) = name {
            let popover = gtk::Popover::new();
            popover.set_parent(&button);
            let content = gtk::Box::builder()
                .orientation(gtk::Orientation::Vertical)
                .spacing(2)
                .build();
            let rename = gtk::Button::with_label("Переименовать группу…");
            let remove = gtk::Button::with_label("Удалить группу");
            for b in [&rename, &remove] {
                b.set_has_frame(false);
                content.append(b);
            }
            popover.set_child(Some(&content));
            {
                let this = self.clone();
                let popover = popover.clone();
                let group = group.to_string();
                rename.connect_clicked(move |_| {
                    popover.popdown();
                    this.rename_group(&group);
                });
            }
            {
                let this = self.clone();
                let popover = popover.clone();
                let group = group.to_string();
                remove.connect_clicked(move |_| {
                    popover.popdown();
                    this.delete_group(&group);
                });
            }
            let gesture = gtk::GestureClick::builder().button(3).build();
            {
                let popover = popover.clone();
                gesture.connect_pressed(move |_, _, x, y| {
                    popover
                        .set_pointing_to(Some(&gtk::gdk::Rectangle::new(x as i32, y as i32, 1, 1)));
                    popover.popup();
                });
            }
            button.add_controller(gesture);
        }

        gtk::ListBoxRow::builder()
            .child(&button)
            .selectable(false)
            .activatable(false)
            .build()
    }

    /// Переименовывает группу у всех её сессий.
    fn rename_group(self: &Rc<Self>, old: &str) {
        let dialog = widgets::ActionDialog::new(
            Some(&self.window),
            "Переименовать группу",
            "Переименовать",
            420,
        );
        let page = widgets::form_page();
        let entry = widgets::entry("Имя группы", old);
        page.append(&widgets::row_for(&page, "Новое имя", &entry, None));
        dialog.set_content(&page);
        {
            let this = self.clone();
            let old = old.to_string();
            dialog.on_ok(move || {
                let new = entry.text().trim().to_string();
                if new.is_empty() || new == old {
                    return;
                }
                {
                    let mut sessions = this.sessions.borrow_mut();
                    for profile in sessions.iter_mut() {
                        if profile.group.as_deref().map(str::trim) == Some(old.as_str()) {
                            profile.group = Some(new.clone());
                        }
                    }
                }
                // Свёрнутость переносим на новое имя.
                {
                    let mut collapsed = this.collapsed.borrow_mut();
                    if collapsed.remove(&old) {
                        collapsed.insert(new.clone());
                    }
                }
                this.persist();
                this.refresh();
            });
        }
        dialog.present();
    }

    /// Удаляет группу: её сессии остаются и переходят в «Без группы».
    fn delete_group(self: &Rc<Self>, group: &str) {
        let this = self.clone();
        let group = group.to_string();
        let message =
            format!("Сессии группы «{group}» останутся в списке, но перейдут в «Без группы».");
        widgets::confirm_dialog(
            Some(&self.window),
            "Удалить группу",
            &message,
            &["Отмена", "Удалить группу"],
            0,
            move |choice| {
                if choice != 1 {
                    return;
                }
                {
                    let mut sessions = this.sessions.borrow_mut();
                    for profile in sessions.iter_mut() {
                        if profile.group.as_deref().map(str::trim) == Some(group.as_str()) {
                            profile.group = None;
                        }
                    }
                }
                this.collapsed.borrow_mut().remove(&group);
                this.persist();
                this.refresh();
            },
        );
    }

    /// Сворачивает или разворачивает группу и запоминает состояние.
    fn toggle_group(self: &Rc<Self>, key: &str) {
        {
            let mut collapsed = self.collapsed.borrow_mut();
            if !collapsed.remove(key) {
                collapsed.insert(key.to_string());
            }
        }
        {
            let mut settings = self.settings.borrow_mut();
            settings.collapsed_groups = self.collapsed.borrow().iter().cloned().collect();
        }
        let snapshot = self.settings.borrow().clone();
        if let Err(error) = store::save_settings(&snapshot) {
            eprintln!("rustdp: не удалось сохранить настройки: {error}");
        }
        self.refresh();
    }

    /// Строка списка для одного профиля.
    fn build_row(self: &Rc<Self>, profile: &SessionProfile, active: bool) -> gtk::ListBoxRow {
        let icon = gtk::Image::builder()
            .icon_name("video-display-symbolic")
            .pixel_size(32)
            .build();

        let name_label = gtk::Label::builder()
            .label(if profile.name.is_empty() {
                "(без названия)"
            } else {
                profile.name.as_str()
            })
            .halign(gtk::Align::Start)
            .ellipsize(gtk::pango::EllipsizeMode::End)
            .build();
        let sub_label = gtk::Label::builder()
            .label(profile.subtitle())
            .halign(gtk::Align::Start)
            .ellipsize(gtk::pango::EllipsizeMode::End)
            .css_classes(["dim-label", "caption"])
            .build();
        let name_box = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(2)
            .valign(gtk::Align::Center)
            .hexpand(true)
            .build();
        name_box.append(&name_label);
        name_box.append(&sub_label);
        if active {
            let badge = gtk::Label::builder()
                .label("● активное подключение")
                .halign(gtk::Align::Start)
                .css_classes(["badge-active", "caption"])
                .build();
            name_box.append(&badge);
        }

        let connect_btn = gtk::Button::builder()
            .icon_name("media-playback-start-symbolic")
            .tooltip_text("Подключить")
            .valign(gtk::Align::Center)
            .build();
        {
            let this = self.clone();
            let id = profile.id.clone();
            connect_btn.connect_clicked(move |_| this.connect_profile(&id));
        }

        // Контекстное меню строки.
        let menu = gio::Menu::new();
        let add = |label: &str, action: &str, id: &str| {
            let item = gio::MenuItem::new(Some(label), None);
            item.set_action_and_target_value(Some(action), Some(&glib::Variant::from(id)));
            menu.append_item(&item);
        };
        add("Подключить", "sess.connect", &profile.id);
        add("Редактировать", "sess.edit", &profile.id);
        add("Дублировать", "sess.duplicate", &profile.id);
        add("Группа…", "sess.group", &profile.id);
        if active {
            add("Остановить подключение", "sess.stop", &profile.id);
        }
        let danger = gio::Menu::new();
        let del = gio::MenuItem::new(Some("Удалить"), None);
        del.set_action_and_target_value(
            Some("sess.delete"),
            Some(&glib::Variant::from(profile.id.as_str())),
        );
        danger.append_item(&del);
        menu.append_section(None, &danger);

        let menu_btn = gtk::MenuButton::builder()
            .icon_name("view-more-symbolic")
            .tooltip_text("Действия")
            .valign(gtk::Align::Center)
            .menu_model(&menu)
            .build();

        let row_box = gtk::Box::builder()
            .orientation(gtk::Orientation::Horizontal)
            .spacing(12)
            .margin_start(12)
            .margin_end(12)
            .margin_top(10)
            .margin_bottom(10)
            .build();
        row_box.append(&icon);
        row_box.append(&name_box);
        row_box.append(&connect_btn);
        row_box.append(&menu_btn);

        gtk::ListBoxRow::builder().child(&row_box).build()
    }

    // -----------------------------------------------------------------------
    // Действия над сессиями
    // -----------------------------------------------------------------------

    fn find_session(self: &Rc<Self>, id: &str) -> Option<SessionProfile> {
        self.sessions.borrow().iter().find(|p| p.id == id).cloned()
    }

    /// Показывает главное окно (например, при повторном запуске приложения).
    pub fn present(&self) {
        self.window.present();
    }

    /// Применяет запрос командной строки к уже открытому окну.
    pub fn apply_startup(self: &Rc<Self>, startup: &Startup) {
        if let Some(target) = &startup.target {
            self.connect_by_target(target);
        } else if startup.new_session {
            self.new_session();
        }
        self.window.present();
    }

    /// Подключается к сессии по идентификатору или адресу (для запуска
    /// из командной строки: `rustdp --connect <id|host>`).
    pub fn connect_by_target(self: &Rc<Self>, target: &str) {
        let found = self
            .sessions
            .borrow()
            .iter()
            .find(|p| p.id == target || p.host == target)
            .map(|p| p.id.clone());
        match found {
            Some(id) => self.connect_profile(&id),
            None => widgets::error_dialog(
                Some(&self.window),
                "Сессия не найдена",
                &format!("В сохранённых сессиях нет «{target}»."),
            ),
        }
    }

    fn connect_profile(self: &Rc<Self>, id: &str) {
        // Если подключение к этой сессии уже активно — поднимаем окно журнала.
        let existing = self
            .connections
            .borrow()
            .iter()
            .find(|c| c.profile_id == id && c.is_running())
            .map(|c| c.window.clone());
        if let Some(win) = existing {
            win.present();
            return;
        }
        if let Some(profile) = self.find_session(id) {
            self.launch(profile, None, true);
        }
    }

    /// Существующие группы (по алфавиту, без повторов).
    fn known_groups(&self) -> Vec<String> {
        let mut groups: Vec<String> = self
            .sessions
            .borrow()
            .iter()
            .filter_map(|p| {
                p.group
                    .as_deref()
                    .map(str::trim)
                    .filter(|g| !g.is_empty())
                    .map(str::to_string)
            })
            .collect();
        groups.sort_by_key(|g| g.to_lowercase());
        groups.dedup_by(|a, b| a.to_lowercase() == b.to_lowercase());
        groups
    }

    /// Открывает редактор новой сессии.
    pub fn new_session(self: &Rc<Self>) {
        let profile = SessionProfile::new("");
        let this = self.clone();
        Editor::open(
            &self.window,
            profile,
            self.known_groups(),
            Box::new(move |p| this.upsert(p)),
        );
    }

    fn edit_session(self: &Rc<Self>, id: &str) {
        if let Some(profile) = self.find_session(id) {
            let this = self.clone();
            Editor::open(
                &self.window,
                profile,
                self.known_groups(),
                Box::new(move |p| this.upsert(p)),
            );
        }
    }

    /// Прячет окно в область уведомлений.
    ///
    /// Возвращает `false`, если значок уже пытались поставить и не удалось
    /// (или попытка ещё в пути): тогда окно скрывать нельзя, иначе его было
    /// бы не вернуть. Первая попытка регистрируется асинхронно — синхронное
    /// ожидание ответа D-Bus подвесило бы интерфейс до 5 секунд.
    fn hide_to_tray(self: &Rc<Self>) -> bool {
        match self.tray_state.get() {
            TrayState::Installed => {}
            TrayState::Idle => {
                // Значок ставим один раз; нажатия в меню приходят из потока
                // D-Bus, канал переправляет их в основной поток GTK.
                let (commands, received) = async_channel::unbounded();
                let (tx, rx) = std::sync::mpsc::channel();
                std::thread::Builder::new()
                    .name("rustdp-tray-install".into())
                    .spawn(move || {
                        let _ = tx.send(crate::tray::install("RustDP", commands));
                    })
                    .expect("поток установки значка");
                self.tray_state.set(TrayState::Pending);
                // Ответ watcher'а ждём не блокируя: синхронное ожидание
                // подвесило бы интерфейс до 5 секунд. Окно прячем только
                // когда значок действительно появился; пока попытка в пути
                // или провалилась, закрытие отклоняется (см. close_request).
                let this = self.clone();
                glib::MainContext::default().spawn_local(async move {
                    let result = wait_recv(rx).await;
                    match result {
                        Ok(Ok(())) => {
                            this.tray_state.set(TrayState::Installed);
                            // Нажатия из меню значка обрабатываем в GTK-потоке.
                            let receiver = received;
                            let app = this.clone();
                            glib::spawn_future_local(async move {
                                while let Ok(command) = receiver.recv().await {
                                    app.run_tray_command(command);
                                }
                            });
                            // Пользователь мог передумать, пока шла регистрация.
                            if !this.quitting.get() && this.window.is_visible() {
                                this.window.set_visible(false);
                            }
                        }
                        Ok(Err(error)) => {
                            eprintln!(
                                "rustdp: значок в области уведомлений недоступен: {error}"
                            );
                            this.tray_state.set(TrayState::Failed);
                        }
                        Err(_) => {
                            // Поток умер, не сообщив результат.
                            eprintln!("rustdp: поток установки значка завершился");
                            this.tray_state.set(TrayState::Failed);
                        }
                    }
                });
                // Окно пока не прячем: если регистрация не удастся, его
                // придётся показать обратно — лучше подождать ответ D-Bus.
                return false;
            }
            // Попытка в пути или провал: окно не скрываем, иначе его
            // не вернуть.
            TrayState::Pending | TrayState::Failed => return false,
        }
        self.window.set_visible(false);
        true
    }

    /// Выполняет команду из контекстного меню значка.
    fn run_tray_command(self: &Rc<Self>, command: crate::tray::Command) {
        match command {
            crate::tray::Command::Show => self.present(),
            crate::tray::Command::NewSession => {
                self.present();
                self.new_session();
            }
            crate::tray::Command::Settings => {
                self.present();
                self.show_settings();
            }
            crate::tray::Command::Quit => self.quit(),
        }
    }

    /// Настоящий выход: закрытие окна не должно свернуть его в трей.
    fn quit(self: &Rc<Self>) {
        self.quitting.set(true);
        // Если придётся спрашивать про активные подключения, окно должно быть
        // видно: из трея диалог иначе появился бы без видимого родителя.
        let needs_dialog =
            self.running_connections() > 0 && self.settings.borrow().confirm_quit_active;
        if needs_dialog && !self.window.is_visible() {
            self.window.present();
        }
        self.window.close();
    }

    /// Сколько подключений сейчас работает.
    fn running_connections(&self) -> usize {
        self.connections
            .borrow()
            .iter()
            .filter(|c| c.is_running())
            .count()
    }

    /// Мягко останавливает активное подключение сессии.
    fn stop_connection(self: &Rc<Self>, id: &str) {
        let connections = self.connections.borrow();
        if let Some(conn) = connections
            .iter()
            .find(|c| c.profile_id == id && c.is_running())
        {
            conn.stop();
        }
    }

    /// Диалог переноса сессии в группу.
    fn assign_group(self: &Rc<Self>, id: &str) {
        let Some(profile) = self.find_session(id) else {
            return;
        };
        let groups = self.known_groups();
        let dialog =
            widgets::ActionDialog::new(Some(&self.window), "Группа сессии", "Сохранить", 420);

        let page = widgets::form_page();
        let entry = widgets::entry("Без группы", profile.group.as_deref().unwrap_or_default());
        page.append(&widgets::row_for(
            &page,
            "Группа",
            &entry,
            Some("Имя группы; пустое поле — сессия без группы"),
        ));
        if !groups.is_empty() {
            let mut options = vec!["Из существующих…"];
            options.extend(groups.iter().map(String::as_str));
            let picker = widgets::combo(&options, 0);
            page.append(&widgets::row_for(&page, "Существующие", &picker, None));
            {
                let entry = entry.clone();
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
        }
        dialog.set_content(&page);

        {
            let this = self.clone();
            let entry = entry.clone();
            let id = id.to_string();
            dialog.on_ok(move || {
                let group = entry.text().trim().to_string();
                let group = if group.is_empty() { None } else { Some(group) };
                {
                    let mut sessions = this.sessions.borrow_mut();
                    if let Some(existing) = sessions.iter_mut().find(|p| p.id == id) {
                        existing.group = group;
                    }
                }
                this.persist();
                this.refresh();
            });
        }
        dialog.present();
    }

    fn duplicate_session(self: &Rc<Self>, id: &str) {
        let Some(mut copy) = self.find_session(id) else {
            return;
        };
        copy.id = uuid::Uuid::new_v4().to_string();
        copy.name = if copy.name.is_empty() {
            "Копия".into()
        } else {
            format!("{} (копия)", copy.name)
        };
        // Пароль не копируется: он привязан к идентификатору профиля.
        copy.password = None;
        self.sessions.borrow_mut().push(copy);
        self.persist();
        self.refresh();
    }

    fn delete_session(self: &Rc<Self>, id: &str) {
        let Some(profile) = self.find_session(id) else {
            return;
        };
        let running = self
            .connections
            .borrow()
            .iter()
            .any(|c| c.profile_id == id && c.is_running());
        let message = if running {
            format!(
                "Удалить сессию «{}»? У неё есть активное подключение — оно продолжит работать.",
                if profile.name.is_empty() {
                    &profile.host
                } else {
                    &profile.name
                }
            )
        } else {
            format!(
                "Удалить сессию «{}»? Сохранённый пароль также будет удалён.",
                if profile.name.is_empty() {
                    &profile.host
                } else {
                    &profile.name
                }
            )
        };
        let this = self.clone();
        let id = id.to_string();
        widgets::confirm_dialog(
            Some(&self.window),
            "Удаление сессии",
            &message,
            &["Отмена", "Удалить"],
            0,
            move |choice| {
                if choice != 1 {
                    return;
                }
                store::delete_password_from_keyring(&id);
                this.sessions.borrow_mut().retain(|p| p.id != id);
                this.persist();
                this.refresh();
            },
        );
    }

    /// Добавляет или обновляет профиль (после сохранения в редакторе).
    fn upsert(self: &Rc<Self>, profile: SessionProfile) {
        {
            let mut sessions = self.sessions.borrow_mut();
            match sessions.iter_mut().find(|p| p.id == profile.id) {
                Some(existing) => *existing = profile,
                None => sessions.push(profile),
            }
        }
        self.persist();
        self.refresh();
    }

    /// Записывает список сессий на диск.
    fn persist(self: &Rc<Self>) {
        let result = store::save_sessions(&self.sessions.borrow());
        if let Err(e) = result {
            widgets::error_dialog(
                Some(&self.window),
                "Не удалось сохранить сессии",
                &format!("{e}\n\nФайл: {}", store::sessions_path().display()),
            );
        }
    }

    // -----------------------------------------------------------------------
    // Подключение
    // -----------------------------------------------------------------------

    /// Запускает подключение: при отсутствии сохранённого пароля —
    /// спрашивает его (с возможностью запомнить, если сессия сохранена).
    fn launch(
        self: &Rc<Self>,
        profile: SessionProfile,
        password: Option<String>,
        rememberable: bool,
    ) {
        match password {
            Some(pw) => self.start(profile, Some(pw)),
            None => match store::stored_password(&profile) {
                Some(pw) => self.start(profile, Some(pw)),
                None => {
                    // Если пароль должен лежать в хранилище ключей, а само
                    // хранилище недоступно, показывать диалог бессмысленно:
                    // подключиться без пароля можно, но пользователь увидит
                    // запрос вместо внятной ошибки.
                    if profile.password_storage == PasswordStorage::SystemKeyring
                        && !store::keyring_available()
                    {
                        widgets::error_dialog(
                            Some(&self.window),
                            "Хранилище ключей недоступно",
                            "В профиле выбрано хранение пароля в системном \
                             хранилище ключей, но оно сейчас недоступно.\n\n\
                             Проверьте, запущен ли агент ключей (seahorse, gnome-keyring, kdewallet), \
                             или выберите другой способ хранения пароля в редакторе сессии.",
                        );
                        return;
                    }
                    let this = self.clone();
                    let allow_remember = rememberable
                        && profile.password_storage != PasswordStorage::DoNotSave
                        && store::keyring_available();
                    let title = if profile.name.is_empty() {
                        profile.host.clone()
                    } else {
                        profile.name.clone()
                    };
                    let username = profile.username.clone();
                    widgets::password_dialog(
                        Some(&self.window),
                        &title,
                        username.as_deref(),
                        allow_remember,
                        move |res| {
                            let Some((pw, remember)) = res else {
                                return;
                            };
                            if remember {
                                this.remember_password(&profile, &pw);
                            }
                            this.start(profile, Some(pw));
                        },
                    );
                }
            },
        }
    }

    /// Запоминает пароль сессии в системном хранилище ключей.
    fn remember_password(self: &Rc<Self>, profile: &SessionProfile, password: &str) {
        if let Err(e) = store::save_password_to_keyring(&profile.id, password) {
            widgets::error_dialog(
                Some(&self.window),
                "Пароль не сохранён",
                &format!("{e}\n\nПодключение будет выполнено, но пароль придётся вводить снова."),
            );
            return;
        }
        let mut sessions = self.sessions.borrow_mut();
        if let Some(existing) = sessions.iter_mut().find(|p| p.id == profile.id) {
            existing.password_storage = PasswordStorage::SystemKeyring;
            existing.password = None;
        }
        drop(sessions);
        let _ = store::save_sessions(&self.sessions.borrow());
        self.refresh();
    }

    /// Запускает процесс xfreerdp и окно журнала.
    ///
    /// Единственная точка запуска, поэтому проверка значений профиля
    /// делается здесь: иначе FreeRDP отверг бы всю командную строку
    /// (например, `/gfx:AVC444` в сборке без H.264) с невнятной ошибкой.
    fn start(self: &Rc<Self>, profile: SessionProfile, password: Option<String>) {
        let settings = self.settings.borrow().clone();

        let needs_avc_check = profile.performance.gfx
            && matches!(
                profile.performance.gfx_codec,
                Some(GfxCodec::Avc420) | Some(GfxCodec::Avc444)
            );
        let gfx_avc = if needs_avc_check {
            store::resolve_freerdp(&settings)
                .as_deref()
                .and_then(store::client_supports_gfx_avc)
        } else {
            None
        };

        let problems = validate_profile(&profile, gfx_avc);
        let fatal = errors(&problems);
        if !fatal.is_empty() {
            let text = fatal
                .iter()
                .map(|problem| problem.render())
                .collect::<Vec<_>>()
                .join("\n");
            widgets::error_dialog(
                Some(&self.window),
                "Подключение не запущено",
                &format!("{text}\n\nИсправьте параметры сессии в редакторе."),
            );
            return;
        }
        let warnings: Vec<String> = problems
            .iter()
            .filter(|problem| problem.severity == Severity::Warning)
            .map(|problem| problem.render())
            .collect();

        let this = self.clone();
        let on_closed: Box<dyn Fn(&str)> = Box::new(move |conn_id| {
            this.connections.borrow_mut().retain(|c| c.id != conn_id);
            this.refresh();
        });
        // Процесс завершился (в т.ч. неудачное подключение) — обновляем
        // список, чтобы бейдж «активное подключение» погас.
        let this = self.clone();
        let on_exited: Box<dyn Fn(&str)> = Box::new(move |_conn_id| this.refresh());
        let this = self.clone();
        let on_restarted: connect::RestartCallback =
            Box::new(move |p, pw| this.start(p.clone(), pw));

        let events = ConnectionEvents {
            on_exited,
            on_closed,
            on_restarted,
        };
        match connect::start_connection(
            &self.window,
            &profile,
            password,
            &settings,
            &warnings,
            settings.show_log && !profile.hide_log,
            events,
        ) {
            Ok(conn) => {
                self.connections.borrow_mut().push(conn);
                self.refresh();
            }
            Err(e) => widgets::error_dialog(Some(&self.window), "Не удалось подключиться", &e),
        }
    }

    // -----------------------------------------------------------------------
    // Диалоги приложения
    // -----------------------------------------------------------------------

    fn show_settings(self: &Rc<Self>) {
        let settings = self.settings.borrow().clone();

        let dialog = widgets::ActionDialog::new(Some(&self.window), "Настройки", "Сохранить", 480);

        let page = widgets::form_page();

        widgets::section(&page, "Клиент FreeRDP");
        let binary_box = gtk::Box::builder()
            .orientation(gtk::Orientation::Horizontal)
            .spacing(6)
            .build();
        let binary_entry = widgets::entry(
            "Например /usr/bin/xfreerdp3 (пусто — искать в PATH)",
            &settings.freerdp_binary,
        );
        binary_entry.set_hexpand(true);
        let pick_btn = gtk::Button::builder()
            .icon_name("folder-open-symbolic")
            .build();
        binary_box.append(&binary_entry);
        binary_box.append(&pick_btn);
        page.append(&widgets::row(
            "Исполняемый файл",
            &binary_box,
            Some("Путь к xfreerdp. Если не указан, используется xfreerdp3, xfreerdp, sdl-freerdp или wlfreerdp из PATH."),
        ));
        let resolved = store::resolve_freerdp(&settings)
            .map(|p| format!("Найден: {}", p.display()))
            .unwrap_or_else(|| "Клиент FreeRDP не найден — укажите путь вручную".into());
        let resolved_label = gtk::Label::builder()
            .label(&resolved)
            .css_classes(["dim-label", "caption"])
            .halign(gtk::Align::Start)
            .build();
        page.append(&resolved_label);

        widgets::section(&page, "Безопасность и поведение");
        let hide_switch = widgets::switch(settings.hide_cmdline);
        page.append(&widgets::row(
            "Скрывать командную строку",
            &hide_switch,
            Some("Передавать аргументы (включая пароль) через переменную окружения, чтобы их не было видно в списке процессов. Отключайте только для отладки."),
        ));
        let tray_switch = widgets::switch(settings.close_to_tray);
        page.append(&widgets::row(
            "Закрывать в трей",
            &tray_switch,
            Some("Кнопка закрытия окна прячет приложение в область уведомлений, а не выходит. Выход — через это же меню, пункт «Выход»."),
        ));
        let log_switch = widgets::switch(settings.show_log);
        page.append(&widgets::row(
            "Окно журнала",
            &log_switch,
            Some("Показывать окно с выводом клиента при подключении. Если выключено, окно не открывается, а ошибки подключения показываются диалогом. Остановить подключение можно из меню строки."),
        ));
        let confirm_switch = widgets::switch(settings.confirm_quit_active);
        page.append(&widgets::row(
            "Подтверждать закрытие",
            &confirm_switch,
            Some("Спрашивать при закрытии окна, в том числе при сворачивании в трей, если есть активные подключения."),
        ));

        // Обновление подсказки при изменении пути.
        {
            let label = resolved_label.clone();
            binary_entry.connect_changed(move |e| {
                let mut s = settings.clone();
                s.freerdp_binary = e.text().to_string();
                let text = store::resolve_freerdp(&s)
                    .map(|p| format!("Найден: {}", p.display()))
                    .unwrap_or_else(|| "Клиент FreeRDP не найден — укажите путь вручную".into());
                label.set_text(&text);
            });
        }
        // Выбор файла.
        {
            let entry = binary_entry.clone();
            pick_btn.connect_clicked(move |btn| {
                let dialog = gtk::FileDialog::new();
                let entry = entry.clone();
                dialog.open(
                    btn.root().and_downcast_ref::<gtk::Window>(),
                    None::<&gtk::gio::Cancellable>,
                    move |res| {
                        if let Ok(file) = res
                            && let Some(path) = file.path()
                        {
                            entry.set_text(path.display().to_string().as_str());
                        }
                    },
                );
            });
        }

        dialog.set_content(&page);

        {
            let this = self.clone();
            let binary_entry = binary_entry.clone();
            let hide_switch = hide_switch.clone();
            let log_switch = log_switch.clone();
            let tray_switch = tray_switch.clone();
            let confirm_switch = confirm_switch.clone();
            dialog.on_ok(move || {
                let mut settings = this.settings.borrow_mut();
                settings.freerdp_binary = binary_entry.text().trim().to_string();
                settings.hide_cmdline = hide_switch.is_active();
                settings.show_log = log_switch.is_active();
                settings.close_to_tray = tray_switch.is_active();
                settings.confirm_quit_active = confirm_switch.is_active();
                let snapshot = settings.clone();
                drop(settings);
                if let Err(e) = store::save_settings(&snapshot) {
                    widgets::error_dialog(Some(&this.window), "Не удалось сохранить настройки", &e);
                }
                this.refresh();
            });
        }
        dialog.present();
    }

    fn show_import(self: &Rc<Self>) {
        let dialog = widgets::ActionDialog::new(
            Some(&self.window),
            "Импорт из командной строки",
            "Импортировать",
            560,
        );

        let page = widgets::form_page();

        let intro = gtk::Label::builder()
            .label("Вставьте полную команду xfreerdp — из .rdp-скрипта, ярлыка или истории. Все распознанные параметры станут полями сессии, нераспознанные сохранятся в «дополнительных аргументах».")
            .wrap(true)
            .halign(gtk::Align::Start)
            .css_classes(["dim-label"])
            .build();
        page.append(&intro);

        let example = gtk::Label::builder()
            .label("Например:\nxfreerdp3 /v:server.corp.io /u:CONTOSO\\Ivan /drive:docs,/home/ivan/docs /multimon")
            .css_classes(["dim-label", "monospace"])
            .halign(gtk::Align::Start)
            .wrap(true)
            .selectable(true)
            .build();
        page.append(&example);

        let view = widgets::text_view("", true);
        let sw = gtk::ScrolledWindow::builder().vexpand(true).build();
        sw.set_child(Some(&view));
        page.append(&sw);
        dialog.set_content(&page);

        {
            let this = self.clone();
            let view = view.clone();
            dialog.on_ok(move || {
                let buf = view.buffer();
                let text = buf
                    .text(&buf.start_iter(), &buf.end_iter(), false)
                    .to_string();
                match parse_command(&text) {
                    Ok(result) => {
                        let mut profile = result.profile;
                        if profile.name.is_empty() {
                            profile.name = profile.host.clone();
                        }
                        let unknown: Option<Vec<String>> = if result.unknown.is_empty() {
                            None
                        } else {
                            Some(result.unknown)
                        };
                        this.new_session_from_import(profile, unknown);
                    }
                    Err(e) => widgets::error_dialog(
                        Some(&this.window),
                        "Не удалось разобрать команду",
                        &e,
                    ),
                }
            });
        }
        dialog.present();
    }

    /// Открывает редактор с импортированным профилем.
    fn new_session_from_import(
        self: &Rc<Self>,
        profile: SessionProfile,
        unknown: Option<Vec<String>>,
    ) {
        if let Some(unknown) = unknown {
            let n = unknown.len();
            let unknown = unknown.join(", ");
            let this = self.clone();
            widgets::confirm_dialog(
                Some(&self.window),
                "Импорт выполнен",
                &format!(
                    "Нераспознанных аргументов: {n} — они будут сохранены в дополнительных аргументах сессии:\n{unknown}\n\nОткрыть редактор для проверки параметров?"
                ),
                &["Не сохранять", "Открыть редактор"],
                0,
                move |choice| {
                    if choice == 1 {
                        this.new_session_prefilled(profile.clone());
                    }
                },
            );
        } else {
            self.new_session_prefilled(profile);
        }
    }

    fn new_session_prefilled(self: &Rc<Self>, profile: SessionProfile) {
        let this = self.clone();
        Editor::open(
            &self.window,
            profile,
            self.known_groups(),
            Box::new(move |p| this.upsert(p)),
        );
    }

    fn show_about(self: &Rc<Self>) {
        let about = gtk::AboutDialog::builder()
            .program_name("RustDP")
            .version(env!("CARGO_PKG_VERSION"))
            .transient_for(&self.window)
            .modal(true)
            .build();
        about.set_comments(Some(
            "Графический клиент для подключений к удалённым рабочим столам через FreeRDP",
        ));
        about.set_license_type(gtk::License::MitX11);
        about.set_authors(&["RustDP contributors"]);
        about.present();
    }
}

// ---------------------------------------------------------------------------
// Действия меню строк списка
// ---------------------------------------------------------------------------

fn register_actions(app: &Rc<App>) {
    let group = gio::SimpleActionGroup::new();

    let add = |group: &gio::SimpleActionGroup, name: &'static str, app: &Rc<App>| {
        let this = app.clone();
        let action = gio::SimpleAction::new(name, Some(glib::VariantTy::STRING));
        action.connect_activate(move |_, param| {
            let Some(id) = param.and_then(|v| v.str()).map(|s| s.to_string()) else {
                return;
            };
            match name {
                "connect" => this.connect_profile(&id),
                "edit" => this.edit_session(&id),
                "duplicate" => this.duplicate_session(&id),
                "delete" => this.delete_session(&id),
                "group" => this.assign_group(&id),
                "stop" => this.stop_connection(&id),
                _ => {}
            }
        });
        group.add_action(&action);
    };
    add(&group, "connect", app);
    add(&group, "edit", app);
    add(&group, "duplicate", app);
    add(&group, "delete", app);
    add(&group, "group", app);
    add(&group, "stop", app);

    app.window.insert_action_group("sess", Some(&group));
}

fn register_menu_actions(app: &Rc<App>, application: &gtk::Application) {
    let quit = gio::SimpleAction::new("quit", None);
    {
        let this = app.clone();
        quit.connect_activate(move |_, _| this.quit());
    }
    application.add_action(&quit);
    let import = gio::SimpleAction::new("import", None);
    {
        let this = app.clone();
        import.connect_activate(move |_, _| this.show_import());
    }
    let settings = gio::SimpleAction::new("settings", None);
    {
        let this = app.clone();
        settings.connect_activate(move |_, _| this.show_settings());
    }
    let about = gio::SimpleAction::new("about", None);
    {
        let this = app.clone();
        about.connect_activate(move |_, _| this.show_about());
    }
    application.add_action(&import);
    application.add_action(&settings);
    application.add_action(&about);
}

fn empty_placeholder() -> gtk::Widget {
    let box_ = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(12)
        .margin_top(48)
        .margin_bottom(48)
        .build();
    let icon = gtk::Image::builder()
        .icon_name("video-display-symbolic")
        .pixel_size(48)
        .build();
    let title = gtk::Label::builder()
        .label("Пока нет сохранённых сессий")
        .css_classes(["title-4"])
        .build();
    let hint = gtk::Label::builder()
        .label("Нажмите «Новая сессия», введите адрес в поле быстрого подключения\nили импортируйте готовую команду xfreerdp из меню приложения.")
        .justify(gtk::Justification::Center)
        .css_classes(["dim-label"])
        .build();
    box_.append(&icon);
    box_.append(&title);
    box_.append(&hint);
    box_.upcast()
}

/// Группа сессий для списка (заголовок + сессии в порядке добавления).
struct SessionGroup<'a> {
    name: Option<String>,
    sessions: Vec<&'a SessionProfile>,
    /// Группа свёрнута (сессии не показываются).
    collapsed: bool,
}

/// Собирает видимые (с учётом фильтра) сессии по группам.
///
/// Порядок групп: сначала «Без группы», затем по алфавиту (без учёта регистра).
/// Внутри группы сохраняется порядок добавления сессий.
fn group_sessions<'a>(
    sessions: &'a [SessionProfile],
    filter: &str,
    collapsed: &std::collections::BTreeSet<String>,
) -> Vec<SessionGroup<'a>> {
    let filter = filter.trim().to_lowercase();
    // При активном поиске группы разворачиваем, иначе совпадения были бы скрыты.
    let respect_collapse = filter.is_empty();
    let mut groups: Vec<SessionGroup<'a>> = Vec::new();
    for profile in sessions {
        if !filter.is_empty() && !matches_filter(profile, &filter) {
            continue;
        }
        let name = profile
            .group
            .as_deref()
            .map(str::trim)
            .filter(|g| !g.is_empty());
        match groups.iter_mut().find(|g| g.name.as_deref() == name) {
            Some(group) => group.sessions.push(profile),
            None => {
                let key = name.unwrap_or_default();
                groups.push(SessionGroup {
                    name: name.map(str::to_string),
                    sessions: vec![profile],
                    collapsed: respect_collapse && collapsed.contains(key),
                })
            }
        }
    }
    groups.sort_by(|a, b| match (&a.name, &b.name) {
        (None, None) => std::cmp::Ordering::Equal,
        (None, Some(_)) => std::cmp::Ordering::Less,
        (Some(_), None) => std::cmp::Ordering::Greater,
        (Some(x), Some(y)) => x.to_lowercase().cmp(&y.to_lowercase()),
    });
    groups
}

/// Совпадение сессии с поисковым фильтром (имя, адрес, пользователь, группа).
fn matches_filter(profile: &SessionProfile, filter_lower: &str) -> bool {
    let hay = format!(
        "{} {} {} {}",
        profile.name,
        profile.host,
        profile.username.as_deref().unwrap_or(""),
        profile.group.as_deref().unwrap_or("")
    )
    .to_lowercase();
    hay.contains(filter_lower)
}

/// Русская форма существительного после числительного: «1 сессия», «2 сессии», «5 сессий».
fn sessions_count(n: usize) -> String {
    let word = match (n % 10, n % 100) {
        (1, 11) => "сессий",
        (1, _) => "сессия",
        (2..=4, 12..=14) => "сессий",
        (2..=4, _) => "сессии",
        _ => "сессий",
    };
    format!("{n} {word}")
}

#[cfg(test)]
mod tests {
    use super::sessions_count;

    #[test]
    fn plural_forms() {
        assert_eq!(sessions_count(0), "0 сессий");
        assert_eq!(sessions_count(1), "1 сессия");
        assert_eq!(sessions_count(2), "2 сессии");
        assert_eq!(sessions_count(5), "5 сессий");
        assert_eq!(sessions_count(11), "11 сессий");
        assert_eq!(sessions_count(21), "21 сессия");
        assert_eq!(sessions_count(22), "22 сессии");
        assert_eq!(sessions_count(25), "25 сессий");
        assert_eq!(sessions_count(111), "111 сессий");
    }
}

#[cfg(test)]
mod grouping_tests {
    use super::*;

    fn profile(name: &str, host: &str, group: Option<&str>) -> SessionProfile {
        let mut p = SessionProfile::new(name);
        p.host = host.into();
        p.group = group.map(str::to_string);
        p
    }

    #[test]
    fn groups_are_sorted_and_keep_order_inside() {
        let sessions = vec![
            profile("b1", "h1", Some("Рабочие")),
            profile("none1", "h2", None),
            profile("a1", "h3", Some("Домашние")),
            profile("b2", "h4", Some("Рабочие")),
            profile("none2", "h5", None),
        ];
        let groups = group_sessions(&sessions, "", &Default::default());
        let names: Vec<Option<&str>> = groups.iter().map(|g| g.name.as_deref()).collect();
        assert_eq!(names, vec![None, Some("Домашние"), Some("Рабочие")]);
        assert_eq!(groups[0].sessions.len(), 2, "без группы — две сессии");
        assert_eq!(groups[0].sessions[0].name, "none1");
        assert_eq!(groups[0].sessions[1].name, "none2");
        assert_eq!(groups[2].sessions[0].name, "b1");
        assert_eq!(groups[2].sessions[1].name, "b2");
    }

    #[test]
    fn empty_and_blank_group_counts_as_no_group() {
        let sessions = vec![
            profile("x", "h", Some("  ")),
            profile("y", "h", None),
            profile("z", "h", Some("Группа")),
        ];
        let groups = group_sessions(&sessions, "", &Default::default());
        assert_eq!(groups.len(), 2);
        assert_eq!(groups[0].name, None);
        assert_eq!(groups[0].sessions.len(), 2);
    }

    #[test]
    fn collapsed_group_hides_sessions_but_filter_expands() {
        let sessions = vec![
            profile("a", "h1", Some("Рабочие")),
            profile("b", "h2", Some("Рабочие")),
            profile("c", "h3", Some("Домашние")),
        ];
        let mut collapsed = std::collections::BTreeSet::new();
        collapsed.insert("Рабочие".to_string());

        let groups = group_sessions(&sessions, "", &collapsed);
        let rabochie = groups
            .iter()
            .find(|g| g.name.as_deref() == Some("Рабочие"))
            .unwrap();
        assert!(rabochie.collapsed);
        assert_eq!(
            rabochie.sessions.len(),
            2,
            "сессии остаются в группе, их просто не показывают"
        );
        assert!(
            !groups
                .iter()
                .find(|g| g.name.as_deref() == Some("Домашние"))
                .unwrap()
                .collapsed
        );

        // Активный поиск разворачивает группы, иначе совпадения были бы скрыты.
        let filtered = group_sessions(&sessions, "рабо", &collapsed);
        assert!(
            !filtered
                .iter()
                .find(|g| g.name.as_deref() == Some("Рабочие"))
                .unwrap()
                .collapsed
        );
    }

    #[test]
    fn empty_group_key_controls_no_group_header() {
        let sessions = vec![profile("x", "h", None)];
        let mut collapsed = std::collections::BTreeSet::new();
        collapsed.insert(String::new());
        let groups = group_sessions(&sessions, "", &collapsed);
        assert!(groups[0].collapsed, "«Без группы» — пустой ключ");
    }

    #[test]
    fn filter_matches_group_and_hides_empty_groups() {
        let sessions = vec![
            profile("alpha", "h1", Some("Рабочие")),
            profile("beta", "h2", Some("Домашние")),
        ];
        let groups = group_sessions(&sessions, "раб", &Default::default());
        assert_eq!(groups.len(), 1, "группа без совпадений не показывается");
        assert_eq!(groups[0].name.as_deref(), Some("Рабочие"));
        assert_eq!(groups[0].sessions.len(), 1);

        let by_host = group_sessions(&sessions, "h2", &Default::default());
        assert_eq!(by_host.len(), 1);
        assert_eq!(by_host[0].sessions[0].name, "beta");
    }
}
