//! Clipboard portal fallback for compositors without a data-control manager.
//! Bind clipboard ownership and transfers to the exact RemoteDesktop session.
//! https://flatpak.github.io/xdg-desktop-portal/docs/doc-org.freedesktop.portal.Clipboard.html

use super::{
    classify, files_payload, read_selection, text_payload, unsupported, ClipCaps, ClipMeta,
    ClipRead, ClipWriteError, ClipboardBackend, Payload, TokenState, MAX_TEXT, MAX_URI_LIST,
    READ_TIMEOUT,
};
use ashpd::desktop::{
    clipboard::{Clipboard, SetSelectionOptions},
    remote_desktop::RemoteDesktop,
    Session,
};
use async_io::Timer;
use futures_lite::{future, StreamExt};
use futures_util::stream::FuturesUnordered;
use std::collections::HashMap;
use std::future::Future;
use std::io;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;
use zbus::zvariant::{OwnedObjectPath, OwnedValue, Value};

const CALL_TIMEOUT: Duration = Duration::from_millis(500);
const MAX_WRITES: usize = 8;

struct Access {
    clipboard: Clipboard,
    session: Arc<Session<RemoteDesktop>>,
    path: OwnedObjectPath,
}

/// Normal portal signals carry an array of strings (as). Some GNOME
/// backends return it inside a one-field structure ((as)). Decode the
/// entire list or none of it, including sensitivity and origin markers.
fn selection_mimes(mimes: OwnedValue) -> Option<Vec<String>> {
    let value = match Value::from(mimes) {
        Value::Structure(s) if s.fields().len() == 1 => s.into_fields().pop()?,
        v => v,
    };
    Vec::<String>::try_from(value).ok()
}

#[derive(Default)]
struct Selection {
    mimes: Vec<String>,
    payload: Option<Arc<Payload>>,
}

struct State {
    access: Option<Arc<Access>>,
    tokens: TokenState,
    selection: Selection,
}

impl State {
    fn owner_changed(&mut self, ours: bool, mimes: &[String]) {
        // Some portals omit the MIME list for the owner's own notification.
        // A late echo must never replace a more recent selection.
        if ours {
            return;
        }
        self.tokens.pending = None;
        self.tokens.on_selection(Some(mimes));
        self.selection = Selection {
            mimes: mimes.to_vec(),
            payload: None,
        };
    }

    fn published(&mut self, payload: Payload) {
        self.selection.mimes = payload.iter().map(|(mime, _)| (*mime).to_owned()).collect();
        if payload.is_empty() {
            self.selection.payload = None;
            self.tokens.on_own_clear();
        } else {
            self.selection.payload = Some(Arc::new(payload));
            self.tokens.on_own_write();
        }
    }

    fn release(&mut self) {
        self.access = None;
        self.selection = Selection::default();
    }
}

#[derive(Clone)]
pub(crate) struct Client {
    profile: String,
    state: Arc<Mutex<State>>,
}

pub(crate) struct Request {
    client: Client,
    access: Arc<Access>,
    signals: zbus::proxy::SignalStream<'static>,
}

pub(crate) struct Guard(Client, Arc<Access>);

impl Drop for Guard {
    fn drop(&mut self) {
        let mut state = self.0.lock();
        if state
            .access
            .as_ref()
            .is_some_and(|access| Arc::ptr_eq(access, &self.1))
        {
            state.release();
        }
    }
}

async fn bounded<T>(task: impl Future<Output = Result<T, ashpd::Error>>) -> io::Result<T> {
    future::or(async { task.await.map_err(io::Error::other) }, async {
        Timer::after(CALL_TIMEOUT).await;
        Err(io::ErrorKind::TimedOut.into())
    })
    .await
}

impl Client {
    pub(in crate::wayland) fn new(profile: &str) -> Self {
        Self {
            profile: profile.to_owned(),
            state: Arc::new(Mutex::new(State {
                access: None,
                tokens: TokenState::new(),
                selection: Selection::default(),
            })),
        }
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Request access before Start. Subscribe before requesting so an initial
    /// selection cannot fall between the consent response and the listener.
    pub(crate) async fn request(
        self,
        rd: &RemoteDesktop,
        session: Arc<Session<RemoteDesktop>>,
    ) -> Option<Request> {
        let clipboard = bounded(Clipboard::with_connection(rd.connection().clone()))
            .await
            .ok()?;
        let signals = clipboard.receive_all_signals().await.ok()?;
        let path = crate::wayland::portal_wait::session_path(session.as_ref()).ok()?;
        bounded(clipboard.request(session.as_ref(), Default::default()))
            .await
            .ok()?;
        Some(Request {
            client: self,
            access: Arc::new(Access {
                clipboard,
                session,
                path,
            }),
            signals,
        })
    }

    fn publish(&self, payload: Payload, expect: u64, clear: bool) -> Result<u64, ClipWriteError> {
        let state = self.lock();
        let access = state
            .access
            .clone()
            .ok_or_else(|| ClipWriteError::Io(unsupported()))?;
        if !state.tokens.is(expect) || (clear && state.selection.payload.is_none()) {
            return Err(ClipWriteError::Changed);
        }
        drop(state);
        let mimes: Vec<_> = payload.iter().map(|(mime, _)| *mime).collect();
        let options = SetSelectionOptions::default().set_mime_types(&mimes);
        zbus::block_on(bounded(
            access
                .clipboard
                .set_selection(access.session.as_ref(), options),
        ))
        .map_err(ClipWriteError::Io)?;
        let mut state = self.lock();
        if !state.tokens.is(expect)
            || !state
                .access
                .as_ref()
                .is_some_and(|current| Arc::ptr_eq(current, &access))
        {
            return Err(ClipWriteError::Changed);
        }
        state.published(payload);
        Ok(state.tokens.token)
    }
}

impl Request {
    /// Called only for an explicit clipboard_enabled grant from Start.
    pub(crate) fn activate(self) -> Option<Guard> {
        let guard = Guard(self.client.clone(), self.access.clone());
        self.client.lock().access = Some(self.access.clone());
        std::thread::Builder::new()
            .name("tetituts-wl-portal-clipboard".into())
            .spawn(move || {
                let _release = Guard(self.client.clone(), self.access.clone());
                zbus::block_on(self.serve());
            })
            .ok()?;
        Some(guard)
    }

    async fn serve(mut self) {
        let Ok(closed) = self.access.session.receive_closed().await else {
            return;
        };
        let mut closed = std::pin::pin!(closed);
        let current = || {
            self.client
                .lock()
                .access
                .as_ref()
                .is_some_and(|access| Arc::ptr_eq(access, &self.access))
        };
        let mut writes = FuturesUnordered::new();
        while current() {
            // Keep handling revocation and ownership changes while a slow
            // paste target holds a pipe open. Dropping the queue closes all
            // its fds. Never leave detached writers behind on session close.
            let signal = future::or(
                async {
                    let _ = closed.next().await;
                    None
                },
                future::or(
                    async {
                        if writes.is_empty() {
                            future::pending().await
                        } else {
                            writes.next().await;
                            Some(None)
                        }
                    },
                    future::or(async { self.signals.next().await.map(Some) }, async {
                        Timer::after(Duration::from_millis(100)).await;
                        Some(None)
                    }),
                ),
            )
            .await;
            let Some(message) = signal else { break };
            let Some(message) = message else { continue };
            if !current() {
                break;
            }
            let body = message.body();
            match message.header().member().map(|v| v.as_str()) {
                Some("SelectionOwnerChanged") => {
                    let Ok((path, mut change)) =
                        body.deserialize::<(OwnedObjectPath, HashMap<String, OwnedValue>)>()
                    else {
                        continue;
                    };
                    if path != self.access.path {
                        continue;
                    }
                    let ours = change
                        .remove("session_is_owner")
                        .is_some_and(|v| bool::try_from(v) == Ok(true));
                    let mimes = change
                        .remove("mime_types")
                        .and_then(selection_mimes)
                        .unwrap_or_default();
                    let mut state = self.client.lock();
                    if state
                        .access
                        .as_ref()
                        .is_some_and(|a| Arc::ptr_eq(a, &self.access))
                    {
                        state.owner_changed(ours, &mimes);
                    }
                }
                Some("SelectionTransfer") => {
                    let Ok((path, mime, serial)) =
                        body.deserialize::<(OwnedObjectPath, String, u32)>()
                    else {
                        continue;
                    };
                    if path != self.access.path {
                        continue;
                    }
                    if writes.len() >= MAX_WRITES {
                        let _ = bounded(self.access.clipboard.selection_write_done(
                            self.access.session.as_ref(),
                            serial,
                            false,
                        ))
                        .await;
                        continue;
                    }
                    let payload = self.client.lock().selection.payload.clone();
                    writes.push(self.access.transfer(&self.client, serial, mime, payload));
                }
                _ => {}
            }
        }
    }
}

impl Access {
    async fn transfer(
        &self,
        client: &Client,
        serial: u32,
        mime: String,
        payload: Option<Arc<Payload>>,
    ) {
        let send = async {
            let payload = payload.as_ref().ok_or_else(unsupported)?;
            let (_, bytes) = payload
                .iter()
                .find(|(m, _)| *m == mime)
                .ok_or_else(unsupported)?;
            let fd = bounded(
                self.clipboard
                    .selection_write(self.session.as_ref(), serial),
            )
            .await?;
            let lost = async {
                while client
                    .lock()
                    .selection
                    .payload
                    .as_ref()
                    .is_some_and(|p| Arc::ptr_eq(p, payload))
                {
                    Timer::after(Duration::from_millis(50)).await;
                }
                Err(io::ErrorKind::Interrupted.into())
            };
            future::or(lost, super::write_pipe(fd.into(), bytes)).await
        };
        let success = send.await.is_ok();
        let _ = bounded(self.clipboard.selection_write_done(
            self.session.as_ref(),
            serial,
            success,
        ))
        .await;
    }
}

impl ClipboardBackend for Client {
    fn caps(&self) -> ClipCaps {
        let ready = self.lock().access.is_some();
        ClipCaps {
            text: ready,
            files: ready,
        }
    }

    fn change_token(&self) -> u64 {
        let state = self.lock();
        if state.access.is_some() {
            state.tokens.token
        } else {
            0
        }
    }

    fn peek(&self) -> io::Result<ClipMeta> {
        let state = self.lock();
        state.access.as_ref().ok_or_else(unsupported)?;
        let c = classify(&state.selection.mimes);
        Ok(ClipMeta {
            token: state.tokens.token,
            kind: c.kind,
            sensitive: c.sensitive,
            ours: c.ours,
        })
    }

    fn read(&self) -> io::Result<ClipRead> {
        let (access, token, mimes, own) = {
            let state = self.lock();
            (
                state.access.clone().ok_or_else(unsupported)?,
                state.tokens.token,
                state.selection.mimes.clone(),
                state.selection.payload.clone(),
            )
        };
        let result = read_selection(token, Some(&mimes), |mime, cap| {
            if let Some(payload) = own.as_ref() {
                return payload
                    .iter()
                    .find(|(m, _)| *m == mime)
                    .map(|(_, data)| data.clone())
                    .ok_or_else(unsupported);
            }
            let fd = zbus::block_on(bounded(
                access
                    .clipboard
                    .selection_read(access.session.as_ref(), mime),
            ))?;
            super::read_limited(fd, cap, READ_TIMEOUT)
        })?;
        if token != self.change_token() {
            return Err(io::Error::other("The clipboard changed while being read"));
        }
        Ok(result)
    }

    fn write_text(&mut self, text: &str, expect: u64) -> Result<u64, ClipWriteError> {
        if text.len() > MAX_TEXT {
            return Err(ClipWriteError::Io(io::ErrorKind::InvalidInput.into()));
        }
        self.publish(text_payload(text, &self.profile), expect, false)
    }

    fn write_files(&mut self, paths: &[PathBuf], expect: u64) -> Result<u64, ClipWriteError> {
        let payload = files_payload(paths, &self.profile).map_err(ClipWriteError::Io)?;
        if payload.iter().any(|(_, bytes)| bytes.len() > MAX_URI_LIST) {
            return Err(ClipWriteError::Io(io::ErrorKind::InvalidInput.into()));
        }
        self.publish(payload, expect, false)
    }

    fn clear_if_token(&mut self, token: u64) -> io::Result<bool> {
        match self.publish(Vec::new(), token, true) {
            Ok(_) => Ok(true),
            Err(ClipWriteError::Changed) => Ok(false),
            Err(ClipWriteError::Io(e)) => Err(e),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn portal_formats_keep_private_markers_and_reject_partial_lists() {
        let typed = |v| selection_mimes(OwnedValue::try_from(v).unwrap());
        let types = vec!["text/plain", super::super::MIME_SENSITIVE];
        for value in [Value::from(types.clone()), Value::from((types.clone(),))] {
            let mimes = typed(value).unwrap();
            assert_eq!(mimes, types);
            assert!(classify(&mimes).sensitive);
        }
        assert!(typed(Value::from(("text/plain",))).is_none());
        assert!(typed(Value::from((vec!["text/plain"], true))).is_none());
        assert!(typed(Value::from(vec![1u32])).is_none());
    }

    #[test]
    fn pending_or_denied_access_is_inert() {
        let mut client = Client::new("test");
        assert_eq!(client.caps(), ClipCaps::default());
        assert_eq!(client.change_token(), 0);
        assert_eq!(
            client.peek().unwrap_err().kind(),
            io::ErrorKind::Unsupported
        );
        assert!(client.read().is_err());
        assert!(client.write_text("draft", 0).is_err());
        assert!(client.clear_if_token(0).is_err());
    }

    #[test]
    fn ownership_loss_invalidates_echoes_and_discards_data() {
        let client = Client::new("test");
        let mut state = client.lock();
        state.published(text_payload("note", "test"));
        let token = state.tokens.token;
        state.owner_changed(true, &[]);
        assert!(state.tokens.is(token));
        assert!(classify(&state.selection.mimes).ours);
        state.owner_changed(
            false,
            &["text/plain".into(), super::super::MIME_SENSITIVE.into()],
        );
        assert!(!state.tokens.is(token));
        assert!(state.selection.payload.is_none());
        assert!(classify(&state.selection.mimes).sensitive);
        state.owner_changed(true, &[]);
        assert!(classify(&state.selection.mimes).sensitive);
        state.release();
        assert!(state.selection.mimes.is_empty());
    }
}
