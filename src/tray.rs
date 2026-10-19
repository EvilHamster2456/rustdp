//! Значок приложения в области уведомлений (StatusNotifierItem) и его меню.
//!
//! Отдельный поток держит на сессии D-Bus два объекта: значок
//! `org.kde.StatusNotifierItem` и контекстное меню `com.canonical.dbusmenu`.
//! Поток регистрируется в `org.kde.StatusNotifierWatcher`; хост (панель
//! COSMIC, KDE, GNOME с расширением) показывает значок. Левый клик
//! активирует приложение — обработчик `activate` в [`crate::app`] показывает
//! окно, правый клик открывает меню, собранное из [`MENU_ITEMS`].
//!
//! Меню статическое: раскладка отдаётся один раз с `GetLayout`, а нажатия
//! приходят методом `Event`. Поэтому сигналы `LayoutUpdated` и
//! `ItemsPropertiesUpdated` в этой реализации не отправляются, но объявлены
//! в интерфейсе — хосты подписываются на них, когда открывают меню.
//!
//! Нажатия передаются в поток GTK каналом [`async_channel`]: обработчик
//! D-Bus не трогает виджеты напрямую, иначе получилась бы гонка с основным
//! потоком.

use std::collections::HashMap;
use std::sync::mpsc;
use std::time::Duration;

use zbus::zvariant::{OwnedObjectPath, OwnedValue, Value};

/// Путь объекта SNI на шине.
const ITEM_PATH: &str = "/StatusNotifierItem";
/// Путь объекта контекстного меню на шине (значение свойства `Menu` у значка).
const MENU_PATH: &str = "/MenuBar";
/// Интерфейс контекстного меню (нужен тестам; в коде интерфейс задан атрибутом).
#[cfg(test)]
const MENU_INTERFACE: &str = "com.canonical.dbusmenu";
/// Версия API `com.canonical.dbusmenu`, которую реализует приложение.
const MENU_VERSION: u32 = 3;
/// Ревизия раскладки. Меню статическое, поэтому она не меняется.
const MENU_REVISION: u32 = 1;
/// Сколько ждём регистрации, прежде чем считать, что области уведомлений нет.
const REGISTER_TIMEOUT: Duration = Duration::from_secs(5);
/// Растровое изображение значка в формате SNI: ширина, высота, ARGB32.
type Pixmap = Vec<(i32, i32, Vec<u8>)>;
/// Свойство ToolTip: иконка, пиксмапы, заголовок, подзаголовок.
type ToolTip = (String, Pixmap, String, String);
/// Свойства пункта меню (`a{sv}`).
type Properties = HashMap<String, Value<'static>>;
/// Пункт меню в форме `(ia{sv}av)`.
type Layout = (i32, Properties, Vec<Value<'static>>);

/// Команда, выбранная в контекстном меню значка.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Command {
    Show,
    NewSession,
    Settings,
    Quit,
}

/// Пункт меню. Пустая подпись означает разделитель.
struct Entry {
    id: i32,
    label: &'static str,
    command: Option<Command>,
}

/// Корень меню (так требует `com.canonical.dbusmenu`).
const ROOT_ID: i32 = 0;

/// Пункты меню: показ окна, быстрые действия и выход.
const MENU_ITEMS: &[Entry] = &[
    Entry {
        id: 1,
        label: "Показать окно",
        command: Some(Command::Show),
    },
    Entry {
        id: 2,
        label: "",
        command: None,
    },
    Entry {
        id: 3,
        label: "Новая сессия",
        command: Some(Command::NewSession),
    },
    Entry {
        id: 4,
        label: "Настройки",
        command: Some(Command::Settings),
    },
    Entry {
        id: 5,
        label: "",
        command: None,
    },
    Entry {
        id: 6,
        label: "Выход",
        command: Some(Command::Quit),
    },
];

fn find(id: i32) -> Option<&'static Entry> {
    MENU_ITEMS.iter().find(|entry| entry.id == id)
}

fn known(id: i32) -> bool {
    id == ROOT_ID || find(id).is_some()
}

fn command(id: i32) -> Option<Command> {
    find(id).and_then(|entry| entry.command)
}

fn all_ids() -> Vec<i32> {
    std::iter::once(ROOT_ID)
        .chain(MENU_ITEMS.iter().map(|entry| entry.id))
        .collect()
}

/// Свойства пункта без учёта фильтра `propertyNames`.
///
/// Возвращаются только значения, отличные от принятых по умолчанию: так
/// рекомендует спецификация `com.canonical.dbusmenu` (меньше трафика).
fn entry_properties(entry: Option<&Entry>) -> Vec<(&'static str, Value<'static>)> {
    match entry {
        // Корень всегда раскрывается как подменю.
        None => vec![("children-display", Value::from("submenu"))],
        Some(entry) if entry.command.is_none() => vec![("type", Value::from("separator"))],
        Some(entry) => vec![("label", Value::from(entry.label))],
    }
}

/// Свойства пункта с учётом запрошенных имён (пустой список — все свойства).
fn properties(entry: Option<&Entry>, requested: &[String]) -> Properties {
    entry_properties(entry)
        .into_iter()
        .filter(|(name, _)| requested.is_empty() || requested.iter().any(|r| r == name))
        .map(|(name, value)| (name.to_string(), value))
        .collect()
}

/// Пункт меню в виде `(id, свойства, дети)`.
fn layout_item(
    entry: &Entry,
    children: Vec<Value<'static>>,
    requested: &[String],
) -> Value<'static> {
    Value::from((entry.id, properties(Some(entry), requested), children))
}

fn menu_children(requested: &[String]) -> Vec<Value<'static>> {
    MENU_ITEMS
        .iter()
        .map(|entry| layout_item(entry, Vec::new(), requested))
        .collect()
}

/// Раскладка поддерева с корнем `parent`.
///
/// `depth` повторяет `recursionDepth`: `-1` — всё поддерево, `0` — только
/// сам пункт, `n` — до `n` уровней. У пунктов меню вложенных меню нет,
/// поэтому глубже первого уровня отдавать нечего.
fn layout(parent: i32, depth: i32, requested: &[String]) -> Option<Layout> {
    if parent == ROOT_ID {
        let children = if depth == 0 {
            Vec::new()
        } else {
            menu_children(requested)
        };
        return Some((ROOT_ID, properties(None, requested), children));
    }

    let entry = find(parent)?;
    Some((entry.id, properties(Some(entry), requested), Vec::new()))
}

/// Интерфейс значка.
struct Item {
    title: String,
}

#[zbus::interface(name = "org.kde.StatusNotifierItem")]
impl Item {
    #[zbus(property)]
    fn category(&self) -> &str {
        "ApplicationStatus"
    }

    #[zbus(property)]
    fn id(&self) -> &str {
        "rustdp"
    }

    #[zbus(property)]
    fn title(&self) -> &str {
        &self.title
    }

    #[zbus(property)]
    fn status(&self) -> &str {
        "Active"
    }

    #[zbus(property)]
    fn window_id(&self) -> i32 {
        0
    }

    /// Имя иконки из темы (ставится пакетом в hicolor).
    #[zbus(property)]
    fn icon_name(&self) -> &str {
        "rustdp"
    }

    /// Растровых вариантов не передаём — хост возьмёт иконку из темы.
    #[zbus(property)]
    fn icon_pixmap(&self) -> Pixmap {
        Vec::new()
    }

    #[zbus(property)]
    fn overlay_icon_name(&self) -> &str {
        ""
    }

    #[zbus(property)]
    fn attention_icon_name(&self) -> &str {
        ""
    }

    #[zbus(property)]
    fn attention_movie_name(&self) -> &str {
        ""
    }

    /// Левый клик сразу активирует приложение, а не открывает меню.
    #[zbus(property)]
    fn item_is_menu(&self) -> bool {
        false
    }

    /// Путь объекта контекстного меню на этом же соединении.
    #[zbus(property)]
    fn menu(&self) -> OwnedObjectPath {
        MENU_PATH
            .try_into()
            .unwrap_or_else(|_| unreachable!("путь меню корректен"))
    }

    #[zbus(property)]
    fn tool_tip(&self) -> ToolTip {
        (String::new(), Vec::new(), self.title.clone(), String::new())
    }

    /// Левый клик по значку — показать окно приложения.
    fn activate(&self, _x: i32, _y: i32) {
        activate_app();
    }

    fn secondary_activate(&self, _x: i32, _y: i32) {}

    fn context_menu(&self, _x: i32, _y: i32) {}

    fn scroll(&self, _delta: i32, _orientation: &str) {}
}

/// Интерфейс контекстного меню (`com.canonical.dbusmenu`).
struct Menu {
    commands: async_channel::Sender<Command>,
}

#[zbus::interface(name = "com.canonical.dbusmenu")]
impl Menu {
    #[zbus(property)]
    fn version(&self) -> u32 {
        MENU_VERSION
    }

    #[zbus(property)]
    fn text_direction(&self) -> &str {
        "ltr"
    }

    #[zbus(property)]
    fn status(&self) -> &str {
        "normal"
    }

    /// Дополнительных каталогов иконок нет — значки берутся из темы.
    #[zbus(property)]
    fn icon_theme_path(&self) -> Vec<String> {
        Vec::new()
    }

    /// Отдаёт раскладку поддерева, начиная с `parent_id`.
    async fn get_layout(
        &self,
        parent_id: i32,
        recursion_depth: i32,
        property_names: Vec<String>,
    ) -> zbus::fdo::Result<(u32, Layout)> {
        layout(parent_id, recursion_depth, &property_names)
            .map(|tree| (MENU_REVISION, tree))
            .ok_or_else(|| {
                zbus::fdo::Error::InvalidArgs(format!("нет пункта меню с id {parent_id}"))
            })
    }

    /// Свойства набора пунктов (пустой `ids` — все пункты меню).
    async fn get_group_properties(
        &self,
        ids: Vec<i32>,
        property_names: Vec<String>,
    ) -> Vec<(i32, Properties)> {
        let ids = if ids.is_empty() { all_ids() } else { ids };
        ids.into_iter()
            .filter_map(|id| {
                if id == ROOT_ID {
                    Some((ROOT_ID, properties(None, &property_names)))
                } else {
                    find(id).map(|entry| (id, properties(Some(entry), &property_names)))
                }
            })
            .collect()
    }

    /// Одно свойство одного пункта (для отладки и простых хостов).
    async fn get_property(&self, id: i32, name: String) -> zbus::fdo::Result<Value<'static>> {
        let properties = match find(id) {
            Some(entry) => properties(Some(entry), &[]),
            None if id == ROOT_ID => properties(None, &[]),
            None => {
                return Err(zbus::fdo::Error::InvalidArgs(format!(
                    "нет пункта меню с id {id}"
                )));
            }
        };
        properties.get(&name).cloned().ok_or_else(|| {
            zbus::fdo::Error::InvalidArgs(format!("у пункта {id} нет свойства {name}"))
        })
    }

    /// Событие на пункте меню: нас интересует только `clicked`.
    async fn event(&self, id: i32, event_id: String, _data: OwnedValue, _timestamp: u32) {
        if event_id != "clicked" {
            return;
        }
        if let Some(command) = command(id) {
            let _ = self.commands.try_send(command);
        }
    }

    /// Пакет событий (оптимизация для хостов, которые шлют несколько сразу).
    async fn event_group(
        &self,
        events: Vec<(i32, String, OwnedValue, u32)>,
    ) -> zbus::fdo::Result<Vec<i32>> {
        let mut errors = Vec::new();
        for (id, event_id, _, _) in events.iter() {
            if !known(*id) {
                errors.push(*id);
                continue;
            }
            if event_id != "clicked" {
                continue;
            }
            if let Some(command) = command(*id) {
                let _ = self.commands.try_send(command);
            }
        }
        if !events.is_empty() && errors.len() == events.len() {
            return Err(zbus::fdo::Error::InvalidArgs(
                "не найдено ни одного пункта меню".to_string(),
            ));
        }
        Ok(errors)
    }

    /// Хост собирается показать меню. Раскладка не меняется — обновление не нужно.
    async fn about_to_show(&self, id: i32) -> zbus::fdo::Result<bool> {
        if known(id) {
            Ok(false)
        } else {
            Err(zbus::fdo::Error::InvalidArgs(format!(
                "нет пункта меню с id {id}"
            )))
        }
    }

    /// То же для набора пунктов: возвращаем неизвестные id как ошибки.
    async fn about_to_show_group(&self, ids: Vec<i32>) -> zbus::fdo::Result<(Vec<i32>, Vec<i32>)> {
        let errors: Vec<i32> = ids.iter().copied().filter(|id| !known(*id)).collect();
        if !ids.is_empty() && errors.len() == ids.len() {
            return Err(zbus::fdo::Error::InvalidArgs(
                "не найдено ни одного пункта меню".to_string(),
            ));
        }
        Ok((Vec::new(), errors))
    }

    /// Сигнал о смене раскладки. Меню статическое и его не отправляет, но
    /// интерфейс объявляет сигнал — хосты на него подписываются.
    #[zbus(signal)]
    async fn layout_updated(
        emitter: &zbus::object_server::SignalEmitter<'_>,
        revision: u32,
        parent: i32,
    ) -> zbus::Result<()>;

    /// Сигнал об изменении свойств пунктов. По той же причине не отправляется,
    /// но хосты (например, панель COSMIC) подписываются и на него.
    #[zbus(signal)]
    async fn items_properties_updated(
        emitter: &zbus::object_server::SignalEmitter<'_>,
        updated_props: Vec<(i32, Properties)>,
        removed_props: Vec<(i32, Vec<String>)>,
    ) -> zbus::Result<()>;
}

/// Просит работающий экземпляр показать окно.
///
/// Клик приходит из потока zbus, поэтому вызываем приложение через его
/// D-Bus-интерфейс в отдельном потоке: блокирующий вызов внутри обработчика
/// интерфейса привёл бы к взаимной блокировке.
fn activate_app() {
    std::thread::spawn(|| {
        let Ok(conn) = zbus::blocking::Connection::session() else {
            return;
        };
        let path = format!("/{}", crate::store::APP_ID.replace('.', "/"));
        if let Ok(proxy) = zbus::blocking::Proxy::new(
            &conn,
            crate::store::APP_ID,
            path.as_str(),
            "org.gtk.Application",
        ) {
            let _: Result<(), _> = proxy.call("Activate", &());
        }
    });
}

/// Регистрирует значок в области уведомлений и его меню.
///
/// `commands` — канал в поток GTK: нажатия в меню приходят туда командами
/// [`Command`]. Возвращает ошибку, если в системе нет шины или хоста
/// области уведомлений — тогда окно скрывать нельзя, иначе его будет
/// не вернуть.
pub fn install(title: &str, commands: async_channel::Sender<Command>) -> Result<(), String> {
    let item = Item {
        title: title.to_string(),
    };
    let menu = Menu { commands };
    let (tx, rx) = mpsc::channel();
    std::thread::Builder::new()
        .name("rustdp-tray".into())
        .spawn(move || {
            async_io::block_on(async move {
                match register(item, menu).await {
                    Ok(conn) => {
                        let _ = tx.send(Ok(()));
                        // Держим соединение (и объекты на шине) до конца процесса.
                        std::future::pending::<()>().await;
                        drop(conn);
                    }
                    Err(error) => {
                        let _ = tx.send(Err(error));
                    }
                }
            })
        })
        .map_err(|e| format!("не удалось запустить поток значка: {e}"))?;

    match rx.recv_timeout(REGISTER_TIMEOUT) {
        Ok(Ok(())) => Ok(()),
        Ok(Err(error)) => Err(error),
        Err(_) => Err("область уведомлений не отвечает".to_string()),
    }
}

async fn register(item: Item, menu: Menu) -> Result<zbus::Connection, String> {
    let conn = zbus::Connection::session()
        .await
        .map_err(|e| format!("нет соединения с D-Bus: {e}"))?;
    conn.object_server()
        .at(ITEM_PATH, item)
        .await
        .map_err(|e| format!("не удалось создать значок: {e}"))?;
    conn.object_server()
        .at(MENU_PATH, menu)
        .await
        .map_err(|e| format!("не удалось создать меню значка: {e}"))?;

    // Регистрируемся по уникальному имени своего соединения: объекты SNI
    // живут именно на нём (а не на соединении GtkApplication).
    let service = conn
        .unique_name()
        .map(|name| name.to_string())
        .ok_or_else(|| "соединение D-Bus без имени".to_string())?;

    let watcher = zbus::Proxy::new(
        &conn,
        "org.kde.StatusNotifierWatcher",
        "/StatusNotifierWatcher",
        "org.kde.StatusNotifierWatcher",
    )
    .await
    .map_err(|e| format!("нет области уведомлений: {e}"))?;
    watcher
        .call::<_, _, ()>("RegisterStatusNotifierItem", &(service.as_str()))
        .await
        .map_err(|e| format!("не удалось зарегистрировать значок: {e}"))?;
    Ok(conn)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn session() -> Option<zbus::blocking::Connection> {
        zbus::blocking::Connection::session().ok()
    }

    fn watcher_items(conn: &zbus::blocking::Connection) -> Option<Vec<String>> {
        let watcher = zbus::blocking::Proxy::new(
            conn,
            "org.kde.StatusNotifierWatcher",
            "/StatusNotifierWatcher",
            "org.kde.StatusNotifierWatcher",
        )
        .ok()?;
        watcher
            .get_property::<Vec<String>>("RegisteredStatusNotifierItems")
            .ok()
    }

    /// Пункт меню, разобранный во владеемые значения (для проверок).
    type OwnedLayout = (i32, HashMap<String, OwnedValue>, Vec<OwnedValue>);

    fn text(value: &Value<'_>) -> String {
        String::try_from(value).expect("строка в свойстве")
    }

    /// Раскладывает пункт меню на id, свойства и детей.
    fn split(item: OwnedValue) -> OwnedLayout {
        <OwnedLayout>::try_from(item).expect("пункт меню в формате (ia{sv}av)")
    }

    /// Копия разбора раскладки из панели COSMIC (cosmic-applet-status-area):
    /// дети в `av` приходят парами «сигнатура варианта + вложенный пункт».
    /// Если формат не совпадёт, тест поймает это раньше хоста.
    #[derive(Debug)]
    struct HostLayout(i32, HashMap<String, OwnedValue>, Vec<HostLayout>);

    impl<'a> serde::Deserialize<'a> for HostLayout {
        fn deserialize<D: serde::Deserializer<'a>>(deserializer: D) -> Result<Self, D::Error> {
            let (id, props, children) = <(
                i32,
                HashMap<String, OwnedValue>,
                Vec<(zbus::zvariant::Signature, Self)>,
            )>::deserialize(deserializer)?;
            Ok(Self(
                id,
                props,
                children.into_iter().map(|(_, child)| child).collect(),
            ))
        }
    }

    impl zbus::zvariant::Type for HostLayout {
        const SIGNATURE: &'static zbus::zvariant::Signature =
            <(i32, HashMap<String, Value<'static>>, Vec<Value<'static>>)>::SIGNATURE;
    }

    /// Регистрирует значок и проверяет и свойства значка, и его меню.
    ///
    /// Без сессионной шины или без хоста области уведомлений тест пропускается.
    #[test]
    fn registers_with_status_notifier_watcher() {
        let Some(conn) = session() else {
            eprintln!("нет сессионной шины D-Bus — тест пропущен");
            return;
        };
        let Some(before) = watcher_items(&conn) else {
            eprintln!("нет области уведомлений — тест пропущен");
            return;
        };

        let (commands, received) = async_channel::unbounded();
        install("RustDP", commands).expect("значок должен регистрироваться");

        let after = watcher_items(&conn).expect("список значков должен читаться");
        let added: Vec<&String> = after.iter().filter(|item| !before.contains(item)).collect();
        assert_eq!(
            added.len(),
            1,
            "должен появиться ровно один значок: {after:?}"
        );

        // Имя в списке — либо «<уникальное имя>», либо «<имя>/<путь>».
        let service = added[0]
            .split_once('/')
            .map(|(name, _)| name)
            .unwrap_or(added[0].as_str());

        // --- Свойства значка -------------------------------------------------
        let props =
            zbus::blocking::Proxy::new(&conn, service, ITEM_PATH, "org.kde.StatusNotifierItem")
                .expect("прокси значка");
        assert_eq!(props.get_property::<String>("IconName").unwrap(), "rustdp");
        assert_eq!(props.get_property::<String>("Id").unwrap(), "rustdp");
        assert_eq!(props.get_property::<String>("Title").unwrap(), "RustDP");
        assert!(!props.get_property::<bool>("ItemIsMenu").unwrap());
        assert_eq!(props.get_property::<String>("Status").unwrap(), "Active");
        assert_eq!(
            props.get_property::<OwnedObjectPath>("Menu").unwrap(),
            OwnedObjectPath::try_from(MENU_PATH).unwrap(),
            "значок должен ссылаться на объект меню"
        );

        // --- Интерфейс меню --------------------------------------------------
        let menu = zbus::blocking::Proxy::new(&conn, service, MENU_PATH, MENU_INTERFACE)
            .expect("прокси меню");
        assert_eq!(menu.get_property::<u32>("Version").unwrap(), MENU_VERSION);
        assert_eq!(menu.get_property::<String>("Status").unwrap(), "normal");
        assert_eq!(menu.get_property::<String>("TextDirection").unwrap(), "ltr");

        let layout: (u32, OwnedLayout) = menu
            .call("GetLayout", &(ROOT_ID, -1i32, Vec::<String>::new()))
            .expect("GetLayout");
        let (revision, root) = layout;
        assert_eq!(revision, MENU_REVISION);
        let (root_id, root_props, children) = root;
        assert_eq!(root_id, ROOT_ID);
        assert_eq!(text(&root_props["children-display"]), "submenu");
        assert_eq!(children.len(), MENU_ITEMS.len());

        // Пункты идут в объявленном порядке, разделители помечены типом.
        let mut labels = Vec::new();
        for (index, child) in children.into_iter().enumerate() {
            let (id, props, kids) = split(child);
            assert!(kids.is_empty(), "вложенных меню нет");
            assert_eq!(id, MENU_ITEMS[index].id);
            if MENU_ITEMS[index].command.is_none() {
                assert_eq!(text(&props["type"]), "separator");
                assert!(!props.contains_key("label"));
            } else {
                labels.push(text(&props["label"]));
            }
        }
        assert_eq!(
            labels,
            ["Показать окно", "Новая сессия", "Настройки", "Выход"]
        );

        // Раскладка читается тем же способом, что в панели COSMIC.
        let (_, host): (u32, HostLayout) = menu
            .call("GetLayout", &(ROOT_ID, -1i32, Vec::<String>::new()))
            .expect("GetLayout для панели COSMIC");
        assert_eq!(host.0, ROOT_ID);
        assert_eq!(host.2.len(), MENU_ITEMS.len());
        assert_eq!(text(&host.2[0].1["label"]), "Показать окно");
        assert_eq!(text(&host.2[1].1["type"]), "separator");
        assert_eq!(text(&host.2[5].1["label"]), "Выход");

        // Глубина 0 — только сам корень, без детей.
        let (_, shallow): (u32, OwnedLayout) = menu
            .call("GetLayout", &(ROOT_ID, 0i32, Vec::<String>::new()))
            .expect("GetLayout с глубиной 0");
        assert!(shallow.2.is_empty());

        // Фильтр propertyNames оставляет только запрошенные свойства.
        let (_, filtered): (u32, OwnedLayout) = menu
            .call("GetLayout", &(ROOT_ID, 1i32, vec!["label".to_string()]))
            .expect("GetLayout с фильтром");
        for child in filtered.2 {
            let (_, props, _) = split(child);
            for name in props.keys() {
                assert_eq!(name, "label");
            }
        }

        // Неизвестный пункт — ошибка, а не пустая раскладка.
        let unknown: zbus::Result<(u32, OwnedLayout)> =
            menu.call("GetLayout", &(999i32, -1i32, Vec::<String>::new()));
        assert!(unknown.is_err());

        // GetProperty отдаёт значение в варианте.
        let value: OwnedValue = menu
            .call("GetProperty", &(ROOT_ID, "children-display"))
            .expect("GetProperty");
        assert_eq!(text(&value), "submenu");

        // GetGroupProperties по пустому списку — все пункты, включая корень.
        let group: Vec<(i32, HashMap<String, OwnedValue>)> = menu
            .call(
                "GetGroupProperties",
                &(Vec::<i32>::new(), Vec::<String>::new()),
            )
            .expect("GetGroupProperties");
        assert_eq!(group.len(), MENU_ITEMS.len() + 1);
        assert_eq!(group[0].0, ROOT_ID);

        // AboutToShow: обновление не требуется, неизвестный id — ошибка.
        let needs_update: bool = menu.call("AboutToShow", &(ROOT_ID,)).expect("AboutToShow");
        assert!(!needs_update);
        let unknown: zbus::Result<bool> = menu.call("AboutToShow", &(999i32,));
        assert!(unknown.is_err());

        // Нажатие «Выход» приходит в приложение командой Quit.
        menu.call::<_, _, ()>("Event", &(6i32, "clicked", Value::from(0i32), 0u32))
            .expect("Event");
        assert_eq!(received.try_recv(), Ok(Command::Quit));

        // Разделитель и неизвестный пункт команд не порождают.
        menu.call::<_, _, ()>("Event", &(2i32, "clicked", Value::from(0i32), 0u32))
            .expect("Event на разделителе");
        assert!(received.try_recv().is_err());

        // Пакет событий: неизвестные id возвращаются, известные обрабатываются.
        let events: Vec<(i32, String, Value<'static>, u32)> = vec![
            (3i32, "clicked".to_string(), Value::from(0i32), 0u32),
            (999i32, "clicked".to_string(), Value::from(0i32), 0u32),
        ];
        let errors: Vec<i32> = menu.call("EventGroup", &(events,)).expect("EventGroup");
        assert_eq!(errors, [999]);
        assert_eq!(received.try_recv(), Ok(Command::NewSession));

        // В интроспекции объявлены все методы и сигналы интерфейса,
        // а раскладка имеет тип (ia{sv}av).
        let introspectable = zbus::blocking::Proxy::new(
            &conn,
            service,
            MENU_PATH,
            "org.freedesktop.DBus.Introspectable",
        )
        .expect("прокси интроспекции");
        let xml: String = introspectable.call("Introspect", &()).expect("Introspect");
        assert!(xml.contains("interface name=\"com.canonical.dbusmenu\""));
        for member in [
            "GetLayout",
            "GetGroupProperties",
            "GetProperty",
            "Event",
            "EventGroup",
            "AboutToShow",
            "AboutToShowGroup",
        ] {
            assert!(xml.contains(&format!("name=\"{member}\"")), "нет {member}");
        }
        assert!(xml.contains("(ia{sv}av)"), "тип раскладки не тот: {xml}");
        for signal in ["LayoutUpdated", "ItemsPropertiesUpdated"] {
            assert!(
                xml.contains(&format!("name=\"{signal}\"")),
                "нет сигнала {signal}"
            );
        }
    }
}
