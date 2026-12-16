//! `forged`: the Forge background service. Same as `forge serve`.

#[tokio::main]
async fn main() {
    // `forged --keep <folder>`: hold one of your shells (see keep.rs).
    let args: Vec<std::ffi::OsString> = std::env::args_os().collect();
    if args.get(1).is_some_and(|a| a == forge_core::keep::ARG) {
        let dir = std::path::PathBuf::from(args.get(2).cloned().unwrap_or_default());
        let code = i32::from(forge_core::keep::run(&dir).is_err());
        std::process::exit(code);
    }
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
