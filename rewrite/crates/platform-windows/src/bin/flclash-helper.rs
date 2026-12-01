#[cfg(windows)]
fn main() -> std::process::ExitCode {
    match flclash_platform_windows::helper_command(std::env::args_os().skip(1)) {
        Ok(result) => {
            println!("{result}");
            std::process::ExitCode::SUCCESS
        }
        Err(error) => {
            eprintln!("{}", serde_json::json!({"error": error}));
            std::process::ExitCode::FAILURE
        }
    }
}

#[cfg(not(windows))]
fn main() -> std::process::ExitCode {
    eprintln!("FlClashX Windows Helper requires Windows");
    std::process::ExitCode::FAILURE
}
