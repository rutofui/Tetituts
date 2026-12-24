//! Subscribe to the session, sleep and service owner on one private logind
//! connection. Keep their D-Bus order through reconnects and late wakeups.
use super::logind::{DEST, MANAGER_IFACE, MANAGER_PATH};
use std::collections::HashMap;
use std::sync::mpsc::Sender;
use tetituts::ports::SessionEvent;
use zbus::{
    blocking::{fdo::DBusProxy, Connection, MessageIterator, Proxy},
    message::Type,
    zvariant::{OwnedObjectPath, OwnedValue},
    Error, MatchRule, Result,
};

const SESSION: &str = "org.freedesktop.login1.Session";
const PROPERTIES: &str = "org.freedesktop.DBus.Properties";
const BUS: &str = "org.freedesktop.DBus";

fn session_path(manager: &Proxy<'_>) -> Result<OwnedObjectPath> {
    manager
        .call("GetSessionByPID", &(std::process::id(),))
        .or_else(|err| match std::env::var("XDG_SESSION_ID") {
            Ok(id) if !id.is_empty() => manager.call("GetSession", &(id,)),
            _ => Err(err),
        })
}

fn property(properties: &Proxy<'_>, interface: &str, name: &str) -> Result<bool> {
    let value: OwnedValue = properties.call("Get", &(interface, name))?;
    Ok(bool::try_from(value)?)
}

pub(super) fn monitor(conn: &Connection, events: &Sender<SessionEvent>) -> Result<()> {
    let send = |event| {
        events
            .send(event)
            .map_err(|_| Error::Failure("Session closed".into()))
    };
    // This connection belongs only to this watcher. Subscribe at the bus, so
    // the three narrow matches all feed one inbox. Dropping the connection
    // removes every match, including after a partial subscription failure.
    let bus = DBusProxy::new(conn)?;
    let signals = MessageIterator::from(conn);
    bus.add_match_rule(
        MatchRule::builder()
            .msg_type(Type::Signal)
            .sender(BUS)?
            .interface(BUS)?
            .member("NameOwnerChanged")?
            .arg(0, DEST)?
            .build(),
    )?;
    let owner = bus.get_name_owner(DEST.try_into()?)?;
    let owner = owner.as_str();
    let manager = Proxy::new(conn, owner, MANAGER_PATH, MANAGER_IFACE)?;
    let path = session_path(&manager)?;
    for watched in [MANAGER_PATH, path.as_str()] {
        bus.add_match_rule(
            MatchRule::builder()
                .msg_type(Type::Signal)
                .sender(owner)?
                .path(watched)?
                .build(),
        )?;
    }
    let system = Proxy::new(conn, owner, MANAGER_PATH, PROPERTIES)?;
    let session = Proxy::new(conn, owner, path.as_str(), PROPERTIES)?;
    let locked = || property(&session, SESSION, "LockedHint");
    let active = || property(&session, SESSION, "Active");
    let status = |blocked| {
        send(if blocked {
            SessionEvent::Locked
        } else {
            SessionEvent::Unlocked
        })
    };

    // Both gates have to be restored, even if a previous connection vanished
    // while asleep. The engine starts locked and locks again before retrying.
    let sleeping = property(&system, MANAGER_IFACE, "PreparingForSleep")?;
    let mut screen_locked = locked()?;
    let mut foreground = active()?;
    if bus.get_name_owner(DEST.try_into()?)?.as_str() != owner {
        return Ok(());
    }
    send(if sleeping {
        SessionEvent::WillSleep
    } else {
        SessionEvent::DidWake
    })?;
    status(screen_locked || !foreground)?;

    for msg in signals {
        let msg = msg?;
        let header = msg.header();
        if header.message_type() != Type::Signal {
            continue;
        }
        let sender = header.sender().map(|n| n.as_str());
        let member = header.member().map(|n| n.as_str());
        let interface = header.interface().map(|n| n.as_str());
        let object = header.path().map(|n| n.as_str());
        if sender == Some(BUS) && interface == Some(BUS) && member == Some("NameOwnerChanged") {
            let (name, _, _): (String, String, String) = msg.body().deserialize()?;
            if name == DEST {
                return Ok(());
            }
        }
        // Ignore unrelated signals, including ones sent directly to us.
        if sender != Some(owner) {
            continue;
        }
        if object == Some(MANAGER_PATH) && interface == Some(MANAGER_IFACE) {
            match member {
                Some("PrepareForSleep") if msg.body().deserialize::<bool>()? => {
                    send(SessionEvent::WillSleep)?;
                }
                Some("PrepareForSleep") => {
                    screen_locked |= locked()?;
                    foreground = active()?;
                    status(screen_locked || !foreground)?;
                    send(SessionEvent::DidWake)?;
                }
                Some("SessionRemoved") => {
                    let (_, removed): (String, OwnedObjectPath) = msg.body().deserialize()?;
                    if removed == path {
                        return Ok(());
                    }
                }
                _ => {}
            }
            continue;
        }
        if object != Some(path.as_str()) {
            continue;
        }
        match (interface, member) {
            (Some(SESSION), Some("Lock")) => screen_locked = true,
            (Some(SESSION), Some("Unlock")) => {
                screen_locked = locked()?;
                foreground = active()?;
            }
            (Some(PROPERTIES), Some("PropertiesChanged")) => {
                let (name, changed, invalid): (String, HashMap<String, OwnedValue>, Vec<String>) =
                    msg.body().deserialize()?;
                let update = |k: &str| changed.contains_key(k) || invalid.iter().any(|n| n == k);
                if name != SESSION || !(update("LockedHint") || update("Active")) {
                    continue;
                }
                // A lock request can precede the property change. Switching
                // back to this desktop, by itself, cannot revoke that request.
                // Honor a blocking edge in the signal even if a later unlock
                // has already changed the value returned by Get. Recheck the
                // live values before reopening either gate.
                let announced = |key: &str| changed.get(key).map(bool::try_from).transpose();
                if update("LockedHint") {
                    screen_locked = announced("LockedHint")? == Some(true) || locked()?;
                }
                if update("Active") {
                    foreground = announced("Active")? != Some(false) && active()?;
                    if foreground {
                        screen_locked |= locked()?;
                    }
                }
            }
            _ => continue,
        }
        status(screen_locked || !foreground)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests;
