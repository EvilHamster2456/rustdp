//! Значок приложения в области уведомлений (StatusNotifierItem).
//!
//! Отдельный поток держит на сессии D-Bus объект `org.kde.StatusNotifierItem`
//! и регистрируется в `org.kde.StatusNotifierWatcher`. Хост (панель COSMIC,
//! KDE, GNOME с расширением) показывает значок; левый клик по нему
//! активирует приложение — обработчик `activate` в [`crate::app`] показывает
//! окно.
//!
//! Собственного меню у значка нет: `Menu` указывает на заглушку
//! `/NO_DBUSMENU` (так поступают многие приложения). Выход — через окно.

use std::sync::mpsc;
use std::time::Duration;

use zbus::zvariant::OwnedObjectPath;

/// Путь объекта SNI на шине.
const ITEM_PATH: &str = "/StatusNotifierItem";
/// Заглушка свойства `Menu`: контекстное меню не предоставляем.
const NO_MENU: &str = "/NO_DBUSMENU";
/// Сколько ждём регистрации, прежде чем считать, что области уведомлений нет.
const REGISTER_TIMEOUT: Duration = Duration::from_secs(5);
/// Растровое изображение значка в формате SNI: ширина, высота, ARGB32.
type Pixmap = Vec<(i32, i32, Vec<u8>)>;
/// Свойство ToolTip: иконка, пиксмапы, заголовок, подзаголовок.
type ToolTip = (String, Pixmap, String, String);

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

    #[zbus(property)]
    fn menu(&self) -> OwnedObjectPath {
        NO_MENU
            .try_into()
            .unwrap_or_else(|_| unreachable!("путь заглушки корректен"))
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

/// Регистрирует значок в области уведомлений.
///
/// Возвращает ошибку, если в системе нет шины или хоста области уведомлений —
/// тогда окно скрывать нельзя, иначе его будет не вернуть.
pub fn install(title: &str) -> Result<(), String> {
    let item = Item {
        title: title.to_string(),
    };
    let (tx, rx) = mpsc::channel();
    std::thread::Builder::new()
        .name("rustdp-tray".into())
        .spawn(move || {
            async_io::block_on(async move {
                match register(item).await {
                    Ok(conn) => {
                        let _ = tx.send(Ok(()));
                        // Держим соединение (и объект на шине) до конца процесса.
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

async fn register(item: Item) -> Result<zbus::Connection, String> {
    let conn = zbus::Connection::session()
        .await
        .map_err(|e| format!("нет соединения с D-Bus: {e}"))?;
    conn.object_server()
        .at(ITEM_PATH, item)
        .await
        .map_err(|e| format!("не удалось создать значок: {e}"))?;

    // Регистрируемся по уникальному имени своего соединения: объект SNI
    // живёт именно на нём (а не на соединении GtkApplication).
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

    /// Регистрирует значок и проверяет, что хост его видит с нашими свойствами.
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

        install("RustDP").expect("значок должен регистрироваться");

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
        let props =
            zbus::blocking::Proxy::new(&conn, service, ITEM_PATH, "org.kde.StatusNotifierItem")
                .expect("прокси значка");
        assert_eq!(props.get_property::<String>("IconName").unwrap(), "rustdp");
        assert_eq!(props.get_property::<String>("Id").unwrap(), "rustdp");
        assert_eq!(props.get_property::<String>("Title").unwrap(), "RustDP");
        assert!(!props.get_property::<bool>("ItemIsMenu").unwrap());
        assert_eq!(props.get_property::<String>("Status").unwrap(), "Active");
    }
}
