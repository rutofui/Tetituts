#[cfg(any(windows, test))]
mod focus_keys;
#[cfg(windows)]
mod windows;

#[cfg(windows)]
fn main() -> std::process::ExitCode {
    let mut args = std::env::args_os().skip(1);
    let focus_test = match (args.next(), args.next()) {
        (None, None) => false,
        (Some(flag), None) if flag == "--focus-test" => true,
        _ => {
            eprintln!("Usage: tetituts-windows-probe [--focus-test]");
            return std::process::ExitCode::FAILURE;
        }
    };
    match windows::run(focus_test) {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("{error}");
            std::process::ExitCode::FAILURE
        }
    }
}

#[cfg(not(windows))]
fn main() -> std::process::ExitCode {
    eprintln!("The Win32 probe must run in an interactive Windows session.");
    std::process::ExitCode::FAILURE
}
