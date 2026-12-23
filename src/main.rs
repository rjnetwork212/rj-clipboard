#[cfg(target_os = "linux")]
mod cli;

#[cfg(target_os = "linux")]
fn main() -> std::process::ExitCode {
    cli::main()
}

#[cfg(not(target_os = "linux"))]
fn main() -> std::process::ExitCode {
    eprintln!("rj-clipboard: Di macOS gunakan RJ Clipboard.app (bash macos/build.sh)");
    std::process::ExitCode::FAILURE
}
