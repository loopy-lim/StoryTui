use std::process::{Command, ExitCode};

fn main() -> std::io::Result<ExitCode> {
    let mut command = Command::new("nsh");
    command
        .args(["run", env!("CARGO_MANIFEST_DIR")])
        .args(std::env::args_os().skip(1));
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        Err(command.exec())
    }
    #[cfg(not(unix))]
    {
        Ok(ExitCode::from(command.status()?.code().unwrap_or(1) as u8))
    }
}
