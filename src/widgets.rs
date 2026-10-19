//! Переиспользуемые элементы интерфейса: строки форм, диалоги, стили.

use gtk::glib;
use gtk::prelude::*;
use gtk::{Align, WrapMode};

/// CSS для аккуратного оформления (моноширинный лог, приглушённые подписи).
pub const APP_CSS: &str = r#"
.log-view {
    font-family: monospace;
    font-size: 9pt;
}
.dim-label {
    opacity: 0.6;
}
.section-title {
    font-weight: 700;
    opacity: 0.75;
}
.group-header-button {
    padding: 0;
    min-height: 0;
    background: none;
    box-shadow: none;
}
.group-header {
    font-weight: 700;
    opacity: 0.65;
}
.badge-active {
    color: @success_color;
    font-weight: 700;
}
.form-label {
    opacity: 0.85;
}
"#;

/// Подключает CSS приложения к экрану по умолчанию.
pub fn load_css() {
    let Some(display) = gtk::gdk::Display::default() else {
        eprintln!("rustdp: нет доступного дисплея — стили не загружены");
        return;
    };
    let provider = gtk::CssProvider::new();
    provider.load_from_string(APP_CSS);
    gtk::style_context_add_provider_for_display(
        &display,
        &provider,
        gtk::STYLE_PROVIDER_PRIORITY_APPLICATION,
    );
}

// ---------------------------------------------------------------------------
// Формы
// ---------------------------------------------------------------------------

/// Вертикальный контейнер страницы формы.
pub fn form_page() -> gtk::Box {
    gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(8)
        .margin_top(12)
        .margin_bottom(12)
        .margin_start(12)
        .margin_end(12)
        .build()
}

/// Заголовок раздела внутри страницы.
pub fn section(parent: &gtk::Box, title: &str) {
    let label = gtk::Label::builder()
        .label(title)
        .halign(Align::Start)
        .css_classes(["section-title"])
        .build();
    parent.append(&label);
}

/// Ширина колонки подписей в форме.
pub const LABEL_WIDTH: i32 = 190;

/// Отступ содержимого подсекции.
pub const SUBSECTION_INDENT: i32 = 24;

/// CSS-класс контейнера подсекции. По нему строка понимает, что её подпись
/// сдвинута, и сужает колонку подписи — иначе элементы управления в
/// подсекции уехали бы вправо от общей колонки.
pub const SUBSECTION_CLASS: &str = "form-subsection";

/// Горизонтальная строка формы: подпись слева (фиксированная ширина),
/// элемент управления справа.
pub fn row(label: &str, widget: &impl IsA<gtk::Widget>, tooltip: Option<&str>) -> gtk::Widget {
    build_row(label, widget, tooltip, LABEL_WIDTH)
}

/// Строка формы внутри `parent` (с учётом отступа подсекции).
///
/// Колонка элементов управления общая для всей формы: все поля начинаются
/// на одной вертикали, включая поля вложенных подсекций.
pub fn row_for(
    parent: &gtk::Box,
    label: &str,
    widget: &impl IsA<gtk::Widget>,
    tooltip: Option<&str>,
) -> gtk::Widget {
    let indent = if parent.has_css_class(SUBSECTION_CLASS) {
        SUBSECTION_INDENT
    } else {
        0
    };
    build_row(label, widget, tooltip, label_width(indent))
}

/// Ширина колонки подписи при заданном отступе строки.
///
/// Инвариант выравнивания: `label_width(indent) + indent` одинаково для всех
/// строк формы, поэтому элементы управления стоят на одной вертикали
/// и на верхнем уровне, и внутри подсекций.
pub fn label_width(indent: i32) -> i32 {
    (LABEL_WIDTH - indent).max(80)
}

fn build_row(
    label: &str,
    widget: &impl IsA<gtk::Widget>,
    tooltip: Option<&str>,
    label_width: i32,
) -> gtk::Widget {
    let label = gtk::Label::builder()
        .label(label)
        .halign(Align::Start)
        .xalign(0.0)
        .width_request(label_width)
        .css_classes(["form-label"])
        .build();
    if let Some(t) = tooltip {
        label.set_tooltip_text(Some(t));
        widget.set_tooltip_text(Some(t));
    }
    let box_ = gtk::Box::builder()
        .orientation(gtk::Orientation::Horizontal)
        .spacing(12)
        .hexpand(false)
        .build();
    box_.append(&label);
    widget.set_hexpand(false);
    widget.set_valign(Align::Center);
    box_.append(widget);
    box_.upcast()
}

pub fn entry(placeholder: &str, value: &str) -> gtk::Entry {
    gtk::Entry::builder()
        .placeholder_text(placeholder)
        .text(value)
        .build()
}

pub fn password_entry(value: &str) -> gtk::Entry {
    let e = gtk::Entry::builder().text(value).build();
    e.set_visibility(false);
    e.set_input_purpose(gtk::InputPurpose::Password);
    e
}

pub fn combo(options: &[&str], active: usize) -> gtk::DropDown {
    let d = gtk::DropDown::from_strings(options);
    d.set_selected(active as u32);
    d
}

pub fn switch(active: bool) -> gtk::Switch {
    gtk::Switch::builder()
        .active(active)
        .valign(Align::Center)
        .build()
}

pub fn spin(value: f64, min: f64, max: f64, step: f64) -> gtk::SpinButton {
    let s = gtk::SpinButton::with_range(min, max, step);
    s.set_value(value);
    s
}

/// Трёхпозиционный переключатель для `Option<bool>`:
/// «По умолчанию» / «Вкл» / «Выкл».
pub fn tri_combo(value: Option<bool>) -> gtk::DropDown {
    let active = match value {
        None => 0,
        Some(true) => 1,
        Some(false) => 2,
    };
    combo(&["По умолчанию", "Вкл", "Выкл"], active)
}

/// Читает трёхпозиционный переключатель.
pub fn tri_value(c: &gtk::DropDown) -> Option<bool> {
    match c.selected() {
        1 => Some(true),
        2 => Some(false),
        _ => None,
    }
}

/// Многострочное текстовое поле.
pub fn text_view(value: &str, monospace: bool) -> gtk::TextView {
    let tv = gtk::TextView::builder()
        .wrap_mode(WrapMode::None)
        .monospace(monospace)
        .left_margin(6)
        .right_margin(6)
        .top_margin(6)
        .bottom_margin(6)
        .build();
    tv.buffer().set_text(value);
    tv
}

// ---------------------------------------------------------------------------
// Диалоги
// ---------------------------------------------------------------------------

/// Ячейка одноразового обратного вызова диалога.
type CallbackCell = std::rc::Rc<std::cell::Cell<Option<Box<dyn FnOnce()>>>>;

/// Модальное окно-диалог с кнопками «Отмена»/действие в заголовке.
///
/// Замена устаревшему с GTK 4.10 `gtk::Dialog`; оформляется как обычное
/// окно приложения (системные декорации).
pub struct ActionDialog {
    pub window: gtk::Window,
    on_ok: CallbackCell,
    on_cancel: CallbackCell,
}

impl ActionDialog {
    /// `ok_label` — подпись подтверждающей кнопки (кнопка «Отмена» стандартная).
    pub fn new(
        parent: Option<&impl IsA<gtk::Window>>,
        title: &str,
        ok_label: &str,
        width: i32,
    ) -> Self {
        let window = gtk::Window::builder()
            .title(title)
            .modal(true)
            .default_width(width)
            .build();
        window.set_transient_for(parent);

        let header = gtk::HeaderBar::new();
        let cancel_btn = gtk::Button::with_label("Отмена");
        let ok_btn = gtk::Button::builder()
            .label(ok_label)
            .css_classes(["suggested-action"])
            .build();
        ok_btn.set_receives_default(true);
        header.pack_start(&cancel_btn);
        header.pack_end(&ok_btn);
        window.set_titlebar(Some(&header));
        window.set_default_widget(Some(&ok_btn));

        let ok_click_btn = ok_btn.clone();
        let ok_cell: CallbackCell = std::rc::Rc::new(std::cell::Cell::new(None));
        let cancel_cell: CallbackCell = std::rc::Rc::new(std::cell::Cell::new(None));
        {
            let ok_cell = ok_cell.clone();
            let win = window.clone();
            ok_click_btn.connect_clicked(move |_| {
                if let Some(f) = ok_cell.take() {
                    f();
                }
                win.destroy();
            });
        }
        {
            let cancel_cell = cancel_cell.clone();
            let win = window.clone();
            cancel_btn.connect_clicked(move |_| {
                if let Some(f) = cancel_cell.take() {
                    f();
                }
                win.destroy();
            });
        }
        // Закрытие окна крестиком — тоже отмена: без этого обработчик
        // «Отмена» не сработал бы и результат диалога потерялся бы.
        {
            let cancel_cell = cancel_cell.clone();
            window.connect_close_request(move |_| {
                if let Some(f) = cancel_cell.take() {
                    f();
                }
                glib::Propagation::Proceed
            });
        }

        Self {
            window,
            on_ok: ok_cell,
            on_cancel: cancel_cell,
        }
    }

    /// Устанавливает содержимое окна.
    pub fn set_content(&self, content: &impl IsA<gtk::Widget>) {
        self.window.set_child(Some(content));
    }

    /// Действие при подтверждении (выполняется до закрытия окна).
    pub fn on_ok(&self, f: impl FnOnce() + 'static) {
        self.on_ok.set(Some(Box::new(f)));
    }

    /// Действие при отмене (выполняется до закрытия окна).
    pub fn on_cancel(&self, f: impl FnOnce() + 'static) {
        self.on_cancel.set(Some(Box::new(f)));
    }

    pub fn present(&self) {
        self.window.present();
    }
}

/// Информационное окно с ошибкой.
pub fn error_dialog(parent: Option<&impl IsA<gtk::Window>>, title: &str, message: &str) {
    let dialog = gtk::AlertDialog::builder()
        .modal(true)
        .message(title)
        .detail(message)
        .buttons(["Понятно"].as_slice())
        .build();
    dialog.show(parent);
}

/// Диалог с подтверждением: возвращает индекс нажатой кнопки.
pub fn confirm_dialog(
    parent: Option<&impl IsA<gtk::Window>>,
    title: &str,
    message: &str,
    buttons: &[&str],
    cancel_index: usize,
    cb: impl FnOnce(usize) + 'static,
) {
    let dialog = gtk::AlertDialog::builder()
        .modal(true)
        .message(title)
        .detail(message)
        .buttons(buttons)
        .cancel_button(cancel_index as i32)
        .build();
    dialog.choose(
        parent,
        None::<&gtk::gio::Cancellable>,
        move |res| match res {
            Ok(idx) => cb(idx as usize),
            Err(_) => cb(cancel_index),
        },
    );
}

/// Диалог ввода пароля перед подключением.
///
/// Возвращает пароль (или `None` при отмене); `remember` — флажок
/// «запомнить в системном хранилище».
pub fn password_dialog(
    parent: Option<&impl IsA<gtk::Window>>,
    profile_name: &str,
    username: Option<&str>,
    allow_remember: bool,
    cb: impl FnOnce(Option<(String, bool)>) + 'static,
) {
    let dlg = ActionDialog::new(parent, "Требуется пароль", "Подключиться", 380);

    let box_ = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(10)
        .margin_top(16)
        .margin_bottom(16)
        .margin_start(16)
        .margin_end(16)
        .build();

    let who = username.unwrap_or(profile_name);
    let label = gtk::Label::builder()
        .label(format!("Пароль для «{who}»"))
        .halign(Align::Start)
        .build();
    let entry = password_entry("");
    entry.set_activates_default(true);

    box_.append(&label);
    box_.append(&entry);

    let remember = gtk::CheckButton::with_label("Запомнить в системном хранилище ключей");
    if allow_remember {
        box_.append(&remember);
    }
    dlg.set_content(&box_);

    // Callback один на две ветки (ОК/отмена) — храним в общей ячейке.
    let entry_ok = entry.clone();
    let remember_ok = remember.clone();
    let shared: std::rc::Rc<std::cell::Cell<Option<_>>> =
        std::rc::Rc::new(std::cell::Cell::new(Some(cb)));
    let for_ok = shared.clone();
    dlg.on_ok(move || {
        let text = entry_ok.text().to_string();
        let rem = allow_remember && remember_ok.is_active();
        if let Some(cb) = for_ok.take() {
            cb(Some((text, rem)));
        }
    });
    let for_cancel = shared.clone();
    dlg.on_cancel(move || {
        if let Some(cb) = for_cancel.take() {
            cb(None);
        }
    });

    dlg.present();
    entry.grab_focus();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn control_column_is_shared() {
        // Верхний уровень.
        assert_eq!(label_width(0), LABEL_WIDTH);
        // Подсекция: подпись сдвинута на SUBSECTION_INDENT, её колонка
        // сужена на столько же — элементы управления остаются в общей колонке.
        assert_eq!(
            label_width(SUBSECTION_INDENT) + SUBSECTION_INDENT,
            LABEL_WIDTH
        );
        // Очень глубокий отступ не должен схлопнуть подпись в ноль.
        assert!(label_width(10_000) >= 80);
    }
}
