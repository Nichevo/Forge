//! Step history for the code view: records, diffs, who wrote each line,
//! undoing, and comparing two attempts. Needs git, like the rest of Forge.

use std::path::{Path, PathBuf};

use forge_core::history::{self, History, Kind, Meta};

fn temp(name: &str) -> PathBuf {
    let p = std::env::temp_dir().join(format!("forge-hist-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&p);
    std::fs::create_dir_all(&p).unwrap();
    p
}

fn meta(task: i64, model: &str, title: &str) -> Meta {
    Meta {
        task_id: Some(task),
        run_id: Some(task * 10),
        title: title.into(),
        model: Some(model.into()),
        role: Some("coder".into()),
        ..Meta::default()
    }
}

fn write(dir: &Path, rel: &str, text: &str) {
    let p = dir.join(rel);
    std::fs::create_dir_all(p.parent().unwrap()).unwrap();
    std::fs::write(p, text).unwrap();
}

#[tokio::test]
async fn steps_diffs_blame_and_undo_in_a_folder_without_git() {
    let data = temp("data");
    let folder = temp("plain");
    write(&folder, "app.py", "a = 1\nb = 2\n");
    write(&folder, "node_modules/x.js", "ignored");
    write(&folder, ".forgeignore", "secret.txt\n");
    write(&folder, "secret.txt", "hush");

    assert!(history::before_run(&data, &folder, &meta(1, "m1", "Plan"))
        .await
        .is_none());
    // Step 1 adds a line and a file.
    write(&folder, "app.py", "a = 1\nb = 2\nc = 3\n");
    write(&folder, "util.py", "def f():\n    return 1\n");
    assert!(
        history::after_run(&data, &folder, &meta(1, "small-model", "Step one"))
            .await
            .is_none()
    );
    // Nothing changed: no new record.
    assert!(history::before_run(&data, &folder, &meta(2, "m2", "Two"))
        .await
        .is_none());
    // Step 2 changes a line.
    write(&folder, "app.py", "a = 10\nb = 2\nc = 3\n");
    assert!(
        history::after_run(&data, &folder, &meta(2, "big-model", "Step two"))
            .await
            .is_none()
    );

    let h = History::open(&data, &folder).unwrap();
    let steps = h.steps().await.unwrap();
    assert_eq!(steps.len(), 3, "{steps:?}");
    assert_eq!(steps[0].kind, Kind::Start);
    assert_eq!(steps[1].meta.model.as_deref(), Some("small-model"));
    assert_eq!(steps[1].files, 2);
    assert_eq!(steps[2].meta.task_id, Some(2));

    // Ignored files are never recorded.
    let start = h.start().await.unwrap();
    let all = h.files(&start, &h.now().await.unwrap()).await.unwrap();
    let names: Vec<_> = all.iter().map(|f| f.path.as_str()).collect();
    assert_eq!(names, vec!["app.py", "util.py"]);
    assert_eq!(all[1].status, "added");
    assert!(h.show(&start, "secret.txt").await.unwrap().is_none());

    // Who wrote each line.
    let blame = h.blame("app.py").await.unwrap();
    let by_line = |n: usize| blame.iter().find(|b| b.line == n).unwrap().sha.clone();
    assert_eq!(by_line(1).as_deref(), Some(steps[2].sha.as_str()));
    assert_eq!(by_line(2).as_deref(), Some(steps[0].sha.as_str()));
    assert_eq!(by_line(3).as_deref(), Some(steps[1].sha.as_str()));

    // Work not recorded yet shows as such.
    write(&folder, "app.py", "a = 10\nb = 2\nc = 3\nd = 4\n");
    let blame = h.blame("app.py").await.unwrap();
    assert_eq!(blame.iter().find(|b| b.line == 4).unwrap().sha, None);
    write(&folder, "app.py", "a = 10\nb = 2\nc = 3\n");

    // Undo step one only: c = 3 and util.py go, step two's a = 10 stays.
    let one = &steps[1];
    let patch = h
        .diff(one.parent.as_deref().unwrap(), &one.sha, None, true)
        .await
        .unwrap();
    h.unapply(&patch).await.unwrap();
    assert_eq!(
        std::fs::read_to_string(folder.join("app.py")).unwrap(),
        "a = 10\nb = 2\n"
    );
    assert!(!folder.join("util.py").exists());
    let rec = h
        .record(
            Kind::Revert,
            &Meta {
                title: "You undid step one".into(),
                ..Meta::default()
            },
        )
        .await
        .unwrap();
    assert!(rec.is_some());
    assert_eq!(h.steps().await.unwrap().last().unwrap().kind, Kind::Revert);

    // Undoing step two's hunk of app.py.
    let two = &steps[2];
    let d = h
        .diff(
            two.parent.as_deref().unwrap(),
            &two.sha,
            Some("app.py"),
            false,
        )
        .await
        .unwrap();
    h.unapply(&history::one_hunk(&d, 0).unwrap()).await.unwrap();
    assert_eq!(
        std::fs::read_to_string(folder.join("app.py")).unwrap(),
        "a = 1\nb = 2\n"
    );

    // A patch that no longer applies changes nothing and says why.
    let err = h.unapply(&d).await.unwrap_err().to_string();
    assert!(err.contains("no longer undoes cleanly"), "{err}");
    assert_eq!(
        std::fs::read_to_string(folder.join("app.py")).unwrap(),
        "a = 1\nb = 2\n"
    );

    let _ = std::fs::remove_dir_all(&data);
    let _ = std::fs::remove_dir_all(&folder);
}

#[tokio::test]
async fn a_git_worktree_keeps_its_own_history_untouched() {
    let data = temp("gdata");
    let repo = temp("repo");
    let git = |args: &[&str]| {
        let out = std::process::Command::new("git")
            .args(args)
            .current_dir(&repo)
            .env("GIT_AUTHOR_NAME", "t")
            .env("GIT_AUTHOR_EMAIL", "t@t")
            .env("GIT_COMMITTER_NAME", "t")
            .env("GIT_COMMITTER_EMAIL", "t@t")
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8_lossy(&out.stdout).trim().to_string()
    };
    git(&["init", "-q", "-b", "main"]);
    write(&repo, "lib.rs", "fn a() {}\n");
    write(&repo, ".gitignore", "build/\n");
    git(&["add", "-A"]);
    git(&["commit", "-q", "-m", "first"]);
    let head = git(&["rev-parse", "HEAD"]);

    assert!(history::before_run(&data, &repo, &meta(5, "m", "x"))
        .await
        .is_none());
    write(&repo, "lib.rs", "fn a() {}\nfn b() {}\n");
    write(&repo, "build/out.o", "junk");
    assert!(history::after_run(&data, &repo, &meta(5, "m", "Add b"))
        .await
        .is_none());

    // The repository itself is as it was: same HEAD, nothing staged, no
    // new refs.
    assert_eq!(git(&["rev-parse", "HEAD"]), head);
    assert_eq!(git(&["diff", "--cached", "--name-only"]), "");
    assert_eq!(
        git(&["for-each-ref", "--format=%(refname)"]),
        "refs/heads/main"
    );

    let h = History::open(&data, &repo).unwrap();
    let steps = h.steps().await.unwrap();
    assert_eq!(steps.len(), 2);
    let files = h.files(&steps[0].sha, &steps[1].sha).await.unwrap();
    assert_eq!(files.len(), 1, "{files:?}");
    assert_eq!(files[0].path, "lib.rs");
    assert!(h.show(&steps[1].sha, ".git/HEAD").await.unwrap().is_none());

    // Comparing with another attempt's copy.
    let d = history::diff_texts(Some(b"x\n"), Some(b"y\n"), "lib.rs")
        .await
        .unwrap();
    assert!(
        d.starts_with("diff --git a/lib.rs b/lib.rs\n--- a/lib.rs\n+++ b/lib.rs\n"),
        "{d}"
    );
    assert!(d.contains("-x\n+y\n"));
    assert_eq!(
        history::diff_texts(Some(b"x\n"), Some(b"x\n"), "a")
            .await
            .unwrap(),
        ""
    );

    let _ = std::fs::remove_dir_all(&data);
    let _ = std::fs::remove_dir_all(&repo);
}
