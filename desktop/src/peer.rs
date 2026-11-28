use base64::prelude::*;
use serde::{Deserialize, Serialize};
use std::io;
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::sync::mpsc::{self, Receiver, Sender, SyncSender, TryRecvError, TrySendError};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};
use tetituts::control_session::{run_controller, ControlTarget};
use tetituts::discovery::{LanAdvertisement, ManualEndpoint};
use tetituts::identity::{Identity, SERVER_NAME};
use tetituts::lease::{Control, Input};
use tetituts::pairing::MAX_CERTIFICATE_BYTES;
use tetituts::transport::{Channel, Connection, Credentials, ShutdownHandle};
use zeroize::Zeroizing;

#[cfg(target_os = "macos")]
use crate::macos_input::MacInput as NativeInput;
#[cfg(target_os = "windows")]
use crate::windows_input::WinInput as NativeInput;
#[cfg(target_os = "linux")]
use crate::x11_input::X11Input as NativeInput;

const IO_TIMEOUT: Duration = Duration::from_secs(2);
const ACCEPT_TIMEOUT: Duration = Duration::from_secs(60);
const SERVICE: &str = "local.tetituts.desktop";
const DEFAULT_PORT: u16 = 24832;

#[derive(Serialize)]
pub struct PublicIdentity {
    certificate: String,
    fingerprint: String,
}

#[derive(Clone, Copy, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Role {
    Receiver,
    Controller,
}

#[derive(Clone, Serialize)]
pub struct PeerStatus {
    state: &'static str,
    message: String,
    role: Option<Role>,
}

struct Active {
    stop: Sender<()>,
    socket: Option<ShutdownHandle>,
    input: Option<SyncSender<Input>>,
}

struct Session {
    status: PeerStatus,
    active: Option<Active>,
}

#[derive(Clone)]
pub struct DeviceRuntime {
    identity: Arc<Mutex<Option<Identity>>>,
    session: Arc<Mutex<Session>>,
    adapter: Arc<Mutex<Option<(ControlTarget, NativeInput)>>>,
}

impl Default for DeviceRuntime {
    fn default() -> Self {
        Self {
            identity: Default::default(),
            session: Arc::new(Mutex::new(Session {
                status: PeerStatus {
                    state: "idle",
                    message: "Belum ada sesi.".into(),
                    role: None,
                },
                active: None,
            })),
            adapter: Default::default(),
        }
    }
}

fn credential_identity() -> Result<Identity, String> {
    let entry = keyring::Entry::new(SERVICE, "device-identity-v1").map_err(|e| e.to_string())?;
    match entry.get_secret() {
        Ok(secret) => {
            Identity::from_credential_record(&Zeroizing::new(secret)).map_err(|e| e.to_string())
        }
        Err(keyring::Error::NoEntry) => {
            let identity = Identity::generate().map_err(|e| e.to_string())?;
            entry
                .set_secret(&identity.credential_record())
                .map_err(|e| e.to_string())?;
            Ok(identity)
        }
        Err(error) => Err(format!(
            "Penyimpanan kredensial terkunci atau tidak tersedia: {error}"
        )),
    }
}

fn with_identity<T>(
    state: &DeviceRuntime,
    action: impl FnOnce(&Identity) -> Result<T, String>,
) -> Result<T, String> {
    let mut slot = state
        .identity
        .lock()
        .map_err(|_| "Identitas tidak tersedia.")?;
    if slot.is_none() {
        *slot = Some(credential_identity()?);
    }
    action(slot.as_ref().expect("initialized identity"))
}

fn parse_fingerprint(value: &str) -> Result<[u8; 32], String> {
    let value = value.trim();
    if value.len() != 64 || !value.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return Err("Masukkan 64 digit hex fingerprint SHA-256 yang sudah diverifikasi.".into());
    }
    let mut result = [0; 32];
    for (index, byte) in result.iter_mut().enumerate() {
        *byte = u8::from_str_radix(&value[index * 2..index * 2 + 2], 16)
            .map_err(|_| "Fingerprint tidak valid.")?;
    }
    Ok(result)
}

fn peer_credentials(
    state: &DeviceRuntime,
    certificate: &str,
    fingerprint: &str,
) -> Result<Credentials, String> {
    let certificate = certificate.trim();
    if certificate.len() > MAX_CERTIFICATE_BYTES.div_ceil(3) * 4 {
        return Err("Sertifikat perangkat terlalu besar.".into());
    }
    let certificate = BASE64_STANDARD
        .decode(certificate)
        .map_err(|_| "Sertifikat Base64 tidak valid.")?;
    let expected = parse_fingerprint(fingerprint)?;
    with_identity(state, |identity| {
        identity
            .credentials_for(certificate.into(), &expected)
            .map_err(|error| error.to_string())
    })
}

#[tauri::command]
pub async fn device_identity(
    state: tauri::State<'_, DeviceRuntime>,
) -> Result<PublicIdentity, String> {
    let state = state.inner().clone();
    tauri::async_runtime::spawn_blocking(move || {
        with_identity(&state, |identity| {
            Ok(PublicIdentity {
                certificate: BASE64_STANDARD.encode(identity.certificate()),
                fingerprint: identity
                    .fingerprint()
                    .iter()
                    .map(|byte| format!("{byte:02x}"))
                    .collect(),
            })
        })
    })
    .await
    .map_err(|error| error.to_string())?
}

fn awaiting_connection(listener: &TcpListener, stop: &Receiver<()>) -> io::Result<TcpStream> {
    listener.set_nonblocking(true)?;
    let expires = Instant::now() + ACCEPT_TIMEOUT;
    while Instant::now() < expires {
        if stop.try_recv() != Err(TryRecvError::Empty) {
            return Err(io::ErrorKind::Interrupted.into());
        }
        match listener.accept() {
            Ok((socket, _)) => {
                socket.set_nonblocking(false)?;
                return Ok(socket);
            }
            Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                thread::sleep(Duration::from_millis(20))
            }
            Err(error) => return Err(error),
        }
    }
    Err(io::ErrorKind::TimedOut.into())
}

fn dial(endpoint: &str, stop: &Receiver<()>) -> io::Result<TcpStream> {
    let timeout = Instant::now() + IO_TIMEOUT;
    let mut result = Err(io::Error::new(
        io::ErrorKind::InvalidInput,
        "alamat tidak ditemukan",
    ));
    for address in ManualEndpoint::parse(endpoint, DEFAULT_PORT)?
        .resolve()?
        .into_iter()
        .take(16)
    {
        if stop.try_recv() != Err(TryRecvError::Empty) {
            return Err(io::ErrorKind::Interrupted.into());
        }
        let remaining = timeout.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return Err(io::ErrorKind::TimedOut.into());
        }
        result = TcpStream::connect_timeout(&address, remaining);
        if result.is_ok() {
            break;
        }
    }
    result
}

fn connected(
    state: &DeviceRuntime,
    connection: &Connection,
    stop: &Receiver<()>,
) -> Result<(), String> {
    let mut session = state
        .session
        .lock()
        .map_err(|_| "Status sesi tidak tersedia.")?;
    if stop.try_recv() != Err(TryRecvError::Empty) {
        return Err("Sesi dibatalkan.".into());
    }
    let active = session.active.as_mut().ok_or("Sesi dibatalkan.")?;
    active.socket = Some(connection.shutdown_handle().map_err(|e| e.to_string())?);
    session.status.state = "active";
    session.status.message = "Peer terautentikasi. Jalur kendali tersambung.".into();
    Ok(())
}

fn run_receiver(
    state: &DeviceRuntime,
    address: SocketAddr,
    credentials: Credentials,
    stop: Receiver<()>,
    announce: bool,
) -> Result<(), String> {
    if stop.try_recv() != Err(TryRecvError::Empty) {
        return Ok(());
    }
    let mut adapter = state
        .adapter
        .lock()
        .map_err(|_| "Adaptor kendali tidak tersedia.")?;
    if adapter.as_ref().is_none_or(|(target, input)| {
        !target.has_pending_releases() && !native_cleanup_pending(input)
    }) {
        *adapter = Some((
            ControlTarget::new(Duration::from_millis(750)).expect("valid lease duration"),
            NativeInput::arm()
                .map_err(|error| format!("Pengiriman input tidak tersedia: {error:?}"))?,
        ));
    }
    let (target, input) = adapter.as_mut().expect("initialized adapter");
    finish_native_cleanup(input)?;
    let apply = |event| {
        input
            .dispatch(event)
            .map_err(|error| io::Error::other(format!("{error:?}")))
    };
    target
        .retry_releases(apply)
        .map_err(|e| format!("Pembersihan tombol tertunda: {e}"))?;
    let listener =
        TcpListener::bind(address).map_err(|e| format!("Gagal mendengarkan di {address}: {e}"))?;
    let _advertisement = if announce {
        let suffix = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_err(|e| e.to_string())?
            .as_millis();
        let instance = format!("Tetituts {}", std::process::id());
        let hostname = format!("tetituts-{:x}-{suffix:x}.local.", std::process::id());
        Some(
            LanAdvertisement::start(&listener, &instance, &hostname)
                .map_err(|e| format!("Gagal mengumumkan perangkat di LAN: {e}"))?,
        )
    } else {
        None
    };
    if let Ok(mut session) = state.session.lock() {
        if session.status.state == "waiting" {
            session.status.message = format!("Menunggu perangkat di {address}.");
        }
    }
    let socket = awaiting_connection(&listener, &stop).map_err(|e| e.to_string())?;
    let connection = credentials
        .accept(socket, IO_TIMEOUT)
        .map_err(|e| format!("Autentikasi gagal: {e}"))?;
    connected(state, &connection, &stop)?;
    let result = target
        .run_authorized(connection, stop, |event| {
            input
                .dispatch(event)
                .map_err(|error| io::Error::other(format!("{error:?}")))
        })
        .map_err(|e| e.to_string());
    finish_native_cleanup(input).and(result)
}

#[cfg(target_os = "linux")]
fn native_cleanup_pending(input: &NativeInput) -> bool {
    input.has_pending_scroll()
}

#[cfg(not(target_os = "linux"))]
fn native_cleanup_pending(_: &NativeInput) -> bool {
    false
}

#[cfg(target_os = "linux")]
fn finish_native_cleanup(input: &mut NativeInput) -> Result<(), String> {
    input.release_scroll()
}

#[cfg(not(target_os = "linux"))]
fn finish_native_cleanup(_: &mut NativeInput) -> Result<(), String> {
    Ok(())
}

fn run_sender(
    state: &DeviceRuntime,
    endpoint: &str,
    credentials: Credentials,
    stop: Receiver<()>,
    input: Receiver<Input>,
) -> Result<(), String> {
    let socket = dial(endpoint, &stop).map_err(|e| format!("Koneksi gagal: {e}"))?;
    let connection = credentials
        .connect(
            socket,
            SERVER_NAME
                .try_into()
                .map_err(|_| "Nama TLS tidak valid.")?,
            Channel::Control,
            IO_TIMEOUT,
        )
        .map_err(|e| format!("Autentikasi gagal: {e}"))?;
    connected(state, &connection, &stop)?;
    run_controller(connection, input, stop, Duration::from_millis(200)).map_err(|e| e.to_string())
}

#[tauri::command]
pub fn start_peer(
    state: tauri::State<'_, DeviceRuntime>,
    role: Role,
    endpoint: String,
    certificate: String,
    fingerprint: String,
    announce: Option<bool>,
) -> Result<(), String> {
    let endpoint = endpoint.trim().to_owned();
    if endpoint.is_empty() || endpoint.len() > 320 {
        return Err("Masukkan alamat dan port yang valid.".into());
    }
    let receiver_address = match role {
        Role::Receiver => Some(
            endpoint
                .parse::<SocketAddr>()
                .map_err(|_| "Alamat penerima harus IP:port.")?,
        ),
        Role::Controller => None,
    };
    if receiver_address.is_some_and(|address| address.port() == 0) {
        return Err("Pilih port penerima yang lebih besar dari nol.".into());
    }
    let runtime = state.inner().clone();
    let mut session = runtime
        .session
        .lock()
        .map_err(|_| "Status sesi tidak tersedia.")?;
    if session.active.is_some() {
        return Err("Hentikan sesi saat ini terlebih dahulu.".into());
    }
    if crate::identify::identifying() {
        return Err("Tunggu hingga nomor monitor ditutup.".into());
    }
    let (stop, stopped) = mpsc::channel();
    let (input, queued) = mpsc::sync_channel(64);
    session.active = Some(Active {
        stop,
        socket: None,
        input: matches!(role, Role::Controller).then_some(input),
    });
    session.status = PeerStatus {
        state: "waiting",
        message: match role {
            Role::Receiver => "Menyiapkan penerima dan menunggu peer.",
            Role::Controller => "Menghubungi peer.",
        }
        .into(),
        role: Some(role),
    };
    let worker_state = runtime.clone();
    let worker = thread::Builder::new()
        .name("tetituts-peer".into())
        .spawn(move || {
            let result = (|| {
                let credentials = peer_credentials(&worker_state, &certificate, &fingerprint)?;
                match receiver_address {
                    Some(address) => run_receiver(
                        &worker_state,
                        address,
                        credentials,
                        stopped,
                        announce.unwrap_or(false),
                    ),
                    None => run_sender(&worker_state, &endpoint, credentials, stopped, queued),
                }
            })();
            let cleanup_pending = worker_state
                .adapter
                .lock()
                .map(|adapter| {
                    adapter.as_ref().is_some_and(|(target, input)| {
                        target.has_pending_releases() || native_cleanup_pending(input)
                    })
                })
                .unwrap_or(true);
            if let Ok(mut session) = worker_state.session.lock() {
                let stopped_locally = session.status.state == "stopping";
                session.active = None;
                session.status = match result {
                    Err(error) if !stopped_locally || cleanup_pending => PeerStatus {
                        state: "failed",
                        message: error,
                        role: Some(role),
                    },
                    _ => PeerStatus {
                        state: "idle",
                        message: "Sesi berakhir.".into(),
                        role: None,
                    },
                };
            }
        });
    if let Err(error) = worker {
        session.active = None;
        session.status = PeerStatus {
            state: "failed",
            message: error.to_string(),
            role: Some(role),
        };
        return Err(error.to_string());
    }
    Ok(())
}

fn stop(session: &mut Session) {
    if session.status.state == "stopping" {
        return;
    }
    if let Some(active) = &session.active {
        let _ = active.stop.send(());
        if let Some(socket) = &active.socket {
            let _ = socket.shutdown();
        }
        session.status.state = "stopping";
        session.status.message = "Menghentikan kendali.".into();
    }
}

#[tauri::command]
pub fn stop_peer(state: tauri::State<'_, DeviceRuntime>) -> Result<(), String> {
    state.request_stop()
}

impl DeviceRuntime {
    pub fn request_stop(&self) -> Result<(), String> {
        let mut session = self
            .session
            .lock()
            .map_err(|_| "Status sesi tidak tersedia.")?;
        stop(&mut session);
        Ok(())
    }

    pub fn has_active_session(&self) -> bool {
        self.session
            .lock()
            .map(|session| session.active.is_some())
            .unwrap_or(true)
    }
}

#[tauri::command]
pub fn peer_status(state: tauri::State<'_, DeviceRuntime>) -> Result<PeerStatus, String> {
    state
        .session
        .lock()
        .map(|session| session.status.clone())
        .map_err(|_| "Status sesi tidak tersedia.".into())
}

#[derive(Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ControlType {
    Key,
    Button,
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum PadInput {
    Down { control: ControlType, code: u16 },
    Up { control: ControlType, code: u16 },
    Motion { dx: i32, dy: i32 },
    Scroll { dx: i32, dy: i32 },
}

#[tauri::command]
pub fn send_test_input(
    state: tauri::State<'_, DeviceRuntime>,
    input: PadInput,
) -> Result<(), String> {
    fn control(kind: ControlType, code: u16) -> Control {
        match kind {
            ControlType::Key => Control::Key(code),
            ControlType::Button => Control::Button(code),
        }
    }
    let input = match input {
        PadInput::Down {
            control: kind,
            code,
        } => Input::Down(control(kind, code)),
        PadInput::Up {
            control: kind,
            code,
        } => Input::Up(control(kind, code)),
        PadInput::Motion { dx, dy } if dx.abs_diff(0) <= 2048 && dy.abs_diff(0) <= 2048 => {
            Input::Motion { dx, dy }
        }
        PadInput::Scroll { dx, dy } if dx.abs_diff(0) <= 2048 && dy.abs_diff(0) <= 2048 => {
            Input::Scroll { dx, dy }
        }
        _ => return Err("Gerakan di luar rentang area kendali.".into()),
    };
    let mut session = state
        .session
        .lock()
        .map_err(|_| "Status sesi tidak tersedia.")?;
    enqueue_input(&mut session, input)
}

fn enqueue_input(session: &mut Session, input: Input) -> Result<(), String> {
    if session.status.state != "active" {
        return Err("Kendali belum tersambung.".into());
    }
    let queue = session
        .active
        .as_ref()
        .and_then(|active| active.input.as_ref())
        .ok_or("Area kendali hanya tersedia untuk pengendali.")?;
    match queue.try_send(input) {
        Ok(()) => Ok(()),
        Err(TrySendError::Full(_)) => {
            stop(session);
            Err("Antrean input penuh. Sesi dihentikan.".into())
        }
        Err(TrySendError::Disconnected(_)) => Err("Sesi sudah berakhir.".into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pad_queue_overload_prevents_further_input_and_signals_stop() {
        let runtime = DeviceRuntime::default();
        let mut session = runtime.session.lock().unwrap();
        let event = Input::Down(Control::Key(4));
        assert!(enqueue_input(&mut session, event).is_err());
        let (stop, stopped) = mpsc::channel();
        let (input, queued) = mpsc::sync_channel(1);
        session.active = Some(Active {
            stop,
            socket: None,
            input: Some(input),
        });
        session.status.state = "active";
        enqueue_input(&mut session, event).unwrap();
        assert!(enqueue_input(&mut session, event).is_err());
        assert_eq!(session.status.state, "stopping");
        assert_eq!(stopped.try_recv(), Ok(()));
        assert!(enqueue_input(&mut session, event).is_err());
        assert_eq!(queued.try_recv(), Ok(event));
        assert_eq!(queued.try_recv(), Err(TryRecvError::Empty));
    }

    #[test]
    fn peer_fingerprint_requires_the_full_sha256_value() {
        let formatted = "aF".repeat(32);
        assert_eq!(parse_fingerprint(&formatted).unwrap(), [0xaf; 32]);
        assert!(parse_fingerprint(&formatted[..formatted.len() - 2]).is_err());
        assert!(parse_fingerprint(&"xx".repeat(32)).is_err());
    }
}
