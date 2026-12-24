//! End a subscription even when BlueZ cannot call Release or StopNotify.
//! Each watch owns its match rules and a cancellation handle. A retired
//! watch can close only its own pipe or advertisement, never a new one.
use super::*;
use futures_lite::{future, StreamExt};
use zbus::MessageStream;

const DBUS: &str = "org.freedesktop.DBus";
const PROPERTIES: &str = "org.freedesktop.DBus.Properties";
const OBJECT_MANAGER: &str = "org.freedesktop.DBus.ObjectManager";

pub(super) struct Watch {
    // Dropping the only sender wakes the worker even on a quiet bus.
    _stop: async_channel::Sender<()>,
}

fn signals(conn: &Connection, rule: MatchRule<'_>) -> io::Result<MessageStream> {
    MessageIterator::for_match_rule(rule, conn, None)
        .map(MessageIterator::into_inner)
        .map_err(zb)
}

pub(super) fn advertising(conn: &Connection, adapter: &str, state: Shared) -> io::Result<Watch> {
    listen(conn, adapter, None, future::pending(), move || {
        stop_advertising(&state)
    })
}

pub(super) fn notifications(
    conn: &Connection,
    dev: &str,
    tx: String,
    driver: PipeDriver,
) -> io::Result<Watch> {
    let (adapter, _) = dev
        .rsplit_once('/')
        .ok_or_else(|| other("BLE: invalid device path"))?;
    let rule = MatchRule::builder()
        .msg_type(MsgType::Signal)
        .sender(BLUEZ)
        .and_then(|r| r.interface(PROPERTIES))
        .and_then(|r| r.member("PropertiesChanged"))
        .and_then(|r| r.path_namespace(dev))
        .map_err(zb)?
        .build();
    let mut updates = signals(conn, rule)?;
    let device = dev.to_owned();
    let pipe = driver.clone();
    let receive = async move {
        while let Some(Ok(msg)) = updates.next().await {
            if pipe.is_closed() {
                break;
            }
            let header = msg.header();
            let Some(path) = header.path() else { continue };
            let Ok((iface, changed, _)) = msg.body().deserialize::<(String, Props, Vec<String>)>()
            else {
                continue;
            };
            if iface == CHAR && path.as_str() == tx {
                if let Some(v) = changed.get("Value").and_then(bytes) {
                    if !pipe.deliver(v) {
                        break;
                    }
                }
            } else if iface == DEVICE
                && path.as_str() == device
                && (b(&changed, "Connected") == Some(false)
                    || b(&changed, "ServicesResolved") == Some(false))
            {
                break;
            }
        }
    };
    listen(conn, adapter, Some(dev.to_owned()), receive, move || {
        driver.close()
    })
}

fn listen(
    conn: &Connection,
    adapter: &str,
    device: Option<String>,
    receive: impl std::future::Future<Output = ()> + Send + 'static,
    lost: impl FnOnce() + Send + 'static,
) -> io::Result<Watch> {
    let mut owner = signals(
        conn,
        MatchRule::builder()
            .msg_type(MsgType::Signal)
            .sender(DBUS)
            .and_then(|r| r.interface(DBUS))
            .and_then(|r| r.member("NameOwnerChanged"))
            .and_then(|r| r.add_arg(BLUEZ))
            .map_err(zb)?
            .build(),
    )?;
    let mut power = signals(
        conn,
        MatchRule::builder()
            .msg_type(MsgType::Signal)
            .sender(BLUEZ)
            .and_then(|r| r.interface(PROPERTIES))
            .and_then(|r| r.member("PropertiesChanged"))
            .and_then(|r| r.path(adapter))
            .and_then(|r| r.add_arg(ADAPTER))
            .map_err(zb)?
            .build(),
    )?;
    let mut removed = signals(
        conn,
        MatchRule::builder()
            .msg_type(MsgType::Signal)
            .sender(BLUEZ)
            .and_then(|r| r.interface(OBJECT_MANAGER))
            .and_then(|r| r.member("InterfacesRemoved"))
            .map_err(zb)?
            .build(),
    )?;
    let adapter = adapter.to_owned();
    let switched_off = async move {
        while let Some(Ok(msg)) = power.next().await {
            if let Ok((_, changed, invalidated)) =
                msg.body().deserialize::<(String, Props, Vec<String>)>()
            {
                if b(&changed, "Powered") == Some(false)
                    || invalidated.iter().any(|k| k == "Powered")
                {
                    break;
                }
            }
        }
    };
    let unplugged = async move {
        while let Some(Ok(msg)) = removed.next().await {
            let Ok((path, interfaces)) = msg.body().deserialize::<(OwnedObjectPath, Vec<String>)>()
            else {
                continue;
            };
            let lost_adapter = path.as_str() == adapter
                && interfaces
                    .iter()
                    .any(|i| i == ADAPTER || (device.is_none() && (i == ADV_MGR || i == GATT_MGR)));
            let lost_device =
                device.as_deref() == Some(path.as_str()) && interfaces.iter().any(|i| i == DEVICE);
            if lost_adapter || lost_device {
                break;
            }
        }
    };
    let restart = async move {
        let _ = owner.next().await;
    };
    let interrupted = future::or(
        future::or(restart, switched_off),
        future::or(unplugged, receive),
    );
    let (stop, cancelled) = async_channel::bounded(1);
    thread::Builder::new()
        .name("tetituts-bluez-watch".into())
        .spawn(move || {
            future::block_on(future::or(
                async {
                    let _ = cancelled.recv().await;
                },
                async {
                    interrupted.await;
                    lost();
                },
            ));
        })?;
    Ok(Watch { _stop: stop })
}
