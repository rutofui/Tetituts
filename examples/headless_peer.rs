//! Endpoint tanpa GUI untuk uji lintas proses (plan WS-30 sub-tugas 10, K-9; dipakai skrip L WS-60).
//!
//! `headless_peer --profile <nama> --port <n> --dir <direktori> [--pair-with <host:port>]
//! [--trust <fingerprint-hex>] [--focus <id-hex>]`
//!
//! Menjalankan `tetituts::engine::start` dengan adaptor `testkit`, lalu berjalan sampai
//! SIGINT/SIGTERM atau stdin tertutup dan mengirim `Shutdown`. Port 0 = dipilih OS (port
//! sebenarnya dicetak). Direktori profil `--dir` WAJIB (tidak ada bawaan di `/tmp` bersama:
//! direktori itu memuat identitas dan kepercayaan); bila belum ada, dibuat dengan mode 0700.
//! Di sana juga ditulis `dev-hooks-active.json`.
//!
//! Keadaan tersimpan di direktori profil, jadi jalan kedua dengan `--dir` yang sama = identitas
//! dan kepercayaan yang sama: `identity.bin` (sertifikat + kunci privat, mode 0600),
//! `peers.json`, `layout.json`, `settings.json` (semua ditulis atomik: berkas sementara lalu
//! rename). Id perangkat = fingerprint sertifikat (hex 64 karakter).
//!
//! Baris stdout yang aman di-parse skrip:
//! * `headless_peer <nama>: fingerprint <hex>` (dicetak sebelum engine start; = id sendiri);
//! * `headless_peer <nama>: listening on port <n>`;
//! * `headless_peer <nama>: paired <id-hex>` / `pairing refused <fingerprint-hex>`.
//!
//! Kegagalan dicetak ke stderr (skrip L tidak perlu menunggu tenggatnya sendiri):
//! * `headless_peer <nama>: pairing failed <why>` (PairingResult gagal: ditolak lawan, jendela
//!   lawan tertutup, tenggat, ...);
//! * `headless_peer <nama>: focus unavailable <id-hex>` bila peer `--focus` belum dipercaya dan
//!   online 15 detik setelah start (proses tetap berjalan; fokus diterapkan bila peer muncul).
//!
//! Pairing tanpa UI (kedua sisi saling memeriksa fingerprint lawan):
//! * `--trust <fp>`: buka jendela pairing (OpenPairing, 60 detik) dan, pada setiap
//!   `PairingPrompt`, kirim `ConfirmPairing{accept:true}` (izin control + clip_read/clip_write + files_send/files_receive) HANYA
//!   bila fingerprint prompt (milik LAWAN) sama persis dengan `<fp>`. Tanpa `--trust` semua
//!   prompt ditolak; fingerprint lain ditolak.
//! * `--pair-with <host:port>`: memulai `PairWith` ke lawan (lawan menjalankan `--trust`).
//!   Pemrakarsa tetap butuh `--trust <fp lawan>` agar prompt-nya diterima.
//! * `--focus <id-hex>`: setelah peer itu dipercaya dan online, terapkan layout dua perangkat
//!   (diri sendiri kiri, peer kanan) lalu `Focus(Peer(id))`; sumber berskrip dilepas begitu
//!   fokus berpindah ke peer (bukan saat capture mulai: lease belum ada) lalu mengalir ke peer
//!   itu dan tercatat di perekam peer itu. Peran pengendali (`controller`) hidup bila
//!   `TETITUTS_SOURCE=script`.
//!
//! Contoh skrip L, dua proses (A mengendalikan B):
//! ```text
//! B: TETITUTS_RECORD_PATH=b.jsonl headless_peer --profile b --port 0 --dir db --trust <fp A>
//! A: TETITUTS_SOURCE=script TETITUTS_SCRIPT_PATH=s.txt headless_peer --profile a --port 0 \
//!        --dir da --pair-with 127.0.0.1:<port B> --trust <fp B> --focus <fp B>
//! ```
//! (fp A dibaca dari baris `fingerprint` A; jalankan A sekali lebih dulu atau pakai `--dir` yang
//! sudah berisi identitas.) Jalan kedua tanpa `--pair-with` (cukup `--focus`) hanya tersambung
//! bila B memakai `--port` TETAP yang sama dengan saat pairing: A hanya menyimpan alamat
//! `127.0.0.1:<port B saat pairing>`. Dengan `--port 0` di B, ulangi `--pair-with` (pairing
//! ulang) atau beri B port tetap sejak awal.
//!
//! Hanya build ber-fitur `dev-hooks` yang berjalan; tanpa itu example tetap terkompilasi,
//! mencetak pesan, dan keluar dengan kode 2 (variabel `TETITUTS_*` tidak pernah dibaca).
//! Variabel yang dihormati (kosong = tidak diatur):
//! * `TETITUTS_SINK=record` (bawaan; `native` ditolak: tidak ada adaptor native di sini),
//!   `TETITUTS_RECORD_PATH` (berkas JSONL: `seq`, `kind`, `t_ns`), `TETITUTS_RECORD_DETAIL=1`
//!   menambah `code` tuts.
//! * `TETITUTS_SOURCE=script` + `TETITUTS_SCRIPT_PATH`: satu event per baris `down|up key|button
//!   <kode>`, `motion <dx> <dy>`, `scroll <dx> <dy>`; `#` komentar. Diputar sekali
//!   begitu fokus pengendali berpindah ke peer (mode Remote). Tanpa arahan di bawah, seluruh
//!   skrip diputar SEKALI JALAN (burst: antrean, bukan latensi per event). Arahan pacing:
//!   `wait-us <n>` jeda n mikrodetik (jadwal absolut; pemutar di thread sendiri), dan
//!   `clip-files <path-absolut> [<path>...]` mengubah clipboard memori pengendali pada titik
//!   itu (seperti salinan pengguna nyata; engine mengumumkannya). Path tanpa spasi.
//! * `TETITUTS_CLIPBOARD=memory` (bawaan) + `TETITUTS_CLIPBOARD_SEED`: bila setiap baris berkas
//!   adalah path yang ada, isi awal = daftar berkas; selain itu = teks seluruh berkas.
//! * `TETITUTS_LATENCY_LOG`, `TETITUTS_CAPTURE_MAX_SECS`: diteruskan ke `EngineConfig.hooks`.
//!
//! Log tidak pernah memuat isi ketikan atau clipboard (kode tuts hanya bila DETAIL=1 dan
//! hanya ke berkas rekaman).

#[cfg(all(feature = "net", feature = "dev-hooks"))]
mod app {
    use serde_json::{json, Map, Value};
    use std::fs::File;
    use std::io::{self, BufRead, Write};
    use std::path::{Path, PathBuf};
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::mpsc::{self, RecvTimeoutError};
    use std::sync::{Arc, Mutex};
    use std::time::{Duration, Instant};
    use tetituts::engine::api::{Endpoint, FocusMode, PeerRecord, Persisted, Settings, Store};
    use tetituts::engine::{
        start_with, EngineCommand, EngineConfig, EngineEnv, EngineEvent, NetTuning,
    };
    use tetituts::identity::Identity;
    use tetituts::layout_doc::{DeviceRef, LayoutDevice, LayoutDoc, LayoutMonitor};
    use tetituts::lease::{Control, Input};
    use tetituts::ports::{Adapters, Captured, InputSink, SinkCaps, SourceCaps};
    use tetituts::proto::{DeviceId, FocusTarget, MonitorInfo, Perms};
    use tetituts::testkit::{
        ClipHandle, FixedMonitors, GrantedPermissions, ManualSession, MemoryClipboard, NoPower,
        RecordingSink, ScriptedSource, SourceHandle,
    };

    static STOP: AtomicBool = AtomicBool::new(false);

    #[cfg(unix)]
    fn install_signals() {
        extern "C" fn on_signal(_: i32) {
            STOP.store(true, Ordering::SeqCst);
        }
        extern "C" {
            fn signal(signum: i32, handler: usize) -> usize;
        }
        // SAFETY: handler hanya menyimpan satu atomik (async-signal-safe); `signal` dari libc.
        unsafe {
            signal(2, on_signal as extern "C" fn(i32) as usize); // SIGINT
            signal(15, on_signal as extern "C" fn(i32) as usize); // SIGTERM
        }
    }

    #[cfg(not(unix))]
    fn install_signals() {}

    fn env(name: &str) -> Option<String> {
        std::env::var(name).ok().filter(|v| !v.is_empty())
    }

    fn flag(name: &str) -> Result<bool, String> {
        match env(name).as_deref() {
            None | Some("0") => Ok(false),
            Some("1") => Ok(true),
            Some(v) => Err(format!("{name} harus 1 atau 0 (diterima \"{v}\")")),
        }
    }

    /// Cap waktu host: jam monotonik sistem yang sama dengan log latensi engine.
    fn now_ns() -> u64 {
        tetituts::engine::control::host_monotonic_ns()
    }

    /// `RecordingSink` yang juga menulis JSONL: jenis event, `seq` lokal, cap waktu.
    struct Recorder {
        inner: RecordingSink,
        out: Option<Arc<Mutex<File>>>,
        detail: bool,
        seq: u64,
    }

    impl InputSink for Recorder {
        fn caps(&self) -> SinkCaps {
            self.inner.caps()
        }
        fn set_monitors(&mut self, monitors: &[MonitorInfo]) {
            self.inner.set_monitors(monitors);
        }
        fn dispatch(&mut self, input: Input) -> io::Result<()> {
            self.inner.dispatch(input)?;
            self.seq += 1;
            if let Some(out) = &self.out {
                let (kind, code) = match input {
                    Input::Down(c) | Input::Up(c) => {
                        let (device, code) = match c {
                            Control::Key(n) => ("key", n),
                            Control::Button(n) => ("button", n),
                        };
                        let edge = if matches!(input, Input::Down(_)) {
                            "down"
                        } else {
                            "up"
                        };
                        (format!("{device}_{edge}"), Some(code))
                    }
                    Input::Motion { .. } => ("motion".into(), None),
                    Input::Scroll { .. } => ("scroll".into(), None),
                    Input::MoveTo { .. } => ("move_to".into(), None),
                };
                let mut line = json!({ "seq": self.seq, "kind": kind, "t_ns": now_ns() });
                if let (true, Some(code)) = (self.detail, code) {
                    line["code"] = json!(code);
                }
                // Galat tulis rekaman tidak boleh mengganggu jalur kendali.
                let _ = writeln!(out.lock().unwrap_or_else(|e| e.into_inner()), "{line}");
            }
            Ok(())
        }
        fn unsupported_count(&self) -> u64 {
            self.inner.unsupported_count()
        }
        fn cleanup_pending(&self) -> bool {
            self.inner.cleanup_pending()
        }
        fn finish_cleanup(&mut self) -> io::Result<()> {
            self.inner.finish_cleanup()
        }
    }

    /// Satu langkah skrip: input, jeda, atau perubahan clipboard memori pengendali.
    #[derive(Debug)]
    enum Step {
        Input(Input),
        /// `wait-us <n>`: jeda n mikrodetik (jadwal absolut, tanpa drift).
        WaitUs(u64),
        /// `clip-files <path-absolut>...`: salinan pengguna nyata (token clipboard naik).
        ClipFiles(Vec<PathBuf>),
    }

    fn parse_script(text: &str) -> Result<Vec<Step>, String> {
        let mut events = Vec::new();
        for (n, line) in text.lines().enumerate() {
            let line = line.split('#').next().unwrap_or("").trim();
            if line.is_empty() {
                continue;
            }
            let bad = || format!("skrip baris {}: format tidak dikenal", n + 1);
            let words: Vec<&str> = line.split_whitespace().collect();
            let num = |s: &str| s.parse::<i32>().map_err(|_| bad());
            let input = match words[..] {
                ["wait-us", n] => Step::WaitUs(n.parse().map_err(|_| bad())?),
                ["clip-files", ref paths @ ..] if !paths.is_empty() => {
                    if !paths.iter().all(|p| Path::new(p).is_absolute()) {
                        return Err(format!(
                            "skrip baris {}: clip-files butuh path absolut",
                            n + 1
                        ));
                    }
                    Step::ClipFiles(paths.iter().map(PathBuf::from).collect())
                }
                [edge @ ("down" | "up"), dev @ ("key" | "button"), code] => {
                    let code = code.parse::<u16>().map_err(|_| bad())?;
                    let control = if dev == "key" {
                        Control::Key(code)
                    } else {
                        Control::Button(code)
                    };
                    Step::Input(if edge == "down" {
                        Input::Down(control)
                    } else {
                        Input::Up(control)
                    })
                }
                ["motion", dx, dy] => Step::Input(Input::Motion {
                    dx: num(dx)?,
                    dy: num(dy)?,
                }),
                ["scroll", dx, dy] => Step::Input(Input::Scroll {
                    dx: num(dx)?,
                    dy: num(dy)?,
                }),
                _ => return Err(bad()),
            };
            events.push(input);
        }
        Ok(events)
    }

    fn clipboard(seed: Option<&Path>) -> Result<MemoryClipboard, String> {
        let Some(path) = seed else {
            return Ok(MemoryClipboard::new());
        };
        let text = std::fs::read_to_string(path)
            .map_err(|e| format!("TETITUTS_CLIPBOARD_SEED tidak terbaca ({:?})", e.kind()))?;
        let files: Vec<PathBuf> = text.lines().map(PathBuf::from).collect();
        Ok(
            if !files.is_empty() && files.iter().all(|f| f.is_absolute() && f.exists()) {
                MemoryClipboard::with_files(files)
            } else {
                MemoryClipboard::with_text(&text)
            },
        )
    }
    /// Argumen baris perintah.
    #[derive(Debug)]
    struct Cli {
        profile: String,
        port: u16,
        dir: PathBuf,
        pair_with: Option<String>,
        trust: Option<String>,
        focus: Option<DeviceId>,
    }

    /// Hex 64 karakter -> id/fingerprint.
    fn parse_id(s: &str) -> Option<DeviceId> {
        if s.len() != 64 || !s.is_ascii() {
            return None;
        }
        let mut id = [0u8; 32];
        for (i, b) in id.iter_mut().enumerate() {
            *b = u8::from_str_radix(&s[2 * i..2 * i + 2], 16).ok()?;
        }
        Some(id)
    }

    fn hex(id: &DeviceId) -> String {
        id.iter().map(|b| format!("{b:02x}")).collect()
    }

    fn parse_args(args: impl IntoIterator<Item = String>) -> Result<Cli, String> {
        let (mut profile, mut port, mut dir) = (None, None, None);
        let mut cli = Cli {
            profile: String::new(),
            port: 0,
            dir: PathBuf::new(),
            pair_with: None,
            trust: None,
            focus: None,
        };
        let mut it = args.into_iter();
        while let Some(arg) = it.next() {
            let mut value = || it.next().ok_or_else(|| format!("{arg} butuh nilai"));
            let id =
                |v: String| parse_id(&v).ok_or_else(|| format!("{arg}: bukan hex 64 karakter"));
            match arg.as_str() {
                "--profile" => profile = Some(value()?),
                "--port" => {
                    let v = value()?;
                    port = Some(
                        v.parse::<u16>()
                            .map_err(|_| format!("--port tidak sah: {v}"))?,
                    );
                }
                "--dir" => dir = Some(PathBuf::from(value()?)),
                "--pair-with" => cli.pair_with = Some(value()?),
                "--trust" => cli.trust = Some(hex(&id(value()?)?)),
                "--focus" => cli.focus = Some(id(value()?)?),
                other => return Err(format!("argumen tidak dikenal: {other}")),
            }
        }
        let profile = profile.ok_or("--profile <nama> wajib")?;
        let ok = !profile.is_empty()
            && profile.len() <= 32
            && !profile.starts_with(['-', '.'])
            && profile
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'));
        if !ok {
            return Err(
                "--profile: 1..=32 karakter [A-Za-z0-9._-], tidak diawali '-' atau '.'".into(),
            );
        }
        cli.profile = profile;
        cli.port = port.ok_or("--port <n> wajib")?;
        cli.dir = dir.ok_or("--dir <direktori> wajib (berisi identitas dan kepercayaan)")?;
        Ok(cli)
    }

    /// Kait `TETITUTS_*` yang sudah divalidasi. `main` membacanya dari lingkungan proses;
    /// tes mengisinya langsung (dua peer dalam satu proses tidak bisa berbagi env).
    #[derive(Default)]
    struct Env {
        record_path: Option<PathBuf>,
        detail: bool,
        /// Teks skrip (`TETITUTS_SOURCE=script`); `None` = sumber pengamat.
        script: Option<String>,
        clipboard_seed: Option<PathBuf>,
        latency_log: Option<PathBuf>,
        capture_max: Option<u64>,
        /// Kait aktif (nilai mentah) untuk `dev-hooks-active.json`.
        active: Map<String, Value>,
    }

    impl Env {
        /// Kait aktif = variabel yang diatur; nilai tidak sah = galat jelas sebelum start.
        fn from_process() -> Result<Self, String> {
            let mut e = Env::default();
            for name in [
                "TETITUTS_SINK",
                "TETITUTS_RECORD_PATH",
                "TETITUTS_RECORD_DETAIL",
                "TETITUTS_CLIPBOARD",
                "TETITUTS_CLIPBOARD_SEED",
                "TETITUTS_CAPTURE_MAX_SECS",
                "TETITUTS_SOURCE",
                "TETITUTS_SCRIPT_PATH",
                "TETITUTS_LATENCY_LOG",
            ] {
                if let Some(v) = env(name) {
                    e.active.insert(name.into(), json!(v));
                }
            }
            match env("TETITUTS_SINK").as_deref() {
                None | Some("record") => {}
                Some(v) => {
                    return Err(format!(
                        "TETITUTS_SINK={v} tidak tersedia di headless_peer (hanya record)"
                    ))
                }
            }
            match env("TETITUTS_CLIPBOARD").as_deref() {
                None | Some("memory") => {}
                Some(v) => {
                    return Err(format!(
                        "TETITUTS_CLIPBOARD={v} tidak tersedia di headless_peer (hanya memory)"
                    ))
                }
            }
            match env("TETITUTS_SOURCE").as_deref() {
                None => {}
                Some("script") => {
                    let path = env("TETITUTS_SCRIPT_PATH")
                        .ok_or("TETITUTS_SOURCE=script butuh TETITUTS_SCRIPT_PATH")?;
                    e.script = Some(std::fs::read_to_string(&path).map_err(|err| {
                        format!("TETITUTS_SCRIPT_PATH tidak terbaca ({:?})", err.kind())
                    })?);
                }
                Some(v) => {
                    return Err(format!(
                        "TETITUTS_SOURCE={v} tidak tersedia di headless_peer (hanya script)"
                    ))
                }
            }
            e.detail = flag("TETITUTS_RECORD_DETAIL")?;
            e.capture_max = match env("TETITUTS_CAPTURE_MAX_SECS") {
                None => None,
                Some(v) => Some(
                    v.parse::<u64>()
                        .ok()
                        .filter(|n| *n > 0)
                        .ok_or("TETITUTS_CAPTURE_MAX_SECS harus bilangan bulat > 0")?,
                ),
            };
            e.record_path = env("TETITUTS_RECORD_PATH").map(PathBuf::from);
            e.clipboard_seed = env("TETITUTS_CLIPBOARD_SEED").map(PathBuf::from);
            e.latency_log = env("TETITUTS_LATENCY_LOG").map(PathBuf::from);
            Ok(e)
        }
    }

    /// Tulis atomik: berkas sementara di direktori yang sama lalu rename.
    fn write_atomic(path: &Path, bytes: &[u8], private: bool) -> io::Result<()> {
        let tmp = path.with_extension("tmp");
        let mut opts = std::fs::OpenOptions::new();
        opts.write(true).create(true).truncate(true);
        #[cfg(unix)]
        if private {
            use std::os::unix::fs::OpenOptionsExt;
            opts.mode(0o600);
        }
        #[cfg(not(unix))]
        let _ = private;
        let mut f = opts.open(&tmp)?;
        f.write_all(bytes)?;
        f.sync_all()?;
        std::fs::rename(tmp, path)
    }

    /// Identitas tersimpan di `<dir>/identity.bin`; dibuat bila belum ada.
    fn load_identity(dir: &Path) -> io::Result<Identity> {
        let path = dir.join("identity.bin");
        match std::fs::read(&path) {
            Ok(record) => Identity::from_credential_record(&record),
            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                let id = Identity::generate().map_err(io::Error::other)?;
                write_atomic(&path, &id.credential_record(), true)?;
                Ok(id)
            }
            Err(e) => Err(e),
        }
    }

    /// `Store` berkas JSON kecil: `peers.json`, `layout.json`, `settings.json` di direktori profil.
    struct JsonStore(PathBuf);

    impl JsonStore {
        fn read<T: serde::de::DeserializeOwned>(&self, name: &str) -> io::Result<Option<T>> {
            match std::fs::read(self.0.join(name)) {
                Ok(b) => serde_json::from_slice(&b)
                    .map(Some)
                    .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e)),
                Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
                Err(e) => Err(e),
            }
        }

        fn write<T: serde::Serialize + ?Sized>(&self, name: &str, v: &T) -> io::Result<()> {
            let body = serde_json::to_vec_pretty(v).map_err(io::Error::other)?;
            write_atomic(&self.0.join(name), &body, false)
        }
    }

    #[derive(serde::Serialize, serde::Deserialize)]
    struct LayoutFile {
        #[serde(flatten)]
        active: LayoutDoc,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        adaptive_profiles: Vec<LayoutDoc>,
    }

    impl Store for JsonStore {
        fn load(&self) -> io::Result<Persisted> {
            let (layout, layout_profiles) = match self.read::<LayoutFile>("layout.json")? {
                Some(file) => (Some(file.active), file.adaptive_profiles),
                None => (None, Vec::new()),
            };
            Ok(Persisted {
                peers: self.read("peers.json")?.unwrap_or_default(),
                layout,
                layout_profiles,
                settings: self.read("settings.json")?,
            })
        }
        fn save_peers(&self, peers: &[PeerRecord]) -> io::Result<()> {
            self.write("peers.json", peers)
        }
        fn save_layout(&self, layout: &LayoutDoc) -> io::Result<()> {
            self.write("layout.json", layout)
        }
        fn save_layout_state(&self, layout: &LayoutDoc, profiles: &[LayoutDoc]) -> io::Result<()> {
            self.write(
                "layout.json",
                &LayoutFile {
                    active: layout.clone(),
                    adaptive_profiles: profiles.to_vec(),
                },
            )
        }
        fn save_settings(&self, settings: &Settings) -> io::Result<()> {
            self.write("settings.json", settings)
        }
    }

    fn write_marker(dir: &Path, hooks: Map<String, Value>) -> io::Result<()> {
        let body = json!({ "version": 1, "pid": std::process::id(), "hooks": hooks });
        let tmp = dir.join("dev-hooks-active.json.tmp");
        std::fs::write(&tmp, format!("{body:#}\n"))?;
        std::fs::rename(tmp, dir.join("dev-hooks-active.json"))
    }

    /// Kabar untuk pemanggil `run` (tes); `main` tidak memakainya.
    #[derive(Debug)]
    #[cfg_attr(not(test), allow(dead_code))] // dibaca tes saja
    enum Note {
        Ready { port: u16 },
        Paired(DeviceId),
        Refused,
        Failed,
    }

    /// Layout dua perangkat: diri sendiri di kiri, `peer` di kanan (monitor "m0" 1920x1080).
    fn two_device_layout(peer: DeviceId) -> LayoutDoc {
        let dev = |device, x| LayoutDevice {
            device,
            x,
            y: 0,
            monitors: vec![LayoutMonitor {
                id: "m0".into(),
                x: 0,
                y: 0,
                w: 1920,
                h: 1080,
            }],
        };
        LayoutDoc {
            devices: vec![
                dev(DeviceRef::SelfDevice, 0),
                dev(DeviceRef::Peer(peer), 1920),
            ],
            ..LayoutDoc::empty()
        }
    }

    /// Menghentikan pemutar skrip saat `run` selesai (juga lewat `?`).
    struct Cancel(Arc<AtomicBool>);
    impl Drop for Cancel {
        fn drop(&mut self) {
            self.0.store(true, Ordering::SeqCst);
        }
    }

    /// Putar skrip. Tanpa `wait-us` = burst (seluruhnya sekaligus, perilaku lama).
    fn play(steps: Vec<Step>, source: &SourceHandle, clip: &ClipHandle, cancel: &AtomicBool) {
        let mut due = Instant::now();
        for step in steps {
            if cancel.load(Ordering::SeqCst) {
                return;
            }
            match step {
                Step::Input(input) => source.emit(Captured::Input {
                    input,
                    at: Instant::now(),
                }),
                Step::WaitUs(us) => {
                    due += Duration::from_micros(us);
                    if let Some(left) = due.checked_duration_since(Instant::now()) {
                        std::thread::sleep(left);
                    }
                }
                Step::ClipFiles(files) => {
                    clip.external_set_files(files);
                }
            }
        }
    }

    /// Satu peer sampai `stop` menjadi benar. Tidak menyentuh sinyal/stdin/variabel proses.
    fn run(
        cli: Cli,
        env: Env,
        stop: &AtomicBool,
        notes: Option<mpsc::Sender<Note>>,
    ) -> Result<(), String> {
        let Cli {
            profile,
            port,
            dir,
            pair_with,
            trust,
            focus,
        } = cli;
        let mut mk = std::fs::DirBuilder::new();
        mk.recursive(true);
        #[cfg(unix)]
        std::os::unix::fs::DirBuilderExt::mode(&mut mk, 0o700);
        mk.create(&dir)
            .map_err(|e| format!("direktori profil: {:?}", e.kind()))?;
        let (receive, cache) = (dir.join("received"), dir.join("cache"));
        for d in [&receive, &cache] {
            std::fs::create_dir_all(d).map_err(|e| format!("direktori profil: {:?}", e.kind()))?;
        }
        let scripted = env.script.is_some();
        let out = match &env.record_path {
            None => None,
            Some(p) => {
                Some(Arc::new(Mutex::new(File::create(p).map_err(|e| {
                    format!("TETITUTS_RECORD_PATH: {:?}", e.kind())
                })?)))
            }
        };
        // Skrip TIDAK diputar saat capture mulai (lease belum ada, event akan hilang): ia
        // dilepas lewat `SourceHandle` begitu fokus berpindah ke peer (lihat `run`).
        let mut script = match &env.script {
            Some(text) => parse_script(text)?,
            None => Vec::new(),
        };
        let (source, source_handle) = ScriptedSource::pair(
            SourceCaps {
                pointer_observe: true,
                barriers: false,
            },
            Vec::new(),
        );
        let clip = clipboard(env.clipboard_seed.as_deref())?;
        let clip_handle = clip.handle();
        let adapters = Adapters {
            sink: Box::new(Recorder {
                inner: RecordingSink::new(),
                out,
                detail: env.detail,
                seq: 0,
            }),
            source: Box::new(source),
            monitors: Box::new(FixedMonitors::single()),
            clipboard: Box::new(clip),
            session: Box::new(ManualSession::new()),
            permissions: Box::new(GrantedPermissions::new()),
            power: Box::new(NoPower),
            ble: None,
        };

        let mut cfg = EngineConfig::new(
            format!("headless-{profile}"),
            port,
            &profile,
            receive,
            cache,
        );
        cfg.controller = scripted;
        cfg.hooks.latency_log = env.latency_log;
        cfg.hooks.capture_max_secs = env.capture_max;

        let identity = load_identity(&dir).map_err(|e| format!("identitas: {:?}", e.kind()))?;
        let fingerprint = identity.fingerprint();
        println!("headless_peer {profile}: fingerprint {}", hex(&fingerprint));
        // Peer tanpa kepala tidak memprobe CLI `tailscale` host (tidak ikut mendial tailnet nyata).
        let engine_env = EngineEnv {
            net: NetTuning {
                tailscale_auto: None,
                ..NetTuning::default()
            },
            ..EngineEnv::default()
        };
        let (handle, events) = start_with(
            cfg,
            identity,
            adapters,
            Box::new(JsonStore(dir.clone())),
            engine_env,
        )
        .map_err(|e| format!("engine gagal start: {:?}", e.kind()))?;
        write_marker(&dir, env.active).map_err(|e| format!("penanda kait: {:?}", e.kind()))?;
        let note = |n: Note| {
            if let Some(tx) = &notes {
                let _ = tx.send(n);
            }
        };
        // Izin yang diberikan ke lawan yang fingerprint-nya cocok (minimal untuk kendali + berkas).
        // `clip_*` dan `files_send` dibutuhkan agar `clip-files` di skrip sampai ke lawan.
        let perms = Perms {
            control: true,
            clip_read: true,
            clip_write: true,
            files_send: true,
            files_receive: true,
            ..Perms::default()
        };

        let cancel = Cancel(Arc::new(AtomicBool::new(false)));
        let (mut announced, mut focused, mut played) = (false, false, false);
        let focus_deadline = Instant::now() + Duration::from_secs(15);
        let mut focus_warned = false;
        while !stop.load(Ordering::SeqCst) {
            if let Some(id) = focus.filter(|_| !focused && !focus_warned) {
                if Instant::now() >= focus_deadline {
                    focus_warned = true;
                    eprintln!("headless_peer {profile}: focus unavailable {}", hex(&id));
                }
            }
            match events.recv_timeout(Duration::from_millis(100)) {
                Ok(EngineEvent::State(state)) => {
                    if !announced {
                        announced = true;
                        println!(
                            "headless_peer {profile}: listening on port {}",
                            state.me.port
                        );
                        note(Note::Ready {
                            port: state.me.port,
                        });
                        if trust.is_some() {
                            handle
                                .call(EngineCommand::OpenPairing)
                                .map_err(|e| format!("OpenPairing gagal: {}", e.code))?;
                        }
                        if let Some(addr) = &pair_with {
                            handle
                                .call(EngineCommand::PairWith {
                                    endpoint: Endpoint::Ip(addr.clone()),
                                })
                                .map_err(|e| format!("PairWith gagal: {}", e.code))?;
                        }
                    }
                    if !played && state.focus.mode == FocusMode::Remote {
                        played = true;
                        // Pemutar sendiri: arahan `wait-us` tidak boleh menahan loop kejadian.
                        let (script, source, clip, cancel) = (
                            std::mem::take(&mut script),
                            source_handle.clone(),
                            clip_handle.clone(),
                            cancel.0.clone(),
                        );
                        std::thread::spawn(move || play(script, &source, &clip, &cancel));
                    }
                    let online = |id| state.peers.iter().any(|p| p.id == id && p.online);
                    if let Some(id) = focus.filter(|id| !focused && online(*id)) {
                        focused = true;
                        handle
                            .call(EngineCommand::ApplyLayout(two_device_layout(id)))
                            .map_err(|e| format!("ApplyLayout gagal: {}", e.code))?;
                        handle
                            .call(EngineCommand::Focus(FocusTarget::Peer(id)))
                            .map_err(|e| format!("Focus gagal: {}", e.code))?;
                    }
                }
                // Prompt berisi fingerprint LAWAN. Terima hanya bila persis sama dengan --trust.
                Ok(EngineEvent::PairingPrompt {
                    attempt,
                    fingerprint: seen,
                    ..
                }) => {
                    let accept = trust.as_deref() == Some(seen.to_ascii_lowercase().as_str());
                    if !accept {
                        println!("headless_peer {profile}: pairing refused {seen}");
                        note(Note::Refused);
                    }
                    handle
                        .call(EngineCommand::ConfirmPairing {
                            attempt,
                            accept,
                            perms: if accept { perms } else { Perms::default() },
                            make_controller: false,
                            request: None,
                        })
                        .map_err(|e| format!("ConfirmPairing gagal: {}", e.code))?;
                }
                Ok(EngineEvent::PairingResult {
                    ok: true,
                    peer: Some(peer),
                    ..
                }) => {
                    println!("headless_peer {profile}: paired {}", hex(&peer));
                    note(Note::Paired(peer));
                }
                Ok(EngineEvent::PairingResult { ok: false, why, .. }) => {
                    let why = why.as_deref().unwrap_or("-");
                    eprintln!("headless_peer {profile}: pairing failed {why}");
                    note(Note::Failed);
                }
                Ok(_) | Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => return Err("engine berhenti sendiri".into()),
            }
        }
        handle
            .call(EngineCommand::Shutdown)
            .map_err(|e| format!("shutdown gagal: {}", e.code))?;
        let _ = std::fs::remove_file(dir.join("dev-hooks-active.json"));
        Ok(())
    }

    pub fn main() {
        let result = parse_args(std::env::args().skip(1))
            .and_then(|cli| Env::from_process().map(|env| (cli, env)))
            .and_then(|(cli, env)| {
                install_signals();
                // stdin tertutup = berhenti (skrip induk mengakhiri proses dengan menutup pipa).
                std::thread::spawn(|| {
                    let mut sink = String::new();
                    let mut stdin = io::stdin().lock();
                    while matches!(stdin.read_line(&mut sink), Ok(n) if n > 0) {
                        sink.clear();
                    }
                    STOP.store(true, Ordering::SeqCst);
                });
                run(cli, env, &STOP, None)
            });
        if let Err(message) = result {
            eprintln!("headless_peer: {message}");
            std::process::exit(1);
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        use std::thread::scope;

        #[test]
        fn script_directives_wait_us_and_clip_files() {
            let [a, b] = if cfg!(windows) {
                [r"C:\tmp\a", r"C:\tmp\b"]
            } else {
                ["/tmp/a", "/tmp/b"]
            };
            let steps = parse_script(&format!(
                "down key 4\nwait-us 1000 # jeda\nclip-files {a} {b}\nup key 4\n"
            ))
            .expect("arahan baru harus dikenali");
            assert_eq!(steps.len(), 4);
            assert!(matches!(steps[1], Step::WaitUs(1000)));
            let Step::ClipFiles(files) = &steps[2] else {
                panic!("arahan clip-files tidak dikenali");
            };
            assert_eq!(files.as_slice(), [PathBuf::from(a), PathBuf::from(b)]);
            assert!(parse_script(&format!("clip-files {a} relatif/path")).is_err());
            // tanpa arahan baru: tetap daftar input polos (burst)
            let old = parse_script("down key 4\nup key 4\n").unwrap();
            assert!(old.iter().all(|s| matches!(s, Step::Input(_))));
        }

        #[test]
        fn script_bad_directives_rejected() {
            for bad in [
                "wait-us",
                "wait-us abc",
                "wait-us -1",
                "wait-us 1 2",
                "clip-files",
                "clip-files relatif/path",
            ] {
                assert!(parse_script(bad).is_err(), "{bad}");
            }
        }

        const WAIT: Duration = Duration::from_secs(20);

        fn cli(profile: &str, dir: &Path, extra: &[String]) -> Cli {
            let mut args: Vec<String> = ["--profile", profile, "--port", "0", "--dir"]
                .map(String::from)
                .into();
            args.push(dir.display().to_string());
            args.extend_from_slice(extra);
            parse_args(args).unwrap()
        }

        fn arg(name: &str, v: impl std::fmt::Display) -> [String; 2] {
            [name.to_string(), v.to_string()]
        }

        fn wait_note<T>(rx: &mpsc::Receiver<Note>, f: impl Fn(&Note) -> Option<T>) -> Option<T> {
            let end = Instant::now() + WAIT;
            while let Some(left) = end.checked_duration_since(Instant::now()) {
                if let Some(v) = rx.recv_timeout(left).ok().and_then(|n| f(&n)) {
                    return Some(v);
                }
            }
            None
        }

        fn peers(dir: &Path) -> Vec<PeerRecord> {
            JsonStore(dir.to_path_buf()).load().unwrap().peers
        }

        fn lines(path: &Path) -> Vec<String> {
            std::fs::read_to_string(path)
                .unwrap_or_default()
                .lines()
                .map(String::from)
                .collect()
        }

        /// Dua peer sungguhan dalam satu proses: B (`--trust` fp A), A (`--pair-with` B,
        /// `--trust` fp B, `--focus` B, sumber berskrip). Input A tiba di perekam B.
        #[test]
        fn smoke_pair_by_fingerprint_focus_and_record() {
            let (da, db) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
            let rec_b = db.path().join("rec.jsonl");
            let fa = load_identity(da.path()).unwrap().fingerprint();
            let fb = load_identity(db.path()).unwrap().fingerprint();
            let (stop, (tx_a, rx_a), (tx_b, rx_b)) =
                (AtomicBool::new(false), mpsc::channel(), mpsc::channel());

            let (ra, rb, paired, recorded) = scope(|s| {
                let cli_b = cli("b", db.path(), &arg("--trust", hex(&fa)));
                let env_b = Env {
                    record_path: Some(rec_b.clone()),
                    detail: true,
                    ..Env::default()
                };
                let hb = s.spawn(|| run(cli_b, env_b, &stop, Some(tx_b)));
                let port = wait_note(&rx_b, |n| match n {
                    Note::Ready { port } => Some(*port),
                    _ => None,
                });
                let ha = port.map(|port| {
                    let extra = [
                        arg("--pair-with", format!("127.0.0.1:{port}")),
                        arg("--trust", hex(&fb)),
                        arg("--focus", hex(&fb)),
                    ]
                    .concat();
                    let cli_a = cli("a", da.path(), &extra);
                    let env_a = Env {
                        script: Some("down key 4\nup key 4\nmotion 3 4\n".into()),
                        ..Env::default()
                    };
                    s.spawn(|| run(cli_a, env_a, &stop, Some(tx_a)))
                });
                let paired = ha.is_some()
                    && wait_note(&rx_a, |n| {
                        matches!(n, Note::Paired(p) if *p == fb).then_some(())
                    })
                    .is_some()
                    && wait_note(&rx_b, |n| {
                        matches!(n, Note::Paired(p) if *p == fa).then_some(())
                    })
                    .is_some();
                let end = Instant::now() + WAIT;
                while paired
                    && !lines(&rec_b).iter().any(|l| l.contains("key_up"))
                    && Instant::now() < end
                {
                    std::thread::sleep(Duration::from_millis(50));
                }
                let recorded = lines(&rec_b);
                stop.store(true, Ordering::SeqCst);
                (
                    ha.map(|h| h.join().unwrap()),
                    hb.join().unwrap(),
                    paired,
                    recorded,
                )
            });

            assert_eq!(ra, Some(Ok(())));
            assert_eq!(rb, Ok(()));
            assert!(paired, "kedua sisi harus melaporkan pairing");
            // Sink tujuan menerima tuts 4 turun lalu naik (plus move_to dari lease/fokus).
            let seen: Vec<(String, Option<u64>)> = recorded
                .iter()
                .map(|l| serde_json::from_str::<Value>(l).unwrap())
                .map(|v| (v["kind"].as_str().unwrap().to_string(), v["code"].as_u64()))
                .filter(|(k, _)| k.starts_with("key_"))
                .collect();
            assert_eq!(
                seen,
                [("key_down".into(), Some(4)), ("key_up".into(), Some(4))],
                "{recorded:?}"
            );
            assert_eq!(
                peers(da.path()).iter().map(|p| p.id).collect::<Vec<_>>(),
                [fb]
            );
            assert_eq!(
                peers(db.path()).iter().map(|p| p.id).collect::<Vec<_>>(),
                [fa]
            );
            // Jalan kedua dengan --dir yang sama = identitas yang sama.
            assert_eq!(load_identity(da.path()).unwrap().fingerprint(), fa);
        }

        /// N-2: tanpa `--dir` tidak ada bawaan di `/tmp` bersama.
        #[test]
        fn dir_is_required() {
            let args = ["--profile", "a", "--port", "0"].map(String::from);
            assert!(parse_args(args).unwrap_err().contains("--dir"));
        }

        /// Fingerprint salah pada --trust = tidak ada kepercayaan tersimpan di kedua sisi.
        #[test]
        fn smoke_wrong_fingerprint_stores_no_trust() {
            let (da, db) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
            let fb = load_identity(db.path()).unwrap().fingerprint();
            let (stop, (tx_a, rx_a), (tx_b, rx_b)) =
                (AtomicBool::new(false), mpsc::channel(), mpsc::channel());

            let (ra, rb, refused, failed) = scope(|s| {
                let cli_b = cli("b", db.path(), &arg("--trust", hex(&[7u8; 32])));
                let hb = s.spawn(|| run(cli_b, Env::default(), &stop, Some(tx_b)));
                let port = wait_note(&rx_b, |n| match n {
                    Note::Ready { port } => Some(*port),
                    _ => None,
                });
                let ha = port.map(|port| {
                    let extra = [
                        arg("--pair-with", format!("127.0.0.1:{port}")),
                        arg("--trust", hex(&fb)),
                    ]
                    .concat();
                    let cli_a = cli("a", da.path(), &extra);
                    s.spawn(|| run(cli_a, Env::default(), &stop, Some(tx_a)))
                });
                let refused = ha.is_some()
                    && wait_note(&rx_b, |n| matches!(n, Note::Refused).then_some(())).is_some();
                let failed = ha.is_some()
                    && wait_note(&rx_a, |n| matches!(n, Note::Failed).then_some(())).is_some();
                stop.store(true, Ordering::SeqCst);
                (
                    ha.map(|h| h.join().unwrap()),
                    hb.join().unwrap(),
                    refused,
                    failed,
                )
            });

            assert_eq!(ra, Some(Ok(())));
            assert_eq!(rb, Ok(()));
            assert!(refused, "B harus menolak fingerprint yang tidak cocok");
            assert!(failed, "A harus melaporkan `pairing failed`");
            assert!(peers(da.path()).is_empty());
            assert!(peers(db.path()).is_empty());
        }
    }
}

#[cfg(all(feature = "net", feature = "dev-hooks"))]
fn main() {
    app::main();
}

#[cfg(all(feature = "net", not(feature = "dev-hooks")))]
fn main() {
    eprintln!("headless_peer butuh build ber-fitur dev-hooks: cargo run --example headless_peer --features dev-hooks");
    std::process::exit(2);
}

#[cfg(not(feature = "net"))]
fn main() {
    eprintln!("headless_peer butuh fitur net");
    std::process::exit(2);
}
