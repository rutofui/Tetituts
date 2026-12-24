//! A Windows system cursor replacement outlives a killed process. The
//! desktop starts a small copy of itself before installing input hooks.
//! Losing the anonymous pipe without a clean shutdown lets that copy
//! recover a marked change, even if the user never reopens Tetituts.

use super::recovery::Reservation;
use std::io::{self, BufRead, BufReader, Read, Write};
use std::os::windows::process::CommandExt;
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};
use windows_sys::Win32::System::Threading::CREATE_NO_WINDOW;

const ARG: &str = "--tetituts-cursor-recovery";
const START: &[u8] = b"Tetituts cursor watch 1\n";
const READY: &str = "Tetituts cursor ready";
const CLEAN: u8 = b'Q';
static DESKTOP: AtomicBool = AtomicBool::new(false);

/// Call once, before opening a profile, creating a window or running an
/// installer. Other hosts of the adapter never launch a copy of themselves.
pub fn desktop_process(args: &[String]) -> Option<i32> {
    if !args.iter().any(|a| a == ARG) {
        DESKTOP.store(true, Ordering::Release);
        return None;
    }
    if args.len() != 1 {
        return Some(2);
    }
    Some(match listen(io::stdin().lock(), io::stdout().lock()) {
        Ok(true) => i32::from(!recover(Reservation::acquire, super::reload)),
        Ok(false) => 0,
        Err(_) => 2,
    })
}

// Read only the fixed greeting and one shutdown byte. The helper accepts
// neither a command nor a PID, profile name, path, or cursor from the caller.
fn listen(mut parent: impl Read, mut reply: impl Write) -> io::Result<bool> {
    let mut hello = [0; START.len()];
    parent.read_exact(&mut hello)?;
    if hello != START {
        return Err(io::ErrorKind::InvalidData.into());
    }
    writeln!(reply, "{READY}")?;
    reply.flush()?;
    let mut byte = [0];
    Ok(parent.read_exact(&mut byte).is_err() || byte[0] != CLEAN)
}

fn recover(
    mut acquire: impl FnMut() -> io::Result<Reservation>,
    reload: impl Fn() -> bool,
) -> bool {
    // Windows may close the pipe before releasing the owner's reservation.
    // A different active profile always retains its own exclusive handle.
    let until = Instant::now() + Duration::from_secs(2);
    loop {
        if let Ok(owner) = acquire() {
            if owner.restore(false, &reload) {
                return true;
            }
        }
        if Instant::now() >= until {
            return false;
        }
        std::thread::sleep(Duration::from_millis(25));
    }
}

#[derive(Default)]
pub(crate) struct ExitWatch {
    child: Option<Child>,
    armed: Arc<AtomicBool>,
}

impl ExitWatch {
    pub(crate) fn start() -> Self {
        if !DESKTOP.load(Ordering::Acquire) {
            return Self::default();
        }
        let result =
            std::env::current_exe().and_then(|exe| Self::launch(Command::new(exe).arg(ARG)));
        result.unwrap_or_default()
    }

    fn launch(command: &mut Command) -> io::Result<Self> {
        let mut child = command
            .creation_flags(CREATE_NO_WINDOW)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()?;
        child.stdin.as_mut().unwrap().write_all(START)?;
        let output = child.stdout.take().unwrap();
        let armed = Arc::new(AtomicBool::new(false));
        let ready = armed.clone();
        // Never wait for process startup or pipe I/O in a keyboard hook.
        std::thread::Builder::new()
            .name("tetituts-cursor-ready".into())
            .spawn(move || {
                if BufReader::new(output.take(256))
                    .lines()
                    .map_while(Result::ok)
                    .any(|line| line == READY)
                {
                    ready.store(true, Ordering::Release);
                }
            })?;
        Ok(Self {
            child: Some(child),
            armed,
        })
    }

    pub(crate) fn can_hide(&mut self) -> bool {
        match &mut self.child {
            Some(child) => {
                self.armed.load(Ordering::Acquire) && matches!(child.try_wait(), Ok(None))
            }
            None => !DESKTOP.load(Ordering::Acquire),
        }
    }
}

impl Drop for ExitWatch {
    fn drop(&mut self) {
        let Some(child) = &mut self.child else { return };
        // The capture loop is finished and all hooks have been removed.
        if let Some(mut input) = child.stdin.take() {
            if !super::is_hidden() && !super::RESTORE_PENDING.load(Ordering::Acquire) {
                let _ = input.write_all(&[CLEAN]);
            }
        }
        // Let an ordinary quit release the executable before an update.
        // A stalled child cannot indefinitely block shutdown.
        let until = Instant::now() + Duration::from_millis(300);
        while Instant::now() < until && matches!(child.try_wait(), Ok(None)) {
            std::thread::sleep(Duration::from_millis(5));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_valid_session_can_request_recovery() {
        let mut output = Vec::new();
        assert!(listen(&b"unrelated"[..], &mut output).is_err());
        assert!(output.is_empty());
        assert!(listen(START, &mut output).unwrap());
        assert_eq!(output, format!("{READY}\n").as_bytes());
        let clean = [START, &[CLEAN]].concat();
        assert!(!listen(&clean[..], io::sink()).unwrap());
    }

    const TEST_ROLE: &str = "TETITUTS_PRIVATE_CURSOR_TEST";
    const TEST_PARENT: &str = "TETITUTS_PRIVATE_CURSOR_OWNER";

    fn command(role: &str, parent: u32) -> Command {
        let mut cmd = Command::new(std::env::current_exe().unwrap());
        cmd.args([
            "--exact",
            "cursor::watch::tests::clean_exit_disarms_the_helper",
            "--nocapture",
        ])
        .env(TEST_ROLE, role)
        .env(TEST_PARENT, parent.to_string());
        cmd
    }

    fn test_owner(pid: u32) -> io::Result<Reservation> {
        Reservation::named(&format!("Tetituts.CursorWatchTest.{pid}"))
    }

    // Only the temporary atom above is ever touched. Neither the test app
    // nor its helper calls SetSystemCursor or reloads the system scheme.
    #[test]
    fn clean_exit_disarms_the_helper() {
        let Ok(role) = std::env::var(TEST_ROLE) else {
            let mut watch = ExitWatch::launch(&mut command("helper", std::process::id())).unwrap();
            let deadline = Instant::now() + Duration::from_secs(5);
            while !watch.can_hide() {
                assert!(Instant::now() < deadline, "missing readiness reply");
                std::thread::sleep(Duration::from_millis(5));
            }
            let child = watch.child.as_mut().unwrap();
            child.stdin.take().unwrap().write_all(&[CLEAN]).unwrap();
            loop {
                if let Some(status) = child.try_wait().unwrap() {
                    assert!(status.success());
                    break;
                }
                assert!(Instant::now() < deadline, "helper survived clean shutdown");
                std::thread::sleep(Duration::from_millis(5));
            }
            assert!(!watch.can_hide());
            return;
        };
        let id = std::env::var(TEST_PARENT).unwrap().parse::<u32>().unwrap();
        match role.as_str() {
            "owner" => {
                let owner = test_owner(id).unwrap();
                let mut watch = ExitWatch::launch(&mut command("helper", id)).unwrap();
                let deadline = Instant::now() + Duration::from_secs(5);
                while !watch.can_hide() {
                    assert!(Instant::now() < deadline, "cursor helper did not answer");
                    std::thread::sleep(Duration::from_millis(5));
                }
                owner.mark().unwrap();
                assert!(!owner.restore(false, || false));
                println!("test owner armed");
                io::stdout().flush().unwrap();
                // Skip every destructor, including the clean shutdown byte.
                std::process::exit(0);
            }
            "helper" => {
                println!();
                if listen(io::stdin().lock(), io::stdout().lock()).unwrap() {
                    assert!(recover(|| test_owner(id), || true));
                }
                std::process::exit(0);
            }
            _ => unreachable!(),
        }
    }

    #[test]
    fn abrupt_exit_removes_the_marker_without_relaunching_the_owner() {
        let pid = std::process::id();
        let result = command("owner", pid)
            .creation_flags(CREATE_NO_WINDOW)
            .stdin(Stdio::null())
            .output()
            .unwrap();
        assert!(
            result.status.success(),
            "{}",
            String::from_utf8_lossy(&result.stderr)
        );
        assert!(String::from_utf8_lossy(&result.stdout).contains("test owner armed"));
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            if let Ok(owner) = test_owner(pid) {
                if owner.restore(false, || false) {
                    break;
                }
                if Instant::now() >= deadline {
                    owner.restore(false, || true);
                    panic!("cursor helper left the interrupted marker");
                }
            }
            assert!(Instant::now() < deadline, "reservation remained locked");
            std::thread::sleep(Duration::from_millis(25));
        }
    }
}
