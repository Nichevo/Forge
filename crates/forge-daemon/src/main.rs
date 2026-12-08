//! `forged`: the Forge background service. Same as `forge serve`.

#[tokio::main]
async fn main() {
    let result = async {
        let paths = forge_daemon::Paths::from_env()?;
        forge_daemon::serve(paths).await
    }
    .await;
    if let Err(e) = result {
        forge_core::log_err!("error: {e:#}");
        std::process::exit(1);
    }
}
