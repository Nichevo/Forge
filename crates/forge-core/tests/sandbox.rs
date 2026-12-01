//! Python in a real Docker container. Skipped where Docker is not running
//! (and on Windows, whose CI runner has no Linux containers).

#![cfg(unix)]

use std::time::Duration;

use forge_core::sandbox::{self, SandboxConfig};

#[tokio::test]
async fn code_runs_locked_down_and_containers_are_tidied() {
    let cfg = SandboxConfig {
        timeout_seconds: 5,
        ..Default::default()
    };
    if !sandbox::status(&cfg.docker).await.running {
        eprintln!("Docker is not running; skipping");
        return;
    }
    let dir = std::env::temp_dir().join(format!("forge-sandbox-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let task = 900_000 + (std::process::id() as i64 % 10_000);
    let p = sandbox::plan(&cfg, &[], &dir, task, Some("own"), None, None, false)
        .unwrap()
        .unwrap();

    let r = sandbox::run_python(
        &p,
        "print(sum(range(10)))\nopen('out.txt', 'w').write('hello')\n",
    )
    .await
    .unwrap();
    assert_eq!(r.stdout.trim(), "45", "{r:?}");
    assert_eq!(r.exit_code, Some(0));
    assert_eq!(
        std::fs::read_to_string(p.host_dir.join("out.txt")).unwrap(),
        "hello",
        "files written in /work land in the task's folder"
    );

    let r = sandbox::run_python(
        &p,
        "import socket\ntry:\n    socket.create_connection(('1.1.1.1', 53), timeout=3)\n    print('online')\nexcept OSError as e:\n    print('offline')\n",
    )
    .await
    .unwrap();
    assert_eq!(r.stdout.trim(), "offline", "{r:?}");

    let r = sandbox::run_python(&p, "open('/etc/x', 'w')")
        .await
        .unwrap();
    assert_ne!(r.exit_code, Some(0), "the system is read-only");

    let started = std::time::Instant::now();
    let r = sandbox::run_python(&p, "import time\ntime.sleep(60)")
        .await
        .unwrap();
    assert!(r.timed_out, "{r:?}");
    assert!(started.elapsed() < Duration::from_secs(30));

    let list = sandbox::containers(&cfg.docker, &dir).await.unwrap();
    assert!(list
        .iter()
        .any(|c| c.name == p.container && c.task_id == Some(task)));
    let done = sandbox::tidy(&cfg, &dir, &[], &[]).await.unwrap();
    assert!(done.iter().any(|d| d.contains(&p.container)), "{done:?}");
    let list = sandbox::containers(&cfg.docker, &dir).await.unwrap();
    assert!(!list.iter().any(|c| c.name == p.container));
    let _ = std::fs::remove_dir_all(&dir);
}
