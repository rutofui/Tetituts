//! `drag_probe` (SPIKE WS-75): probe drag native macOS. BUKAN produk; dijalankan manusia.
//!
//! ```text
//! drag_probe [--self-test] <read|promise|cancel|inject|inject-cancel|abort-mid>
//!            [--trials N] [--report <berkas>] [--timeout <detik>] [--expect a.txt,b.txt]
//!            [--dest-root <folder>] [--drop self|cursor|<x>,<y>] [--watchdog <detik>]
//!            [--workdir <folder>] | --help
//! ```
//! Satu aksi laporan K-LAPORAN per percobaan, bernama `<mode>-NN`. Kode keluar: 0 semua lulus,
//! 1 ada gagal, 2 argumen salah, 3 laporan gagal ditulis, 4 tidak konklusif (ada skip / tanpa aksi).
//! Harus diluncurkan sebagai bundel (`open -n -W Tetituts.app --args <mode> ...`), jangan dari terminal.
//! Lihat `examples/drag_probe_h4.sh`

#[cfg(not(target_os = "macos"))]
fn main() {
    eprintln!("drag_probe runs only on macOS");
    std::process::exit(2);
}

#[cfg(target_os = "macos")]
fn main() {
    std::process::exit(probe::main());
}

#[cfg(target_os = "macos")]
mod probe {
    use block2::RcBlock;
    use objc2::rc::Retained;
    use objc2::MainThreadOnly;
    use objc2_app_kit::{
        NSApplication, NSApplicationActivationPolicy, NSApplicationWillTerminateNotification,
        NSBackingStoreType, NSColor, NSEvent, NSScreen, NSView, NSWindow, NSWindowStyleMask,
    };
    use objc2_foundation::{
        MainThreadMarker, NSNotification, NSNotificationCenter, NSPoint, NSRect, NSRunLoop,
        NSRunLoopCommonModes, NSSize, NSString, NSTimer,
    };
    use platform_macos::drag::{
        self, DragSourceView, DropLog, DropZoneView, Report, SharedDropLog, SharedSourceLog,
        SourceLog, Status,
    };
    use platform_macos::inject::{self, Sink};
    use platform_macos::monitors;
    use std::cell::RefCell;
    use std::path::{Path, PathBuf};
    use std::ptr::NonNull;
    use std::rc::Rc;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::{Arc, Mutex, TryLockError};
    use std::thread::JoinHandle;
    use std::time::{Duration, Instant};
    use tetituts::lease::{Control, Input};
    use tetituts::ports::{InputSink, MonitorProvider};
    use tetituts::proto::MonitorInfo;

    const USAGE: &str = "\
pemakaian: drag_probe [--self-test] <mode> [opsi]
mode:
  read           Step 1: Read the drag pasteboard's file list while holding the left mouse button and dragging from Finder
  promise        Step 2: Drag the helper window tile to a Finder folder and receive the file promise's destination path
  cancel         Step 5: Drag the tile and press Escape while holding the button. Expect no file delivery.
  inject         Step 3: Use the WS-20 injector for the full press, drag, and drop gesture
  inject-cancel  Step 5: Inject the gesture and press Escape mid-drag. Expect no file delivery.
  abort-mid      Step 5: Stop the injector mid-gesture. The watchdog releases the button after --watchdog seconds.
Options: --name-prefix <name prefix> --trials N (10) --report <file> --timeout <seconds> --expect a,b --dest-root <folder>
      --drop self|cursor|<x>,<y> (inject; bawaan self) --watchdog <detik> (3) --workdir <folder>
Exit codes: 0 passed, 1 failed, 2 invalid arguments, 3 report write failed, 4 inconclusive
";

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    enum Mode {
        Read,
        Promise,
        Cancel,
        Inject,
        InjectCancel,
        AbortMid,
    }

    impl Mode {
        fn parse(s: &str) -> Option<Mode> {
            Some(match s {
                "read" => Mode::Read,
                "promise" => Mode::Promise,
                "cancel" => Mode::Cancel,
                "inject" => Mode::Inject,
                "inject-cancel" => Mode::InjectCancel,
                "abort-mid" => Mode::AbortMid,
                _ => return None,
            })
        }
        fn name(self) -> &'static str {
            match self {
                Mode::Read => "read",
                Mode::Promise => "promise",
                Mode::Cancel => "cancel",
                Mode::Inject => "inject",
                Mode::InjectCancel => "inject-cancel",
                Mode::AbortMid => "abort-mid",
            }
        }
        fn injected(self) -> bool {
            matches!(self, Mode::Inject | Mode::InjectCancel | Mode::AbortMid)
        }
        /// Percobaan yang harus berakhir TANPA berkas jatuh.
        fn expects_no_delivery(self) -> bool {
            matches!(self, Mode::Cancel | Mode::InjectCancel | Mode::AbortMid)
        }
    }

    #[derive(Clone, Copy, Debug, PartialEq)]
    enum DropSpec {
        SelfZone,
        Cursor,
        Point(f64, f64),
    }

    #[derive(Clone, Debug)]
    struct Config {
        mode: Mode,
        trials: usize,
        report: PathBuf,
        timeout: Duration,
        prefix: String,
        expect: Vec<String>,
        dest_root: Option<PathBuf>,
        drop: DropSpec,
        watchdog: Duration,
        workdir: PathBuf,
    }

    fn parse_args(args: &[String]) -> Result<Option<Config>, String> {
        let args: Vec<&String> = args.iter().filter(|a| !a.starts_with("-psn_")).collect();
        let mut i = usize::from(args.first().is_some_and(|a| a.as_str() == "--self-test"));
        let mode_s = args.get(i).ok_or("Missing mode")?;
        i += 1;
        if mode_s.as_str() == "--help" || mode_s.as_str() == "-h" {
            return Ok(None);
        }
        let mode = Mode::parse(mode_s).ok_or_else(|| format!("Unknown mode: {mode_s}"))?;
        let mut trials = 10usize;
        let mut report: Option<PathBuf> = None;
        let mut timeout: Option<f64> = None;
        let mut prefix: Option<String> = None;
        let mut expect = Vec::new();
        let mut dest_root = None;
        let mut drop = DropSpec::SelfZone;
        let mut watchdog = 3.0f64;
        let mut workdir: Option<PathBuf> = None;
        while i < args.len() {
            let a = args[i];
            i += 1;
            let mut val = |name: &str| -> Result<String, String> {
                let v = args
                    .get(i)
                    .ok_or_else(|| format!("{name} requires a value"))?;
                i += 1;
                Ok((*v).clone())
            };
            match a.as_str() {
                "--trials" => {
                    trials = val("--trials")?
                        .parse()
                        .map_err(|_| "--trials requires a number")?;
                    if !(1..=100).contains(&trials) {
                        return Err("--trials must be between 1 and 100".into());
                    }
                }
                "--report" => report = Some(PathBuf::from(val("--report")?)),
                "--timeout" => {
                    let t: f64 = val("--timeout")?
                        .parse()
                        .map_err(|_| "--timeout requires a number")?;
                    if !(1.0..=600.0).contains(&t) {
                        return Err("--timeout must be between 1 and 600".into());
                    }
                    timeout = Some(t);
                }
                "--name-prefix" => prefix = Some(val("--name-prefix")?),
                "--expect" => {
                    expect = val("--expect")?
                        .split(',')
                        .filter(|s| !s.is_empty())
                        .map(str::to_string)
                        .collect()
                }
                "--dest-root" => dest_root = Some(PathBuf::from(val("--dest-root")?)),
                "--drop" => {
                    let v = val("--drop")?;
                    drop = match v.as_str() {
                        "self" => DropSpec::SelfZone,
                        "cursor" => DropSpec::Cursor,
                        xy => {
                            let (x, y) = xy.split_once(',').ok_or("--drop: self|cursor|<x>,<y>")?;
                            DropSpec::Point(
                                x.parse().map_err(|_| "--drop: x must be a number")?,
                                y.parse().map_err(|_| "--drop: y must be a number")?,
                            )
                        }
                    }
                }
                "--watchdog" => {
                    watchdog = val("--watchdog")?
                        .parse()
                        .map_err(|_| "--watchdog requires a number")?;
                    if !(0.5..=30.0).contains(&watchdog) {
                        return Err("--watchdog must be between 0.5 and 30".into());
                    }
                }
                "--workdir" => workdir = Some(PathBuf::from(val("--workdir")?)),
                "--help" | "-h" => return Ok(None),
                other => return Err(format!("Unknown argument: {other}")),
            }
        }
        let workdir = workdir.unwrap_or_else(|| {
            std::env::temp_dir().join(format!("tetituts-drag-probe-{}", std::process::id()))
        });
        let report = report.unwrap_or_else(|| workdir.join(format!("{}.json", mode.name())));
        // abort-mid menahan tombol selama watchdog: batas waktu percobaan harus > watchdog + margin
        // (gerak + tunggu sesi mulai + pelepasan), jika tidak percobaan terpotong sebelum watchdog.
        let margin = 10.0;
        let default_t = if mode.injected() { 20.0 } else { 60.0 };
        let timeout = if mode == Mode::AbortMid {
            match timeout {
                Some(t) if t < watchdog + margin => {
                    return Err(format!(
                        "--timeout {t} must be at least --watchdog + {margin} ({})",
                        watchdog + margin
                    ))
                }
                Some(t) => t,
                None => f64::max(default_t, watchdog + margin + 10.0),
            }
        } else {
            timeout.unwrap_or(default_t)
        };
        let timeout = Duration::from_secs_f64(timeout);
        Ok(Some(Config {
            mode,
            trials,
            report,
            timeout,
            prefix: prefix.unwrap_or_else(|| mode.name().to_string()),
            expect,
            dest_root,
            drop,
            watchdog: Duration::from_secs_f64(watchdog),
            workdir,
        }))
    }

    pub fn main() -> i32 {
        // PERTAMA: blokir sinyal sebelum thread apa pun (diwarisi semua thread berikutnya).
        block_signals();
        let args: Vec<String> = std::env::args().skip(1).collect();
        let cfg = match parse_args(&args) {
            Ok(Some(c)) => c,
            Ok(None) => {
                print!("{USAGE}");
                return 0;
            }
            Err(e) => {
                eprintln!("drag_probe: {e}");
                eprint!("{USAGE}");
                return 2;
            }
        };
        if let Err(e) = std::fs::create_dir_all(&cfg.workdir) {
            eprintln!("drag_probe: workdir {}: {e}", cfg.workdir.display());
            return 2;
        }
        if let Some(parent) = cfg.report.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        let Some(mtm) = MainThreadMarker::new() else {
            eprintln!("drag_probe must run on the main thread");
            return 2;
        };
        let mut report = Report::new(cfg.mode.name());
        // Preflight injektor SEBELUM jendela apa pun: izin hilang = skip/fail jelas, bukan lulus palsu.
        let injector = if cfg.mode.injected() {
            match Injector::arm() {
                Ok(i) => Some(i),
                Err((status, detail)) => {
                    report.push("preflight", status, detail);
                    return finish_report(&report, &cfg);
                }
            }
        } else {
            None
        };
        if let Some(inj) = &injector {
            inj.install_panic_hook();
        }
        spawn_signal_thread(injector.clone());
        let app = NSApplication::sharedApplication(mtm);
        app.setActivationPolicy(NSApplicationActivationPolicy::Regular);
        if let Some(inj) = &injector {
            install_terminate_observer(inj.clone());
        }
        let runner = Rc::new(RefCell::new(Runner::new(cfg, mtm, report, injector)));
        let r2 = Rc::clone(&runner);
        let block = RcBlock::new(move |_t: NonNull<NSTimer>| r2.borrow_mut().tick());
        // SAFETY: blok hanya dipanggil di thread utama (run loop utama), Rc tidak berpindah thread.
        let timer = unsafe { NSTimer::timerWithTimeInterval_repeats_block(0.02, true, &block) };
        // Mode umum: timer tetap berdetak selama sesi drag (run loop mode pelacakan).
        // SAFETY: timer dan mode sah.
        unsafe { NSRunLoop::currentRunLoop().addTimer_forMode(&timer, NSRunLoopCommonModes) };
        #[allow(deprecated)]
        app.activateIgnoringOtherApps(true);
        runner.borrow_mut().show();
        app.run();
        0
    }

    fn finish_report(report: &Report, cfg: &Config) -> i32 {
        for a in &report.actions {
            eprintln!("{:?} {} {}", a.status, a.name, a.detail);
        }
        eprintln!(
            "ringkasan {}: pass={} fail={} skip={}",
            report.mode,
            report.count(Status::Pass),
            report.count(Status::Fail),
            report.count(Status::Skip)
        );
        if let Err(e) = report.write_atomic(&cfg.report) {
            eprintln!(
                "drag_probe: Could not write the report to {}: {e}",
                cfg.report.display()
            );
            return 3;
        }
        eprintln!("Report: {}", cfg.report.display());
        report.exit_code()
    }

    // -------------------------------------------------------------- injektor

    /// Membungkus `Sink` agar bisa dilepas dari hook panic dan dari thread pekerja.
    #[derive(Clone)]
    struct Injector(Arc<Mutex<Sink>>);

    impl Injector {
        fn arm() -> Result<Injector, (Status, String)> {
            let missing = |d: String| {
                // TETITUTS_REQUIRE_TCC=1: izin hilang adalah fail, bukan skip (K-LAPORAN).
                if std::env::var("TETITUTS_REQUIRE_TCC").as_deref() == Ok("1") {
                    (Status::Fail, d)
                } else {
                    (Status::Skip, d)
                }
            };
            if !inject::can_post() {
                return Err(missing(
                    "Permission to post input events (Accessibility/Post Event) has not been granted for this bundle (H-1b)".into(),
                ));
            }
            let mut sink = Sink::arm().map_err(|e| missing(format!("Sink::arm failed: {e}")))?;
            let mons = monitors::Provider::new()
                .and_then(|p| p.monitors())
                .map_err(|e| (Status::Fail, format!("Could not list monitors: {e}")))?;
            if mons.is_empty() {
                return Err((Status::Fail, "No active monitors".into()));
            }
            sink.set_monitors(&mons);
            Ok(Injector(Arc::new(Mutex::new(sink))))
        }

        fn send(&self, input: Input) -> Result<(), String> {
            let mut s = self.0.lock().unwrap_or_else(|p| p.into_inner());
            // Dicek SETELAH kunci didapat: tak ada event baru sesudah pelepasan jalur sinyal/terminate.
            if SHUTDOWN.load(Ordering::SeqCst) {
                return Err("The process is shutting down (signal or termination)".into());
            }
            s.dispatch(input)
                .map_err(|e| format!("dispatch {input:?}: {e}"))
        }

        /// Melepas semua tombol/tuts yang masih ditahan. Aman dipanggil berulang.
        fn release_all(&self) -> Result<(), String> {
            let mut s = self.0.lock().unwrap_or_else(|p| p.into_inner());
            if s.cleanup_pending() {
                s.finish_cleanup()
                    .map_err(|e| format!("finish_cleanup: {e}"))?;
            }
            Ok(())
        }

        fn held(&self) -> bool {
            self.0
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .cleanup_pending()
        }

        /// Panic di thread mana pun melepas tombol sebelum proses mati (tombol tersangkut = bahaya).
        fn install_panic_hook(&self) {
            let me = self.clone();
            let prev = std::panic::take_hook();
            std::panic::set_hook(Box::new(move |info| {
                // Poisoned: tetap lepas. WouldBlock: pemegang kunci hanya memegangnya selama satu
                // dispatch (ms), jadi coba ulang ~50 ms. Batas yang diketahui: panic DI DALAM dispatch
                // pada thread pemegang kunci itu sendiri tidak bisa melepas dari hook (kunci masih
                // dipegang saat hook jalan); untuk thread pekerja `catch_unwind` + `release_all`
                // menutupnya setelah unwind.
                for _ in 0..50 {
                    match me.0.try_lock() {
                        Ok(mut s) => {
                            let _ = s.finish_cleanup();
                            break;
                        }
                        Err(TryLockError::Poisoned(p)) => {
                            let _ = p.into_inner().finish_cleanup();
                            break;
                        }
                        Err(TryLockError::WouldBlock) => {
                            std::thread::sleep(Duration::from_millis(1));
                        }
                    }
                }
                prev(info);
            }));
        }
    }

    // -------------------------------------------------------------- gesture (thread pekerja)

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    enum Kind {
        Drop,
        Cancel,
        Abort,
    }

    /// Cap waktu Escape (dicuplik/diinjeksi) untuk putusan pembatalan. Pelepasan tombol TIDAK
    /// dipakai putusan: keadaan tombol diambil di dalam callback `ended` (`SourceLog`).
    #[derive(Debug, Default)]
    struct Timeline {
        esc: Option<Instant>,
    }
    type SharedTimeline = Arc<Mutex<Timeline>>;

    struct Plan {
        tl: SharedTimeline,
        kind: Kind,
        mon_idx: u16,
        mon: MonitorInfo,
        start: (f64, f64),
        /// Titik tengah (Cancel/Abort: masih di dalam jendela sumber).
        mid: (f64, f64),
        end: (f64, f64),
        watchdog: Duration,
        slog: SharedSourceLog,
        stop: Arc<AtomicBool>,
    }

    /// Tidur yang bisa diinterupsi oleh `stop`; false bila dihentikan.
    fn nap(stop: &AtomicBool, d: Duration) -> bool {
        let end = Instant::now() + d;
        while Instant::now() < end {
            if stop.load(Ordering::Relaxed) {
                return false;
            }
            std::thread::sleep(Duration::from_millis(5).min(end - Instant::now()));
        }
        !stop.load(Ordering::Relaxed)
    }

    fn move_to(inj: &Injector, plan: &Plan, p: (f64, f64)) -> Result<(), String> {
        let (x, y) = drag::quartz_to_norm(&plan.mon, p.0, p.1);
        inj.send(Input::MoveTo {
            monitor: plan.mon_idx,
            x,
            y,
        })
    }

    fn drag_path(
        inj: &Injector,
        plan: &Plan,
        from: (f64, f64),
        to: (f64, f64),
    ) -> Result<(), String> {
        for (dx, dy) in drag::motion_steps(from, to, 10) {
            inj.send(Input::Motion { dx, dy })?;
            if !nap(&plan.stop, Duration::from_millis(12)) {
                return Err("dihentikan (batas waktu)".into());
            }
        }
        Ok(())
    }

    fn wait_begun(plan: &Plan) -> Result<(), String> {
        let end = Instant::now() + Duration::from_secs(2);
        while Instant::now() < end {
            if plan
                .slog
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .begun_at
                .is_some()
            {
                return Ok(());
            }
            if !nap(&plan.stop, Duration::from_millis(10)) {
                break;
            }
        }
        Err("The injected event did not start the drag session within 2 seconds".into())
    }

    fn gesture_inner(inj: &Injector, plan: &Plan) -> Result<String, String> {
        let stopped = || "dihentikan (batas waktu)".to_string();
        move_to(inj, plan, plan.start)?;
        if !nap(&plan.stop, Duration::from_millis(200)) {
            return Err(stopped());
        }
        inj.send(Input::Down(Control::Button(1)))?;
        if !nap(&plan.stop, Duration::from_millis(150)) {
            return Err(stopped());
        }
        let target = if plan.kind == Kind::Drop {
            plan.end
        } else {
            plan.mid
        };
        drag_path(inj, plan, plan.start, target)?;
        match plan.kind {
            Kind::Drop => {
                // Diam sebentar di atas tujuan dengan gerak 1 px bolak-balik (tujuan perlu draggingUpdated).
                for _ in 0..8 {
                    inj.send(Input::Motion { dx: 1, dy: 0 })?;
                    if !nap(&plan.stop, Duration::from_millis(20)) {
                        return Err(stopped());
                    }
                    inj.send(Input::Motion { dx: -1, dy: 0 })?;
                    if !nap(&plan.stop, Duration::from_millis(20)) {
                        return Err(stopped());
                    }
                }
                inj.send(Input::Up(Control::Button(1)))?;
                nap(&plan.stop, Duration::from_millis(100));
                Ok("Press, drag, and release completed".into())
            }
            Kind::Cancel => {
                wait_begun(plan)?;
                nap(&plan.stop, Duration::from_millis(250));
                plan.tl.lock().unwrap_or_else(|p| p.into_inner()).esc = Some(Instant::now());
                inj.send(Input::Down(Control::Key(0x29)))?; // HID Escape
                nap(&plan.stop, Duration::from_millis(120));
                inj.send(Input::Up(Control::Key(0x29)))?;
                // Tahan tombol sampai sesi berakhir (maks 1,5 s) + 300 ms: jika Escape tak berpengaruh,
                // sesi baru berakhir SETELAH tombol dilepas dan putusan gagal.
                let end = Instant::now() + Duration::from_millis(1500);
                while Instant::now() < end
                    && plan
                        .slog
                        .lock()
                        .unwrap_or_else(|p| p.into_inner())
                        .ended
                        .is_none()
                {
                    if !nap(&plan.stop, Duration::from_millis(10)) {
                        break;
                    }
                }
                nap(&plan.stop, Duration::from_millis(300));
                inj.send(Input::Up(Control::Button(1)))?;
                nap(&plan.stop, Duration::from_millis(100));
                Ok(
                    "Sent an injected Escape event, held the button until the session ended, then released it"
                        .into(),
                )
            }
            Kind::Abort => {
                wait_begun(plan)?;
                // Injektor "berhenti": tak ada event lagi; tombol tetap ditekan sampai watchdog.
                let (moved0, ended0) = {
                    let l = plan.slog.lock().unwrap_or_else(|p| p.into_inner());
                    (l.moved, l.ended.is_some())
                };
                nap(&plan.stop, plan.watchdog);
                let (moved1, ended1) = {
                    let l = plan.slog.lock().unwrap_or_else(|p| p.into_inner());
                    (l.moved, l.ended.is_some())
                };
                inj.release_all()?;
                nap(&plan.stop, Duration::from_millis(100));
                Ok(format!(
                    "Held for {:.1}s without events: session ended while held={}, moves {} to {}. The watchdog released the button.",
                    plan.watchdog.as_secs_f64(),
                    !ended0 && ended1,
                    moved0,
                    moved1
                ))
            }
        }
    }

    /// Escape (HID 0x29 = kVK_Escape 53 lewat keymap injektor) lalu kembali ke pusat jendela sumber.
    /// Galat diabaikan (upaya terbaik); `release_all` menyusul.
    fn abort_gesture(inj: &Injector, plan: &Plan) {
        let _ = inj.send(Input::Down(Control::Key(0x29)));
        std::thread::sleep(Duration::from_millis(40));
        let _ = inj.send(Input::Up(Control::Key(0x29)));
        let _ = move_to(inj, plan, plan.start);
        std::thread::sleep(Duration::from_millis(40));
    }

    /// Selalu melepas tombol di akhir (sukses, galat, panic, atau dihentikan).
    fn run_gesture(inj: &Injector, plan: &Plan) -> Result<String, String> {
        let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| gesture_inner(inj, plan)))
            .unwrap_or_else(|_| Err("panic di thread gesture".into()));
        if r.is_err() && inj.held() {
            // Gesture terhenti sebelum selesai: batalkan sesi (Escape) dan kembali ke jendela sumber
            // sebelum melepas, agar promise tidak jatuh di tempat antara (Desktop/jendela lain).
            abort_gesture(inj, plan);
        }
        match (r, inj.release_all()) {
            (Ok(s), Ok(())) => Ok(s),
            (Err(e), Ok(())) => Err(e),
            (Ok(_), Err(e)) => Err(format!("Final release failed: {e}")),
            (Err(a), Err(b)) => Err(format!("{a}; pelepasan akhir gagal: {b}")),
        }
    }

    struct Worker {
        handle: Option<JoinHandle<()>>,
        result: Arc<Mutex<Option<Result<String, String>>>>,
        stop: Arc<AtomicBool>,
    }

    impl Worker {
        fn done(&self) -> bool {
            self.result
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .is_some()
        }
        fn take(&mut self) -> Result<String, String> {
            if let Some(h) = self.handle.take() {
                let _ = h.join();
            }
            self.result
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .take()
                .unwrap_or_else(|| Err("No result was recorded".into()))
        }
    }

    // -------------------------------------------------------------- runner (thread utama)

    struct Trial {
        n: usize,
        started: Instant,
        content: Vec<u8>,
        src: PathBuf,
        dest_root: PathBuf,
        slog: SharedSourceLog,
        dlog: SharedDropLog,
        worker: Option<Worker>,
        baseline_cc: isize,
        last_types: Vec<String>,
        saw_change: bool,
        worker_done_at: Option<Instant>,
        tl: SharedTimeline,
        // Pegangan agar tampilan hidup selama percobaan.
        _views: (Retained<NSView>, Option<Retained<NSView>>),
    }

    enum Phase {
        Countdown(Instant),
        Rest(Instant),
        Running(Box<Trial>),
        Settle(Box<Trial>, Instant),
        /// Read: tunggu tombol dilepas sebelum percobaan berikutnya.
        Release(Instant),
        Done,
    }

    struct Runner {
        cfg: Config,
        mtm: MainThreadMarker,
        report: Report,
        injector: Option<Injector>,
        src_win: Retained<NSWindow>,
        drop_win: Option<Retained<NSWindow>>,
        phase: Phase,
        done_trials: usize,
        cursor_drop: Option<(f64, f64)>,
    }

    fn pressed_left() -> bool {
        NSEvent::pressedMouseButtons() & 1 != 0
    }

    fn main_height(mtm: MainThreadMarker) -> f64 {
        // Asal Quartz dan Cocoa sama-sama layar primer (screens[0]), bukan layar key (mainScreen).
        NSScreen::screens(mtm)
            .firstObject()
            .or_else(|| NSScreen::mainScreen(mtm))
            .map_or(900.0, |s| s.frame().size.height)
    }

    fn make_window(
        mtm: MainThreadMarker,
        title: &str,
        origin: (f64, f64),
        color: Retained<NSColor>,
    ) -> Retained<NSWindow> {
        // SAFETY: padanan contoh objc2; releasedWhenClosed dimatikan karena dimiliki Retained.
        let w = unsafe {
            let w = NSWindow::initWithContentRect_styleMask_backing_defer(
                NSWindow::alloc(mtm),
                NSRect::new(NSPoint::new(origin.0, origin.1), NSSize::new(300.0, 180.0)),
                NSWindowStyleMask::Titled,
                NSBackingStoreType::Buffered,
                false,
            );
            w.setReleasedWhenClosed(false);
            w
        };
        w.setTitle(&NSString::from_str(title));
        w.setBackgroundColor(Some(&color));
        w.setLevel(3); // NSFloatingWindowLevel: tetap di atas jendela lain
        w
    }

    /// Persegi isi jendela dalam koordinat Quartz.
    fn content_rect_quartz(win: &Retained<NSWindow>, main_h: f64) -> (f64, f64, f64, f64) {
        let bounds = win.contentView().map_or(NSRect::ZERO, |v| v.bounds());
        let r = win.convertRectToScreen(bounds);
        (
            r.origin.x,
            main_h - (r.origin.y + r.size.height),
            r.size.width,
            r.size.height,
        )
    }

    fn center_of(r: (f64, f64, f64, f64)) -> (f64, f64) {
        (r.0 + r.2 / 2.0, r.1 + r.3 / 2.0)
    }

    impl Runner {
        fn new(
            cfg: Config,
            mtm: MainThreadMarker,
            report: Report,
            injector: Option<Injector>,
        ) -> Runner {
            let h = main_height(mtm);
            let src_win = make_window(
                mtm,
                "Tetituts drag probe",
                (80.0, h - 400.0),
                NSColor::systemBlueColor(),
            );
            let drop_win = (cfg.mode.injected()
                && cfg.drop == DropSpec::SelfZone
                && cfg.mode != Mode::AbortMid)
                .then(|| {
                    make_window(
                        mtm,
                        "zona drop",
                        (460.0, h - 400.0),
                        NSColor::systemGreenColor(),
                    )
                });
            let start = if cfg.mode == Mode::Inject && cfg.drop == DropSpec::Cursor {
                Phase::Countdown(Instant::now() + Duration::from_secs(8))
            } else {
                Phase::Rest(Instant::now() + Duration::from_millis(800))
            };
            Runner {
                cfg,
                mtm,
                report,
                injector,
                src_win,
                drop_win,
                phase: start,
                done_trials: 0,
                cursor_drop: None,
            }
        }

        fn show(&self) {
            self.src_win.makeKeyAndOrderFront(None);
            if let Some(w) = &self.drop_win {
                w.orderFrontRegardless();
            }
        }

        fn title(&self, s: &str) {
            self.src_win.setTitle(&NSString::from_str(s));
        }

        fn name(&self, n: usize) -> String {
            format!("{}-{:02}", self.cfg.prefix, n)
        }

        fn tick(&mut self) {
            let phase = std::mem::replace(&mut self.phase, Phase::Done);
            self.phase = match phase {
                Phase::Countdown(until) => {
                    let left = until.saturating_duration_since(Instant::now());
                    if left.is_zero() {
                        let q = drag::cocoa_to_quartz(main_height(self.mtm), {
                            let p = NSEvent::mouseLocation();
                            (p.x, p.y)
                        });
                        self.cursor_drop = Some(q);
                        Phase::Rest(Instant::now())
                    } else {
                        self.title(&format!(
                            "Place the cursor over the destination Finder folder: {:.0}s",
                            left.as_secs_f64().ceil()
                        ));
                        Phase::Countdown(until)
                    }
                }
                Phase::Rest(until) => {
                    if Instant::now() < until {
                        Phase::Rest(until)
                    } else if self.done_trials >= self.cfg.trials {
                        self.finish();
                        Phase::Done
                    } else if self.cfg.mode.injected() && pressed_left() {
                        // Jangan memulai gesture selagi tombol fisik/tersangkut ditekan.
                        self.title("Release the mouse button…");
                        if Instant::now() > until + Duration::from_secs(15) {
                            let n = self.done_trials + 1;
                            self.record(
                                n,
                                Status::Fail,
                                "The left mouse button was held for more than 15 seconds before the trial".into(),
                            );
                            Phase::Rest(Instant::now() + Duration::from_millis(300))
                        } else {
                            Phase::Rest(until)
                        }
                    } else {
                        self.start_trial()
                    }
                }
                Phase::Running(t) => self.run_trial(t),
                Phase::Settle(t, until) => {
                    if Instant::now() < until {
                        Phase::Settle(t, until)
                    } else {
                        self.conclude(t)
                    }
                }
                Phase::Release(deadline) => {
                    if !pressed_left() || Instant::now() >= deadline {
                        Phase::Rest(Instant::now() + Duration::from_millis(600))
                    } else {
                        Phase::Release(deadline)
                    }
                }
                Phase::Done => Phase::Done,
            };
        }

        fn record(&mut self, n: usize, status: Status, detail: String) {
            let name = self.name(n);
            eprintln!("{status:?} {name}: {detail}");
            self.report.push(&name, status, detail);
            self.done_trials += 1;
        }

        fn finish(&mut self) {
            if let Some(i) = &self.injector {
                if let Err(e) = i.release_all() {
                    self.report.push("release-final", Status::Fail, e);
                }
                if i.held() {
                    self.report.push(
                        "release-final",
                        Status::Fail,
                        "The button is still held down",
                    );
                }
            }
            let code = finish_report(&self.report, &self.cfg);
            std::process::exit(code);
        }

        fn start_trial(&mut self) -> Phase {
            let n = self.done_trials + 1;
            let mode = self.cfg.mode;
            let dir = self.cfg.workdir.join(format!("t{n:02}"));
            let fail = |s: &mut Runner, d: String| {
                s.record(n, Status::Fail, d);
                Phase::Rest(Instant::now() + Duration::from_millis(300))
            };
            let dest_root = dir.join("dest");
            let dest_sub = dest_root.join("sub-pilihan");
            if let Err(e) = std::fs::create_dir_all(dir.join("src"))
                .and_then(|_| std::fs::create_dir_all(&dest_sub))
            {
                return fail(self, format!("Could not create the working folder: {e}"));
            }
            let nanos = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |d| d.as_nanos());
            let content = format!(
                "tetituts drag probe {} trial {n} pid {} nonce {nanos}\n",
                mode.name(),
                std::process::id()
            )
            .into_bytes();
            let file_name = format!("probe-{n:02}.txt");
            let src = dir.join("src").join(&file_name);
            if let Err(e) = std::fs::write(&src, &content) {
                return fail(self, format!("Could not write the source file: {e}"));
            }
            let slog: SharedSourceLog = Arc::default();
            let dlog: SharedDropLog = Arc::default();
            let frame = NSRect::new(NSPoint::ZERO, NSSize::new(300.0, 180.0));
            let mut t = Trial {
                n,
                started: Instant::now(),
                content,
                src: src.clone(),
                dest_root: dest_root.clone(),
                slog: Arc::clone(&slog),
                dlog: Arc::clone(&dlog),
                worker: None,
                baseline_cc: drag::read_drag_pasteboard().change_count,
                last_types: Vec::new(),
                saw_change: false,
                worker_done_at: None,
                tl: Arc::default(),
                _views: (NSView::initWithFrame(NSView::alloc(self.mtm), frame), None),
            };
            let total = self.cfg.trials;
            if mode == Mode::Read {
                self.title(&format!(
                    "Read {n}/{total}: hold the left mouse button and drag files from Finder"
                ));
                return Phase::Running(Box::new(t));
            }
            let sv = DragSourceView::new(self.mtm, frame, src, file_name, Arc::clone(&slog));
            self.src_win.setContentView(Some(&sv));
            let sv_view: Retained<NSView> = Retained::into_super(sv);
            let dv_view = self.drop_win.as_ref().map(|w| {
                let dv = DropZoneView::new(self.mtm, frame, dest_sub, Arc::clone(&dlog));
                w.setContentView(Some(&dv));
                Retained::into_super(dv)
            });
            t._views = (sv_view, dv_view);
            if mode.injected() {
                match self.spawn_worker(&t) {
                    Ok(w) => t.worker = Some(w),
                    Err(e) => return fail(self, e),
                }
                self.title(&format!(
                    "{} {n}/{total}: the injector is running. Keep the mouse still.",
                    mode.name()
                ));
            } else if mode == Mode::Promise {
                self.title(&format!(
                    "Promise {n}/{total}: drag the blue window to a Finder subfolder"
                ));
            } else {
                self.title(&format!(
                    "Cancel {n}/{total}: drag the blue window, hold the button, then press Escape"
                ));
            }
            Phase::Running(Box::new(t))
        }

        fn spawn_worker(&self, t: &Trial) -> Result<Worker, String> {
            let inj = self.injector.clone().ok_or("No injector available")?;
            let mons = monitors::Provider::new()
                .and_then(|p| p.monitors())
                .map_err(|e| format!("daftar monitor: {e}"))?;
            let h = main_height(self.mtm);
            let src_r = content_rect_quartz(&self.src_win, h);
            let start = center_of(src_r);
            let mid = (start.0 + 70.0, start.1);
            let end = match (self.cfg.drop, &self.drop_win) {
                (DropSpec::SelfZone, Some(w)) => center_of(content_rect_quartz(w, h)),
                (DropSpec::Point(x, y), _) => (x, y),
                (DropSpec::Cursor, _) => self
                    .cursor_drop
                    .ok_or("The cursor position has not been captured")?,
                (DropSpec::SelfZone, None) => mid,
            };
            let inside = |r: (f64, f64, f64, f64), p: (f64, f64)| {
                p.0 >= r.0 && p.0 < r.0 + r.2 && p.1 >= r.1 && p.1 < r.1 + r.3
            };
            if self.cfg.mode == Mode::Inject && inside(src_r, end) {
                return Err(format!(
                    "Drop point {end:?} is inside the source window. Move the window or cursor."
                ));
            }
            let (mon_idx, mon) = mons
                .iter()
                .enumerate()
                .find(|(_, m)| {
                    let r = (
                        f64::from(m.x),
                        f64::from(m.y),
                        f64::from(m.w),
                        f64::from(m.h),
                    );
                    inside(r, start)
                })
                .map(|(i, m)| (i as u16, m.clone()))
                .ok_or_else(|| format!("Source window {start:?} is outside all monitors"))?;
            let kind = match self.cfg.mode {
                Mode::Inject => Kind::Drop,
                Mode::InjectCancel => Kind::Cancel,
                _ => Kind::Abort,
            };
            let plan = Plan {
                kind,
                mon_idx,
                mon,
                start,
                mid,
                end,
                watchdog: self.cfg.watchdog,
                slog: Arc::clone(&t.slog),
                tl: Arc::clone(&t.tl),
                stop: Arc::new(AtomicBool::new(false)),
            };
            let stop = Arc::clone(&plan.stop);
            let result: Arc<Mutex<Option<Result<String, String>>>> = Arc::default();
            let res2 = Arc::clone(&result);
            let handle = std::thread::Builder::new()
                .name("drag-probe-gesture".into())
                .spawn(move || {
                    let r = run_gesture(&inj, &plan);
                    *res2.lock().unwrap_or_else(|p| p.into_inner()) = Some(r);
                })
                .map_err(|e| format!("Could not start the worker: {e}"))?;
            Ok(Worker {
                handle: Some(handle),
                result,
                stop,
            })
        }

        fn run_trial(&mut self, mut t: Box<Trial>) -> Phase {
            let mode = self.cfg.mode;
            let elapsed = t.started.elapsed();
            if mode == Mode::Read {
                return self.run_read(t, elapsed);
            }
            if mode == Mode::Cancel {
                // Manusia: cap waktu Escape (setelah sesi mulai) dicuplik per 20 ms. Putusan memakai
                // keadaan di dalam callback `ended` (tombol/Escape), bukan cuplikan ini saja.
                let begun = t
                    .slog
                    .lock()
                    .unwrap_or_else(|p| p.into_inner())
                    .begun_at
                    .is_some();
                let mut tl = t.tl.lock().unwrap_or_else(|p| p.into_inner());
                if begun && tl.esc.is_none() && drag::escape_down() {
                    tl.esc = Some(Instant::now());
                }
            }
            let ended = t
                .slog
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .ended
                .is_some();
            if let Some(w) = &mut t.worker {
                if w.done() && t.worker_done_at.is_none() {
                    t.worker_done_at = Some(Instant::now());
                }
                if elapsed >= self.cfg.timeout {
                    w.stop.store(true, Ordering::Relaxed); // worker melepas tombol sendiri
                }
            }
            let worker_finished = t.worker.is_none() || t.worker_done_at.is_some();
            if ended && worker_finished {
                return Phase::Settle(t, Instant::now() + Duration::from_millis(2000));
            }
            // Injeksi: gesture selesai tetapi sesi tak berakhir -> beri 4 s lalu nilai (gagal).
            if let Some(d) = t.worker_done_at {
                if d.elapsed() > Duration::from_secs(4) {
                    return Phase::Settle(t, Instant::now());
                }
            }
            if elapsed >= self.cfg.timeout && worker_finished {
                return Phase::Settle(t, Instant::now());
            }
            Phase::Running(t)
        }

        fn run_read(&mut self, mut t: Box<Trial>, elapsed: Duration) -> Phase {
            let pressed = pressed_left();
            if pressed {
                let r = drag::read_drag_pasteboard();
                if r.change_count != t.baseline_cc {
                    t.saw_change = true;
                    t.last_types = r.types.clone();
                    if !r.paths.is_empty() {
                        let n = t.n;
                        let verdict =
                            drag::names_match(&self.cfg.expect, &r.paths).and_then(|_| {
                                r.paths.iter().find(|p| !p.exists()).map_or(Ok(()), |p| {
                                    Err(format!("{} was not found on disk", p.display()))
                                })
                            });
                        let names: Vec<String> =
                            r.paths.iter().map(|p| p.display().to_string()).collect();
                        let (st, d) = match verdict {
                            Ok(()) => (
                                Status::Pass,
                                format!(
                                    "Read {} files after {} ms with the left button held: {names:?}. Types: {:?}",
                                    r.paths.len(),
                                    elapsed.as_millis(),
                                    r.types
                                ),
                            ),
                            Err(e) => (Status::Fail, format!("{e}. Read {names:?}")),
                        };
                        self.record(n, st, d);
                        self.title(&format!(
                            "Read {n}: files detected. Finish the drag and release the button."
                        ));
                        return Phase::Release(Instant::now() + Duration::from_secs(30));
                    }
                }
            }
            if elapsed >= self.cfg.timeout {
                let d = format!(
                    "Timed out after {} seconds: drag observed={}, last types {:?}, no file URLs (initial changeCount {})",
                    self.cfg.timeout.as_secs(),
                    t.saw_change,
                    t.last_types,
                    t.baseline_cc
                );
                self.record(t.n, Status::Fail, d);
                return Phase::Release(Instant::now() + Duration::from_secs(30));
            }
            Phase::Running(t)
        }

        fn conclude(&mut self, mut t: Box<Trial>) -> Phase {
            let worker_note = t.worker.as_mut().map(Worker::take);
            let log = t.slog.lock().unwrap_or_else(|p| p.into_inner()).clone();
            let dlog = t.dlog.lock().unwrap_or_else(|p| p.into_inner()).clone();
            let esc = t.tl.lock().unwrap_or_else(|p| p.into_inner()).esc;
            let (st, detail) = judge_trial(&TrialInput {
                mode: self.cfg.mode,
                drop_self: self.cfg.drop == DropSpec::SelfZone,
                cfg_dest_root: self.cfg.dest_root.as_deref(),
                trial_dest_root: &t.dest_root,
                log: &log,
                dlog: &dlog,
                esc,
                worker: worker_note.as_ref(),
                src_ok: drag::source_intact(&t.src, &t.content),
                pressed_after: pressed_left(),
                content: &t.content,
                ms: t.started.elapsed().as_millis(),
            });
            self.record(t.n, st, detail);
            Phase::Rest(Instant::now() + Duration::from_millis(800))
        }
    }

    /// Masukan putusan satu percobaan (semua sudah dikumpulkan; fungsi putusan murni tanpa AppKit).
    struct TrialInput<'a> {
        mode: Mode,
        drop_self: bool,
        cfg_dest_root: Option<&'a Path>,
        trial_dest_root: &'a Path,
        log: &'a SourceLog,
        dlog: &'a DropLog,
        esc: Option<Instant>,
        worker: Option<&'a Result<String, String>>,
        src_ok: Result<(), String>,
        pressed_after: bool,
        content: &'a [u8],
        ms: u128,
    }

    /// Aturan lulus/gagal satu percobaan. Murni: bisa diuji tanpa GUI/izin.
    fn judge_trial(i: &TrialInput) -> (Status, String) {
        let (mode, log, dlog) = (i.mode, i.log, i.dlog);
        let mut problems: Vec<String> = Vec::new();
        let mut notes: Vec<String> = Vec::new();
        match i.worker {
            Some(Ok(s)) => notes.push(s.clone()),
            Some(Err(e)) => problems.push(format!("Injected gesture: {e}")),
            None => {}
        }
        if let Err(e) = &i.src_ok {
            problems.push(e.clone());
        }
        if mode.injected() && i.pressed_after {
            problems.push("The left button is still held down after the trial".into());
        }
        if matches!(mode, Mode::Cancel | Mode::InjectCancel) {
            match drag::judge_cancel(i.esc, log.esc_at_end, log.buttons_at_end, log.ended_at) {
                Ok(ts) => notes.push(format!("State at session end: {ts}")),
                Err(e) => problems.push(e),
            }
        }
        match log.ended {
            None => problems.push(
                "The drag session never ended (draggingSession:endedAtPoint was not called)".into(),
            ),
            Some((pt, op)) => {
                notes.push(format!(
                    "Ended at ({:.0},{:.0}), operation={op} (0=canceled or no drop), moves={}",
                    pt.0, pt.1, log.moved
                ));
                if mode.expects_no_delivery() {
                    if mode != Mode::AbortMid && op != 0 {
                        problems.push(format!("The drag was not canceled (operation {op})"));
                    }
                } else if op == 0 {
                    problems.push("The drag ended without a drop (operation none)".into());
                }
            }
        }
        if let Some(e) = &log.write_error {
            problems.push(format!("Could not write the file promise: {e}"));
        }
        if mode.expects_no_delivery() {
            if !log.written.is_empty() || log.promise_calls > 0 || !dlog.delivered.is_empty() {
                problems.push(format!(
                    "Unexpected file delivery: promise_calls={} written={:?} received={:?}",
                    log.promise_calls, log.written, dlog.delivered
                ));
            }
        } else if log.ended.is_some_and(|(_, op)| op != 0) {
            match log.written.first() {
                None => problems
                    .push("The drop was accepted but the file promise was never written".into()),
                Some(p) => {
                    let root: Option<&Path> = if i.drop_self && mode == Mode::Inject {
                        Some(i.trial_dest_root)
                    } else {
                        i.cfg_dest_root
                    };
                    match drag::verify_delivery(root, p, i.content) {
                        Ok(()) => notes.push(format!(
                            "File at {} (contents match and the source is intact)",
                            p.display()
                        )),
                        Err(e) => problems.push(e),
                    }
                }
            }
            if mode == Mode::Inject
                && i.drop_self
                && (dlog.delivered.is_empty() || !dlog.errors.is_empty())
            {
                problems.push(format!(
                    "Drop zone: received={:?} errors={:?}",
                    dlog.delivered, dlog.errors
                ));
            }
        }
        notes.push(format!("{} ms", i.ms));
        if problems.is_empty() {
            (Status::Pass, notes.join("; "))
        } else {
            (
                Status::Fail,
                format!("{} | {}", problems.join("; "), notes.join("; ")),
            )
        }
    }

    // -------------------------------------------------------------- sinyal / terminate

    /// Set sebelum melepas tombol di jalur sinyal/terminate: `Injector::send` menolak event baru.
    static SHUTDOWN: AtomicBool = AtomicBool::new(false);

    /// Jalur sinyal (dipisah dari `sigwait` agar bisa diuji tanpa sinyal nyata): hentikan,
    /// lepas tombol, kembalikan kode keluar 128+sinyal.
    fn on_signal(sig: i32, stop: &dyn Fn(), release: &dyn Fn()) -> i32 {
        stop();
        release();
        128 + sig
    }

    // SIGHUP=1, SIGINT=2, SIGTERM=15 (macOS). `sigset_t` = u32 di macOS.
    const SIGNALS: [i32; 3] = [1, 2, 15];
    extern "C" {
        fn sigemptyset(set: *mut u32) -> i32;
        fn sigaddset(set: *mut u32, sig: i32) -> i32;
        fn pthread_sigmask(how: i32, set: *const u32, old: *mut u32) -> i32;
        fn sigwait(set: *const u32, sig: *mut i32) -> i32;
    }

    fn signal_set() -> u32 {
        let mut set = 0u32;
        // SAFETY: `set` adalah sigset_t sah; nomor sinyal konstan.
        unsafe {
            sigemptyset(&mut set);
            for s in SIGNALS {
                sigaddset(&mut set, s);
            }
        }
        set
    }

    /// Blokir SIGHUP/SIGINT/SIGTERM di thread ini (diwarisi semua thread berikutnya). Panggil
    /// PERTAMA di `main`, sebelum thread apa pun dibuat.
    fn block_signals() {
        let set = signal_set();
        // SAFETY: SIG_BLOCK = 1; `set` sah; old = null diizinkan.
        unsafe { pthread_sigmask(1, &set, std::ptr::null_mut()) };
    }

    /// Satu thread `sigwait`: lepas tombol lalu keluar 128+sinyal.
    fn spawn_signal_thread(inj: Option<Injector>) {
        let set = signal_set();
        let r = std::thread::Builder::new()
            .name("drag-probe-signal".into())
            .spawn(move || {
                let mut sig = 0i32;
                // SAFETY: `set` sah; sinyal-sinyal ini diblokir di semua thread.
                if unsafe { sigwait(&set, &mut sig) } != 0 {
                    return;
                }
                let code = on_signal(sig, &|| SHUTDOWN.store(true, Ordering::SeqCst), &|| {
                    if let Some(i) = &inj {
                        let _ = i.release_all();
                    }
                });
                eprintln!("drag_probe: signal {sig}, button released, exit code {code}");
                std::process::exit(code);
            });
        if let Err(e) = r {
            eprintln!("drag_probe: could not create the signal thread: {e}");
        }
    }

    /// `NSApplicationWillTerminateNotification` (mis. Dock > Quit): lepas tombol.
    fn install_terminate_observer(inj: Injector) {
        let block = RcBlock::new(move |_n: NonNull<NSNotification>| {
            SHUTDOWN.store(true, Ordering::SeqCst);
            let _ = inj.release_all();
        });
        // SAFETY: nama notifikasi global AppKit; blok dipanggil di antrean pemanggil (thread utama).
        let obs = unsafe {
            NSNotificationCenter::defaultCenter().addObserverForName_object_queue_usingBlock(
                Some(NSApplicationWillTerminateNotification),
                None,
                None,
                &block,
            )
        };
        std::mem::forget(obs); // hidup sepanjang proses
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        fn a(s: &[&str]) -> Vec<String> {
            s.iter().map(|x| x.to_string()).collect()
        }

        #[test]
        fn parses_modes_and_options() {
            let c = parse_args(&a(&[
                "--self-test",
                "inject",
                "--trials",
                "3",
                "--drop",
                "10,20",
                "--watchdog",
                "2",
            ]))
            .unwrap()
            .unwrap();
            assert_eq!(c.mode, Mode::Inject);
            assert_eq!(c.trials, 3);
            assert_eq!(c.drop, DropSpec::Point(10.0, 20.0));
            assert_eq!(c.timeout, Duration::from_secs(20));
            let r = parse_args(&a(&["read", "--expect", "a.txt,b.txt"]))
                .unwrap()
                .unwrap();
            assert_eq!(r.expect, a(&["a.txt", "b.txt"]));
            assert_eq!(r.timeout, Duration::from_secs(60));
            assert!(parse_args(&a(&["--help"])).unwrap().is_none());
        }

        #[test]
        fn rejects_bad_args() {
            assert!(parse_args(&a(&[])).is_err());
            assert!(parse_args(&a(&["nope"])).is_err());
            assert!(parse_args(&a(&["read", "--trials", "0"])).is_err());
            assert!(parse_args(&a(&["read", "--trials"])).is_err());
            assert!(parse_args(&a(&["read", "--bogus"])).is_err());
            assert!(parse_args(&a(&["inject", "--drop", "abc"])).is_err());
        }

        #[test]
        fn abort_mid_timeout_outlasts_watchdog() {
            // Bawaan menyesuaikan watchdog panjang.
            let c = parse_args(&a(&["abort-mid", "--watchdog", "30"]))
                .unwrap()
                .unwrap();
            assert!(c.timeout >= Duration::from_secs(40), "{:?}", c.timeout);
            let c = parse_args(&a(&["abort-mid"])).unwrap().unwrap();
            assert_eq!(c.timeout, Duration::from_secs(23));
            // Eksplisit terlalu rendah ditolak; tepat di batas diterima.
            assert!(parse_args(&a(&["abort-mid", "--watchdog", "30", "--timeout", "20"])).is_err());
            assert!(parse_args(&a(&["abort-mid", "--watchdog", "5", "--timeout", "14"])).is_err());
            assert!(parse_args(&a(&["abort-mid", "--watchdog", "5", "--timeout", "15"])).is_ok());
        }

        // ---- judge_trial

        struct Fx {
            dir: PathBuf,
            root: PathBuf,
            src_ok: PathBuf,
            outside: PathBuf,
            direct: PathBuf,
            t0: Instant,
        }

        const BODY: &[u8] = b"isi";

        fn fx(tag: &str) -> Fx {
            let dir = std::env::temp_dir().join(format!(
                "tetituts-judge-{}-{tag}-{}",
                std::process::id(),
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .unwrap()
                    .as_nanos()
            ));
            let root = dir.join("dest");
            let ok = root.join("sub").join("f.txt");
            let outside = dir.join("lain").join("sub").join("f.txt");
            let direct = root.join("g.txt");
            for p in [&ok, &outside, &direct] {
                std::fs::create_dir_all(p.parent().unwrap()).unwrap();
                std::fs::write(p, BODY).unwrap();
            }
            Fx {
                dir,
                root,
                src_ok: ok,
                outside,
                direct,
                t0: Instant::now(),
            }
        }

        /// Log yang lulus untuk `mode` (sebelum dirusak oleh tiap tes).
        fn good(mode: Mode, f: &Fx) -> (SourceLog, DropLog) {
            let mut l = SourceLog {
                begun_at: Some((0.0, 0.0)),
                moved: 5,
                ended_at: Some(f.t0 + Duration::from_millis(500)),
                buttons_at_end: Some(1),
                esc_at_end: Some(true),
                ..SourceLog::default()
            };
            let mut d = DropLog::default();
            if mode.expects_no_delivery() {
                l.ended = Some(((1.0, 1.0), 0));
            } else {
                l.ended = Some(((1.0, 1.0), 1));
                l.promise_calls = 1;
                l.written = vec![f.src_ok.clone()];
                l.buttons_at_end = Some(0);
                l.esc_at_end = Some(false);
                if mode == Mode::Inject {
                    d.delivered = vec![f.src_ok.clone()];
                }
            }
            (l, d)
        }

        const MODES: [Mode; 6] = [
            Mode::Read,
            Mode::Promise,
            Mode::Cancel,
            Mode::Inject,
            Mode::InjectCancel,
            Mode::AbortMid,
        ];

        fn judge(
            mode: Mode,
            f: &Fx,
            l: &SourceLog,
            d: &DropLog,
            esc: Option<Instant>,
        ) -> (Status, String) {
            let worker = Ok::<String, String>("w".into());
            judge_trial(&TrialInput {
                mode,
                drop_self: true,
                cfg_dest_root: Some(&f.root),
                trial_dest_root: &f.root,
                log: l,
                dlog: d,
                esc,
                worker: mode.injected().then_some(&worker),
                src_ok: Ok(()),
                pressed_after: false,
                content: BODY,
                ms: 1,
            })
        }

        fn esc_for(mode: Mode, f: &Fx) -> Option<Instant> {
            matches!(mode, Mode::Cancel | Mode::InjectCancel)
                .then(|| f.t0 + Duration::from_millis(400))
        }

        #[test]
        fn judge_trial_passes_valid_trial_in_every_playable_mode() {
            let f = fx("pass");
            for mode in [
                Mode::Promise,
                Mode::Cancel,
                Mode::Inject,
                Mode::InjectCancel,
                Mode::AbortMid,
            ] {
                let (l, d) = good(mode, &f);
                let (st, det) = judge(mode, &f, &l, &d, esc_for(mode, &f));
                assert_eq!(st, Status::Pass, "{mode:?}: {det}");
            }
            std::fs::remove_dir_all(&f.dir).unwrap();
        }

        #[test]
        fn judge_trial_drop_modes_fail_when_op_zero() {
            let f = fx("op0");
            for mode in [Mode::Promise, Mode::Inject] {
                let (mut l, d) = good(mode, &f);
                l.ended = Some(((1.0, 1.0), 0));
                let (st, det) = judge(mode, &f, &l, &d, None);
                assert_eq!(st, Status::Fail, "{mode:?}");
                assert!(det.contains("without a drop"), "{det}");
            }
            std::fs::remove_dir_all(&f.dir).unwrap();
        }

        #[test]
        fn judge_trial_cancel_modes_fail_when_op_nonzero_but_abort_mid_ignores_op() {
            let f = fx("opnz");
            for mode in [Mode::Cancel, Mode::InjectCancel] {
                let (mut l, d) = good(mode, &f);
                l.ended = Some(((1.0, 1.0), 1));
                let (st, det) = judge(mode, &f, &l, &d, esc_for(mode, &f));
                assert_eq!(st, Status::Fail, "{mode:?}");
                assert!(det.contains("was not canceled"), "{det}");
            }
            let (mut l, d) = good(Mode::AbortMid, &f);
            l.ended = Some(((1.0, 1.0), 1));
            assert_eq!(judge(Mode::AbortMid, &f, &l, &d, None).0, Status::Pass);
            std::fs::remove_dir_all(&f.dir).unwrap();
        }

        #[test]
        fn judge_trial_no_delivery_modes_fail_on_any_written_file() {
            let f = fx("written");
            for mode in [Mode::Cancel, Mode::InjectCancel, Mode::AbortMid] {
                for variant in 0..3 {
                    let (mut l, mut d) = good(mode, &f);
                    match variant {
                        0 => l.written = vec![f.src_ok.clone()],
                        1 => l.promise_calls = 1,
                        _ => d.delivered = vec![f.src_ok.clone()],
                    }
                    let (st, det) = judge(mode, &f, &l, &d, esc_for(mode, &f));
                    assert_eq!(st, Status::Fail, "{mode:?} v{variant}");
                    assert!(det.contains("Unexpected file delivery"), "{det}");
                }
            }
            std::fs::remove_dir_all(&f.dir).unwrap();
        }

        #[test]
        fn judge_trial_delivery_must_be_in_subfolder_of_root() {
            let f = fx("root");
            for (bad, frag) in [
                (&f.outside, "outside the root"),
                (&f.direct, "expected a subfolder"),
            ] {
                let (mut l, d) = good(Mode::Inject, &f);
                l.written = vec![bad.clone()];
                let (st, det) = judge(Mode::Inject, &f, &l, &d, None);
                assert_eq!(st, Status::Fail);
                assert!(det.contains(frag), "{det}");
            }
            // Akar dipilih per mode: `inject --drop self` memakai akar percobaan (skrip H-4
            // menjalankannya TANPA --dest-root); `inject` tanpa drop self dan `promise` (yang
            // drop_self-nya true karena --drop bawaan SelfZone) memakai --dest-root.
            let lain = f.dir.join("lain");
            let roots = |drop_self: bool, cfg: Option<&Path>, written: &PathBuf| {
                let (mut l, d) = good(Mode::Inject, &f);
                l.written = vec![written.clone()];
                let worker = Ok::<String, String>("w".into());
                judge_trial(&TrialInput {
                    mode: Mode::Inject,
                    drop_self,
                    cfg_dest_root: cfg,
                    trial_dest_root: &f.root,
                    log: &l,
                    dlog: &d,
                    esc: None,
                    worker: Some(&worker),
                    src_ok: Ok(()),
                    pressed_after: false,
                    content: BODY,
                    ms: 1,
                })
            };
            assert_eq!(roots(true, None, &f.src_ok).0, Status::Pass);
            let (st, det) = roots(true, None, &f.outside);
            assert_eq!(st, Status::Fail);
            assert!(det.contains("outside the root"), "{det}");
            let (st, det) = roots(false, Some(&lain), &f.src_ok);
            assert_eq!(st, Status::Fail);
            assert!(det.contains("outside the root"), "{det}");
            // `promise` dengan drop_self=true tetap memakai --dest-root, bukan akar percobaan:
            // akar konfigurasi dan akar percobaan sengaja dibuat berbeda.
            let promise = |cfg: &Path, trial: &Path| {
                let (l, d) = good(Mode::Promise, &f);
                judge_trial(&TrialInput {
                    mode: Mode::Promise,
                    drop_self: true,
                    cfg_dest_root: Some(cfg),
                    trial_dest_root: trial,
                    log: &l,
                    dlog: &d,
                    esc: None,
                    worker: None,
                    src_ok: Ok(()),
                    pressed_after: false,
                    content: BODY,
                    ms: 1,
                })
            };
            let (st, det) = promise(&f.root, &lain);
            assert_eq!(st, Status::Pass, "{det}");
            let (st, det) = promise(&lain, &f.root);
            assert_eq!(st, Status::Fail);
            assert!(det.contains("outside the root"), "{det}");
            // Mode promise: berkas di luar --dest-root = gagal.
            let (mut l, d) = good(Mode::Promise, &f);
            l.written = vec![f.outside.clone()];
            assert_eq!(judge(Mode::Promise, &f, &l, &d, None).0, Status::Fail);
            // Drop sah tanpa promise tertulis = gagal.
            let (mut l, d) = good(Mode::Promise, &f);
            l.written.clear();
            let (st, det) = judge(Mode::Promise, &f, &l, &d, None);
            assert_eq!(st, Status::Fail);
            assert!(det.contains("was never written"), "{det}");
            // Isi berbeda = gagal.
            std::fs::write(&f.src_ok, b"lain").unwrap();
            let (l, d) = good(Mode::Promise, &f);
            assert_eq!(judge(Mode::Promise, &f, &l, &d, None).0, Status::Fail);
            std::fs::remove_dir_all(&f.dir).unwrap();
        }

        #[test]
        fn judge_trial_inject_requires_clean_drop_zone() {
            let f = fx("zone");
            let (l, mut d) = good(Mode::Inject, &f);
            d.errors = vec!["x".into()];
            assert_eq!(judge(Mode::Inject, &f, &l, &d, None).0, Status::Fail);
            d.errors.clear();
            d.delivered.clear();
            assert_eq!(judge(Mode::Inject, &f, &l, &d, None).0, Status::Fail);
            std::fs::remove_dir_all(&f.dir).unwrap();
        }

        #[test]
        fn judge_trial_fails_on_source_changed_pressed_worker_error_write_error_and_no_end() {
            let f = fx("misc");
            for mode in MODES.into_iter().filter(|m| *m != Mode::Read) {
                let (l, d) = good(mode, &f);
                let esc = esc_for(mode, &f);
                let run = |src_ok: Result<(), String>,
                           pressed: bool,
                           worker: Option<Result<String, String>>,
                           l: &SourceLog| {
                    judge_trial(&TrialInput {
                        mode,
                        drop_self: true,
                        cfg_dest_root: Some(&f.root),
                        trial_dest_root: &f.root,
                        log: l,
                        dlog: &d,
                        esc,
                        worker: worker.as_ref(),
                        src_ok,
                        pressed_after: pressed,
                        content: BODY,
                        ms: 1,
                    })
                };
                let w = || mode.injected().then(|| Ok("w".to_string()));
                assert_eq!(run(Ok(()), false, w(), &l).0, Status::Pass, "{mode:?}");
                let (st, det) = run(Err("Source file changed".into()), false, w(), &l);
                assert_eq!(st, Status::Fail, "{mode:?}");
                assert!(det.contains("Source file changed"));
                if mode.injected() {
                    let (st, det) = run(Ok(()), true, w(), &l);
                    assert_eq!(st, Status::Fail, "{mode:?}");
                    assert!(det.contains("still held down"), "{det}");
                    let (st, det) = run(Ok(()), false, Some(Err("error".into())), &l);
                    assert_eq!(st, Status::Fail, "{mode:?}");
                    assert!(det.contains("Injected gesture: error"), "{det}");
                } else {
                    // Mode manusia: tombol tertahan setelahnya tidak dinilai.
                    assert_eq!(run(Ok(()), true, None, &l).0, Status::Pass, "{mode:?}");
                }
                let mut l2 = l.clone();
                l2.write_error = Some("disk penuh".into());
                assert_eq!(run(Ok(()), false, w(), &l2).0, Status::Fail, "{mode:?}");
                let mut l3 = l.clone();
                l3.ended = None;
                l3.ended_at = None;
                assert_eq!(run(Ok(()), false, w(), &l3).0, Status::Fail, "{mode:?}");
            }
            std::fs::remove_dir_all(&f.dir).unwrap();
        }

        #[test]
        fn judge_trial_cancel_requires_button_still_down_at_end_and_escape_recorded() {
            let f = fx("cancel");
            for mode in [Mode::Cancel, Mode::InjectCancel] {
                let (l, d) = good(mode, &f);
                let esc = esc_for(mode, &f);
                assert_eq!(judge(mode, &f, &l, &d, esc).0, Status::Pass);
                // Tombol sudah dilepas saat sesi berakhir (lulus palsu di desain lama).
                let mut l1 = l.clone();
                l1.buttons_at_end = Some(0);
                let (st, det) = judge(mode, &f, &l1, &d, esc);
                assert_eq!(st, Status::Fail, "{mode:?}");
                assert!(det.contains("already released"), "{det}");
                let mut l1b = l.clone();
                l1b.buttons_at_end = None;
                assert_eq!(judge(mode, &f, &l1b, &d, esc).0, Status::Fail);
                // Escape tak tercatat sama sekali.
                let mut l2 = l.clone();
                l2.esc_at_end = Some(false);
                let (st, det) = judge(mode, &f, &l2, &d, None);
                assert_eq!(st, Status::Fail, "{mode:?}");
                assert!(det.contains("Escape was not recorded"), "{det}");
                // Escape hanya dari keadaan saat akhir (sesi berakhir di dalam keyDown): lulus.
                assert_eq!(judge(mode, &f, &l, &d, None).0, Status::Pass, "{mode:?}");
                // Escape dicuplik setelah akhir tidak dihitung.
                let late = Some(f.t0 + Duration::from_millis(900));
                assert_eq!(judge(mode, &f, &l2, &d, late).0, Status::Fail);
                // Batas esc == ended dihitung sebelum akhir.
                let at_end = l.ended_at;
                assert_eq!(judge(mode, &f, &l2, &d, at_end).0, Status::Pass);
            }
            std::fs::remove_dir_all(&f.dir).unwrap();
        }

        // ---- jalur sinyal

        #[test]
        fn on_signal_stops_releases_and_returns_128_plus_signal() {
            use std::cell::Cell;
            for (sig, code) in [(2, 130), (15, 143), (1, 129)] {
                let order = Cell::new(0u8);
                let stopped = Cell::new(0u8);
                let released = Cell::new(0u8);
                let c = on_signal(
                    sig,
                    &|| {
                        order.set(order.get() + 1);
                        stopped.set(order.get());
                    },
                    &|| {
                        order.set(order.get() + 1);
                        released.set(order.get());
                    },
                );
                assert_eq!(c, code);
                assert_eq!(
                    (stopped.get(), released.get()),
                    (1, 2),
                    "stop dulu, lalu lepas"
                );
            }
        }

        #[test]
        fn signal_mask_covers_hup_int_term() {
            let set = signal_set();
            for sig in SIGNALS {
                assert_ne!(set & (1 << (sig - 1)), 0, "sinyal {sig}");
            }
            assert_eq!(set.count_ones(), 3);
        }

        #[test]
        fn name_prefix_defaults_to_mode() {
            let c = parse_args(&a(&["inject"])).unwrap().unwrap();
            assert_eq!(c.prefix, "inject");
            let c = parse_args(&a(&["inject", "--name-prefix", "inject-finder"]))
                .unwrap()
                .unwrap();
            assert_eq!(c.prefix, "inject-finder");
        }
    }
}
