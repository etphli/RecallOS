#[tokio::main]
async fn main() -> std::process::ExitCode {
    match recallos_pi_browser_bridge::command().await {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("{error}");
            std::process::ExitCode::FAILURE
        }
    }
}
