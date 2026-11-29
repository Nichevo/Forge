//! `forge update` against a fake GitHub: find the release, download the zip
//! for this PC, check its checksum and install it.

use std::io::Write;
use std::path::PathBuf;

use axum::routing::get;
use axum::Router;
use forge_core::update::{asset_name, install, is_newer, program_names, Updater};
use sha2::{Digest, Sha256};

fn zip_bytes(files: &[(&str, &[u8])]) -> Vec<u8> {
    let mut buf = std::io::Cursor::new(Vec::new());
    {
        let mut z = zip::ZipWriter::new(&mut buf);
        for (name, data) in files {
            z.start_file(*name, zip::write::SimpleFileOptions::default())
                .unwrap();
            z.write_all(data).unwrap();
        }
        z.finish().unwrap();
    }
    buf.into_inner()
}

/// Serve a release whose SHA256SUMS lists `listed_hash` for the zip.
async fn fake_github(zip: Vec<u8>, listed_hash: String) -> String {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let name = asset_name();
    let release = serde_json::json!({
        "tag_name": "v9.9.9",
        "body": "Faster everything.",
        "html_url": format!("{base}/release"),
        "assets": [
            {"name": name, "browser_download_url": format!("{base}/dl/zip"), "size": zip.len()},
            {"name": "SHA256SUMS", "browser_download_url": format!("{base}/dl/sums"), "size": 100},
        ]
    });
    let sums = format!("{listed_hash}  {name}\n");
    let app = Router::new()
        .route(
            "/repos/someone/forge/releases/latest",
            get(move || async move { axum::Json(release) }),
        )
        .route("/dl/zip", get(move || async move { zip }))
        .route("/dl/sums", get(move || async move { sums }));
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    base
}

fn temp(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("forge-update-it-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

#[tokio::test]
async fn latest_release_is_downloaded_checked_and_installed() {
    let [forge, forged, _] = program_names();
    let zip = zip_bytes(&[(&forge, b"forge 9.9.9"), (&forged, b"forged 9.9.9")]);
    let hash: String = Sha256::digest(&zip)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    let api = fake_github(zip, hash).await;
    let up = Updater::with_api("someone/forge", &api).unwrap();

    let release = up.latest().await.unwrap();
    assert_eq!(release.version, "9.9.9");
    assert!(is_newer(
        &release.version,
        forge_core::update::CURRENT_VERSION
    ));

    let dir = temp("ok");
    std::fs::write(dir.join(&forge), b"old").unwrap();
    let path = up.download(&release, &dir.join("downloads")).await.unwrap();
    install(&path, &dir).unwrap();
    assert_eq!(std::fs::read(dir.join(&forge)).unwrap(), b"forge 9.9.9");
    assert_eq!(std::fs::read(dir.join(&forged)).unwrap(), b"forged 9.9.9");
}

#[tokio::test]
async fn a_download_that_does_not_match_its_checksum_is_refused() {
    let [forge, forged, _] = program_names();
    let zip = zip_bytes(&[(&forge, b"x"), (&forged, b"y")]);
    let api = fake_github(zip, "0".repeat(64)).await;
    let up = Updater::with_api("someone/forge", &api).unwrap();
    let release = up.latest().await.unwrap();
    let dir = temp("bad");
    let err = up.download(&release, &dir).await.unwrap_err();
    assert!(format!("{err:#}").contains("checksum"), "{err:#}");
    assert!(!dir.join(asset_name()).exists());
}
