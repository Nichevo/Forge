//! Pairing a phone or iPad by QR code: the address this PC is reachable at
//! through Tailscale, and a QR code of a link that carries the new token.
//!
//! The token goes after `#` in the link, so it stays on the device: browsers
//! never send that part of an address to a server.

use qrcode::{render::svg, EcLevel, QrCode};
use serde_json::{json, Value};
use std::time::Duration;

/// This PC's Tailscale name and whether `tailscale serve` shares Forge.
pub async fn tailscale() -> Value {
    let Some(status) = run(&["status", "--json"]).await else {
        return json!({"installed": false, "address": null, "serving": false});
    };
    let name = serde_json::from_str::<Value>(&status)
        .ok()
        .and_then(|v| v["Self"]["DNSName"].as_str().map(str::to_string))
        .map(|n| n.trim_end_matches('.').to_string())
        .filter(|n| !n.is_empty());
    let serving = run(&["serve", "status"])
        .await
        .is_some_and(|s| s.contains("7171"));
    json!({
        "installed": true,
        "address": name.map(|n| format!("https://{n}")),
        "serving": serving,
    })
}

/// Run the Tailscale command line, giving up after a few seconds.
async fn run(args: &[&str]) -> Option<String> {
    for exe in candidates() {
        let mut cmd = tokio::process::Command::new(exe);
        cmd.args(args).kill_on_drop(true);
        #[cfg(windows)]
        {
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            cmd.creation_flags(CREATE_NO_WINDOW);
        }
        let out = match tokio::time::timeout(Duration::from_secs(5), cmd.output()).await {
            Ok(Ok(out)) => out,
            _ => continue,
        };
        if out.status.success() {
            return Some(String::from_utf8_lossy(&out.stdout).into_owned());
        }
    }
    None
}

fn candidates() -> Vec<&'static str> {
    let mut c = vec!["tailscale"];
    if cfg!(windows) {
        c.push(r"C:\Program Files\Tailscale\tailscale.exe");
    }
    c
}

/// The link a new device opens: the address with the token after `#`.
pub fn link(address: &str, token: &str) -> String {
    let base = address.trim().trim_end_matches('/');
    let base = if base.contains("://") {
        base.to_string()
    } else {
        format!("https://{base}")
    };
    format!("{base}/#token={token}")
}

/// A QR code of `text` as an SVG picture, dark on white so cameras read it
/// in either theme.
pub fn qr_svg(text: &str) -> anyhow::Result<String> {
    let code = QrCode::with_error_correction_level(text.as_bytes(), EcLevel::M)
        .map_err(|e| anyhow::anyhow!("couldn't make the QR code: {e:?}"))?;
    Ok(code
        .render::<svg::Color>()
        .min_dimensions(220, 220)
        .dark_color(svg::Color("#000000"))
        .light_color(svg::Color("#ffffff"))
        .build())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn links_carry_the_token_after_the_hash() {
        assert_eq!(
            link("forge-pc.tail1234.ts.net/", "forge_abc"),
            "https://forge-pc.tail1234.ts.net/#token=forge_abc"
        );
        assert_eq!(
            link("http://100.64.0.1:7171", "forge_abc"),
            "http://100.64.0.1:7171/#token=forge_abc"
        );
        let svg = qr_svg(&link("forge-pc.ts.net", "forge_abc")).unwrap();
        assert!(svg.starts_with("<?xml") || svg.contains("<svg"));
    }
}
