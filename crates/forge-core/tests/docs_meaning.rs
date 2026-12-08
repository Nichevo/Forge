//! Searching the docs library by meaning and re-ranking, against a fake
//! Ollama: words alone miss a section that says the same in other words.

use std::sync::Arc;

use axum::routing::post;
use axum::{Json, Router};
use forge_core::backend::{BackendConfig, BackendKind};
use forge_core::docs::{Library, Source};
use forge_core::docs_meaning::{self, Meaning};
use forge_core::Backend;
use serde_json::{json, Value};

/// A made-up embedding: one number for each idea, so "list a folder's
/// files" lands near the section on scandir whatever the words.
fn vector(text: &str) -> Vec<f32> {
    let t = text.to_lowercase();
    let has = |ws: &[&str]| ws.iter().any(|w| t.contains(w)) as i32 as f32;
    vec![
        has(&["folder", "directory", "scandir", "files in"]),
        has(&["csv", "rows", "spreadsheet"]),
        has(&["json", "dump"]),
        0.1,
    ]
}

async fn embed(Json(b): Json<Value>) -> Json<Value> {
    let input: Vec<String> = b["input"]
        .as_array()
        .unwrap()
        .iter()
        .map(|x| x.as_str().unwrap_or("").to_string())
        .collect();
    Json(json!({"embeddings": input.iter().map(|t| vector(t)).collect::<Vec<_>>()}))
}

/// The re-rank model: the passage about scandir scores 9, the rest 1.
async fn chat(Json(b): Json<Value>) -> String {
    let prompt = b["messages"][0]["content"]
        .as_str()
        .unwrap_or("")
        .to_string();
    let scores: Vec<f64> = prompt
        .split("\nPassage ")
        .skip(1)
        .map(|p| if p.contains("scandir") { 9.0 } else { 1.0 })
        .collect();
    let content = json!({"scores": scores}).to_string();
    format!(
        "{}\n",
        json!({"model": "rr", "message": {"role": "assistant", "content": content}, "done": true,
               "prompt_eval_count": 5, "eval_count": 5})
    )
}

async fn fake_ollama() -> String {
    let app = Router::new()
        .route("/api/embed", post(embed))
        .route("/api/chat", post(chat));
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = l.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(l, app).await.unwrap() });
    format!("http://{addr}")
}

fn backend(url: &str) -> Backend {
    let cfg: BackendConfig = serde_json::from_value(json!({
        "name": "local", "kind": "ollama", "url": url
    }))
    .unwrap();
    assert_eq!(cfg.kind, BackendKind::Ollama);
    Backend::connect(&cfg).unwrap()
}

#[tokio::test]
async fn meaning_finds_what_words_miss_and_rerank_drops_the_weak() {
    let dir = tempfile_dir();
    let src = dir.join("guide");
    std::fs::create_dir_all(&src).unwrap();
    std::fs::write(
        src.join("os.md"),
        "# os\n\n## scandir\nos.scandir(path) yields an entry for each item at that path.\n\n\
         ## environ\nos.environ maps environment variables.\n",
    )
    .unwrap();
    std::fs::write(
        src.join("csv.md"),
        "# csv\n\n## Reading\ncsv.DictReader reads each row as a dict.\n",
    )
    .unwrap();
    let lib = Library::new(&dir.join("data"));
    let p = lib
        .create("Guide", "", vec![Source::guess(&src.display().to_string())])
        .unwrap();
    lib.start_build(&p.slug).unwrap();
    lib.build(&p.slug, &reqwest::Client::new()).await.unwrap();
    let slugs = vec![p.slug.clone()];
    let query = "list the files in a folder";

    // Words alone: nothing shares a word with the question but "the"/"a".
    let (words, how) = docs_meaning::search(&lib, &slugs, query, 5, None)
        .await
        .unwrap();
    assert!(
        !words.iter().any(|h| h.text.contains("scandir")),
        "{words:?}"
    );
    assert!(how.by_meaning.is_empty());

    let url = fake_ollama().await;
    let m = Meaning {
        backend: Arc::new(backend(&url)),
        embed_model: "nomic-embed-text".into(),
        rerank_model: None,
    };
    assert!(!docs_meaning::ready(&lib, &p.slug, &m.embed_model));
    let n = docs_meaning::embed_pack(&lib, &p.slug, &m, &|| false)
        .await
        .unwrap();
    assert!(n >= 3, "{n} sections embedded");
    assert!(docs_meaning::ready(&lib, &p.slug, &m.embed_model));
    assert_eq!(
        docs_meaning::embed_pack(&lib, &p.slug, &m, &|| false)
            .await
            .unwrap(),
        0,
        "nothing left to do"
    );
    let (hits, how) = docs_meaning::search(&lib, &slugs, query, 5, Some(&m))
        .await
        .unwrap();
    assert_eq!(how.by_meaning, slugs);
    assert!(hits[0].text.contains("scandir"), "{hits:?}");

    // With a re-rank model, the weak passages are left out.
    let m = Meaning {
        rerank_model: Some("rr".into()),
        ..m
    };
    let (hits, how) = docs_meaning::search(&lib, &slugs, query, 5, Some(&m))
        .await
        .unwrap();
    assert!(how.reranked);
    assert!(how.dropped >= 1, "{how:?}");
    assert_eq!(hits.len(), 1);
    assert!(hits[0].text.contains("scandir"));
}

#[tokio::test]
async fn a_paused_pass_stops_and_the_next_carries_on() {
    let dir = tempfile_dir();
    let src = dir.join("guide");
    std::fs::create_dir_all(&src).unwrap();
    std::fs::write(src.join("a.md"), "# a\n\n## one\nfolder files\n").unwrap();
    let lib = Library::new(&dir.join("data"));
    let p = lib
        .create("Guide", "", vec![Source::guess(&src.display().to_string())])
        .unwrap();
    lib.start_build(&p.slug).unwrap();
    lib.build(&p.slug, &reqwest::Client::new()).await.unwrap();
    let url = fake_ollama().await;
    let m = Meaning {
        backend: Arc::new(backend(&url)),
        embed_model: "nomic-embed-text".into(),
        rerank_model: None,
    };
    assert_eq!(
        docs_meaning::embed_pack(&lib, &p.slug, &m, &|| true)
            .await
            .unwrap(),
        0
    );
    assert!(!docs_meaning::ready(&lib, &p.slug, &m.embed_model));
    assert!(
        docs_meaning::embed_pack(&lib, &p.slug, &m, &|| false)
            .await
            .unwrap()
            > 0
    );
    assert!(docs_meaning::ready(&lib, &p.slug, &m.embed_model));
}

/// A fresh folder for each test. The counter keeps tests that run at once
/// apart: Windows' clock can give two of them the same time.
fn tempfile_dir() -> std::path::PathBuf {
    static NEXT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    let d = std::env::temp_dir().join(format!(
        "forge-docs-meaning-{}-{}-{}",
        std::process::id(),
        NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir_all(&d).unwrap();
    d
}

/// A PDF with one line of text a page.
fn pdf(pages: &[&str]) -> Vec<u8> {
    use lopdf::content::{Content, Operation};
    use lopdf::{dictionary, Document, Object, Stream};
    let mut doc = Document::with_version("1.5");
    let pages_id = doc.new_object_id();
    let font = doc
        .add_object(dictionary! {"Type" => "Font", "Subtype" => "Type1", "BaseFont" => "Courier"});
    let resources = doc.add_object(dictionary! {"Font" => dictionary! {"F1" => font}});
    let mut kids: Vec<Object> = Vec::new();
    for text in pages {
        let content = Content {
            operations: vec![
                Operation::new("BT", vec![]),
                Operation::new("Tf", vec!["F1".into(), 12.into()]),
                Operation::new("Td", vec![50.into(), 700.into()]),
                Operation::new("Tj", vec![Object::string_literal(*text)]),
                Operation::new("ET", vec![]),
            ],
        };
        let c = doc.add_object(Stream::new(dictionary! {}, content.encode().unwrap()));
        let page =
            doc.add_object(dictionary! {"Type" => "Page", "Parent" => pages_id, "Contents" => c});
        kids.push(page.into());
    }
    let n = kids.len() as i64;
    doc.objects.insert(
        pages_id,
        Object::Dictionary(dictionary! {
            "Type" => "Pages", "Kids" => kids, "Count" => n, "Resources" => resources,
            "MediaBox" => vec![0.into(), 0.into(), 595.into(), 842.into()],
        }),
    );
    let catalog = doc.add_object(dictionary! {"Type" => "Catalog", "Pages" => pages_id});
    doc.trailer.set("Root", catalog);
    let mut out = Vec::new();
    doc.save_to(&mut out).unwrap();
    out
}

#[tokio::test]
async fn a_pdf_section_knows_its_page() {
    let dir = tempfile_dir();
    let src = dir.join("guide");
    std::fs::create_dir_all(&src).unwrap();
    std::fs::write(
        src.join("manual.pdf"),
        pdf(&[
            "Welcome to the manual for the pump, which has many parts and a long warranty for owners.",
            "Cleaning the filter: unscrew the cap, rinse the mesh under warm water and dry it well.",
        ]),
    )
    .unwrap();
    let lib = Library::new(&dir.join("data"));
    let p = lib
        .create(
            "Manual",
            "",
            vec![Source::guess(&src.display().to_string())],
        )
        .unwrap();
    lib.start_build(&p.slug).unwrap();
    let built = lib.build(&p.slug, &reqwest::Client::new()).await.unwrap();
    assert_eq!(built.documents, 2, "{built:?}");
    let hits = lib
        .search(std::slice::from_ref(&p.slug), "rinse the filter mesh", 3)
        .unwrap();
    assert_eq!(hits[0].page(), Some(2), "{hits:?}");
    assert!(
        hits[0].where_from().ends_with("manual.pdf, page 2"),
        "{}",
        hits[0].where_from()
    );
}
