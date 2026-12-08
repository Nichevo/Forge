//! Searching the docs library by meaning, and re-ranking what is found.
//!
//! Word search (`docs.rs`, SQLite FTS5) misses a passage that says the same
//! thing in other words: "list the files in a folder" against a section on
//! `os.scandir`. So each pack's sections also get a vector from a local
//! embedding model (such as `nomic-embed-text` or `embeddinggemma` in
//! Ollama), kept beside its word index in `vectors.db`. A search then
//! takes the best of both (reciprocal rank fusion), and, when you pick a
//! re-rank model, asks it to score each passage for the question and drops
//! the weak ones before the task reads them.
//!
//! Vectors are made in the background after a pack is built, a batch at a
//! time; until a pack's are complete it is searched by words alone.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use anyhow::{anyhow, Result};
use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::backend::{Backend, BackendConfig, ForgeConfig};
use crate::docs::{Hit, Library, PackState};
use crate::store::Store;

const KEY: &str = "docs_meaning";
/// Sections embedded per request.
const BATCH: usize = 32;
/// Characters of a section given to the embedding model.
const EMBED_CHARS: usize = 2_000;
/// Candidates each way before they are merged.
const CANDIDATES: usize = 20;
/// Passages the re-rank model scores at most.
const RERANK_AT_MOST: usize = 10;
/// A re-ranked passage scoring under this (0-10) is dropped.
pub const RERANK_FLOOR: f64 = 3.0;

/// How the docs library searches, from Library › Docs.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    /// Search by meaning as well as by words, once a pack has vectors.
    pub meaning: bool,
    /// The embedding model; empty picks the first one installed.
    pub embed_model: String,
    /// The model that scores passages for the question; empty for none.
    pub rerank_model: String,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            meaning: true,
            embed_model: String::new(),
            rerank_model: String::new(),
        }
    }
}

pub fn load(store: &Store) -> Result<Settings> {
    Ok(store
        .get_setting(KEY)?
        .and_then(|v| serde_json::from_value(v).ok())
        .unwrap_or_default())
}

pub fn save(store: &Store, s: &Settings) -> Result<()> {
    store.set_setting(KEY, &serde_json::to_value(s)?)
}

/// Whether a model's name says it makes embeddings.
pub fn is_embedding_model(name: &str) -> bool {
    let n = name.to_ascii_lowercase();
    n.contains("embed") || n.starts_with("bge") || n.starts_with("all-minilm")
}

/// The local backend embeddings and re-ranking use: the default backend
/// when it is on this PC, else the first one that is.
pub fn local_backend(cfg: &ForgeConfig) -> Option<BackendConfig> {
    let local = |b: &&BackendConfig| b.is_local() && !b.cloud;
    cfg.default_backend
        .as_deref()
        .and_then(|n| cfg.backends.iter().find(|b| b.name == n))
        .filter(local)
        .or_else(|| cfg.backends.iter().find(local))
        .cloned()
}

/// The models a search uses, connected.
#[derive(Clone)]
pub struct Meaning {
    pub backend: Arc<Backend>,
    pub embed_model: String,
    pub rerank_model: Option<String>,
}

impl std::fmt::Debug for Meaning {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Meaning")
            .field("embed_model", &self.embed_model)
            .field("rerank_model", &self.rerank_model)
            .finish()
    }
}

impl Meaning {
    /// From the settings, with the embedding model picked when left to
    /// Forge. None when it is off or no embedding model is installed.
    pub async fn connect(
        settings: &Settings,
        cfg: &ForgeConfig,
        secrets: Option<&crate::secrets::Secrets>,
    ) -> Option<Self> {
        let rerank = Some(settings.rerank_model.trim().to_string()).filter(|m| !m.is_empty());
        if !settings.meaning && rerank.is_none() {
            return None;
        }
        let bc = local_backend(cfg)?;
        let backend = Backend::connect_with(&bc, secrets).ok()?;
        let embed_model = if !settings.meaning {
            String::new()
        } else if settings.embed_model.trim().is_empty() {
            backend
                .list_models()
                .await
                .ok()?
                .into_iter()
                .map(|m| m.name)
                .find(|n| is_embedding_model(n))
                .unwrap_or_default()
        } else {
            settings.embed_model.trim().to_string()
        };
        if embed_model.is_empty() && rerank.is_none() {
            return None;
        }
        Some(Self {
            backend: Arc::new(backend),
            embed_model,
            rerank_model: rerank,
        })
    }
}

fn vectors_path(lib: &Library, slug: &str) -> PathBuf {
    lib.pack_path(slug).join("vectors.db")
}

/// The word index's size and change time, so vectors made from an older
/// index are known to be stale.
fn index_stamp(index: &Path) -> String {
    std::fs::metadata(index)
        .map(|m| {
            let t = m
                .modified()
                .ok()
                .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                .map(|d| d.as_secs())
                .unwrap_or(0);
            format!("{}-{t}", m.len())
        })
        .unwrap_or_default()
}

fn open_vectors(path: &Path) -> Result<Connection> {
    let db = Connection::open(path)?;
    db.execute_batch(
        "CREATE TABLE IF NOT EXISTS meta (key TEXT PRIMARY KEY, value TEXT NOT NULL);
         CREATE TABLE IF NOT EXISTS vec (id INTEGER PRIMARY KEY, v BLOB NOT NULL);",
    )?;
    Ok(db)
}

fn meta(db: &Connection, key: &str) -> Option<String> {
    db.query_row("SELECT value FROM meta WHERE key = ?1", [key], |r| r.get(0))
        .optional()
        .ok()
        .flatten()
}

/// Whether a pack's vectors are complete for this model and its index.
pub fn ready(lib: &Library, slug: &str, model: &str) -> bool {
    let path = vectors_path(lib, slug);
    if model.is_empty() || !path.exists() {
        return false;
    }
    let Ok(db) = open_vectors(&path) else {
        return false;
    };
    meta(&db, "model").as_deref() == Some(model)
        && meta(&db, "stamp") == Some(index_stamp(&lib.index_file(slug)))
        && meta(&db, "complete").as_deref() == Some("yes")
}

fn normalise(mut v: Vec<f32>) -> Vec<f32> {
    let n = v.iter().map(|x| x * x).sum::<f32>().sqrt();
    if n > 0.0 {
        for x in v.iter_mut() {
            *x /= n;
        }
    }
    v
}

fn to_blob(v: &[f32]) -> Vec<u8> {
    v.iter().flat_map(|x| x.to_le_bytes()).collect()
}

fn from_blob(b: &[u8]) -> Vec<f32> {
    let (words, _) = b.as_chunks::<4>();
    words.iter().map(|c| f32::from_le_bytes(*c)).collect()
}

/// Make the vectors a pack is missing, a batch at a time, picking up where
/// an earlier pass stopped. Returns how many sections were embedded.
/// `pause` is asked between batches; when it says so, the pass stops and
/// the next one carries on.
pub async fn embed_pack(
    lib: &Library,
    slug: &str,
    m: &Meaning,
    pause: &(dyn Fn() -> bool + Sync),
) -> Result<usize> {
    if m.embed_model.is_empty() {
        return Ok(0);
    }
    let index = lib.index_file(slug);
    if !index.exists() {
        return Ok(0);
    }
    let stamp = index_stamp(&index);
    let vpath = vectors_path(lib, slug);
    let (todo, model) = {
        let db = open_vectors(&vpath)?;
        // Another model or a rebuilt index: start again.
        if meta(&db, "model").as_deref() != Some(m.embed_model.as_str())
            || meta(&db, "stamp") != Some(stamp.clone())
        {
            db.execute_batch("DELETE FROM vec; DELETE FROM meta;")?;
            db.execute(
                "INSERT INTO meta (key, value) VALUES ('model', ?1), ('stamp', ?2)",
                params![m.embed_model, stamp],
            )?;
        } else if meta(&db, "complete").as_deref() == Some("yes") {
            return Ok(0);
        }
        let have: std::collections::HashSet<i64> = db
            .prepare("SELECT id FROM vec")?
            .query_map([], |r| r.get(0))?
            .filter_map(|r| r.ok())
            .collect();
        let words = Connection::open(&index)?;
        let mut stmt = words.prepare("SELECT rowid, title, heading, body FROM sections")?;
        let all: Vec<(i64, String)> = stmt
            .query_map([], |r| {
                let (id, t, h, b): (i64, String, String, String) =
                    (r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?);
                Ok((
                    id,
                    format!("{t} › {h}\n{b}")
                        .chars()
                        .take(EMBED_CHARS)
                        .collect(),
                ))
            })?
            .filter_map(|r| r.ok())
            .filter(|(id, _)| !have.contains(id))
            .collect();
        (all, m.embed_model.clone())
    };
    let mut done = 0;
    for batch in todo.chunks(BATCH) {
        if pause() {
            return Ok(done);
        }
        let texts: Vec<String> = batch.iter().map(|(_, t)| t.clone()).collect();
        let vecs = m.backend.embed(&model, &texts).await?;
        if vecs.len() != batch.len() {
            return Err(anyhow!(
                "{model} gave {} vectors for {} sections",
                vecs.len(),
                batch.len()
            ));
        }
        let mut db = open_vectors(&vpath)?;
        let tx = db.transaction()?;
        for ((id, _), v) in batch.iter().zip(vecs) {
            tx.execute(
                "INSERT OR REPLACE INTO vec (id, v) VALUES (?1, ?2)",
                params![id, to_blob(&normalise(v))],
            )?;
        }
        tx.commit()?;
        done += batch.len();
    }
    let db = open_vectors(&vpath)?;
    db.execute(
        "INSERT OR REPLACE INTO meta (key, value) VALUES ('complete', 'yes')",
        [],
    )?;
    Ok(done)
}

/// Embed every ready pack that is missing vectors. For the daemon's loop.
pub async fn embed_all(
    lib: &Library,
    m: &Meaning,
    pause: &(dyn Fn() -> bool + Sync),
) -> Result<Vec<(String, usize)>> {
    let mut out = Vec::new();
    for p in lib.list()? {
        if p.state != PackState::Ready {
            continue;
        }
        if pause() {
            break;
        }
        let n = embed_pack(lib, &p.slug, m, pause).await?;
        if n > 0 {
            out.push((p.slug, n));
        }
    }
    Ok(out)
}

/// The sections closest in meaning to `query_vec`: (id, similarity).
fn nearest(lib: &Library, slug: &str, query_vec: &[f32], limit: usize) -> Result<Vec<(i64, f32)>> {
    let db = open_vectors(&vectors_path(lib, slug))?;
    let mut stmt = db.prepare("SELECT id, v FROM vec")?;
    let mut scored: Vec<(i64, f32)> = stmt
        .query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, Vec<u8>>(1)?)))?
        .filter_map(|r| r.ok())
        .map(|(id, b)| {
            let v = from_blob(&b);
            (id, v.iter().zip(query_vec).map(|(a, b)| a * b).sum())
        })
        .collect();
    scored.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap_or(std::cmp::Ordering::Equal));
    scored.truncate(limit);
    Ok(scored)
}

/// References best first, and the sections read in full by reference.
type Closest = (Vec<String>, Vec<(String, Hit)>);

/// The sections of `packs` closest in meaning to `qv`, best first, as
/// references, with the ones not in `known` read in full.
fn closest_sections(
    lib: &Library,
    packs: &[String],
    qv: &[f32],
    known: &std::collections::HashSet<String>,
) -> Result<Closest> {
    let mut near: Vec<(String, i64, f32)> = Vec::new();
    for slug in packs {
        for (id, sim) in nearest(lib, slug, qv, CANDIDATES)? {
            near.push((slug.clone(), id, sim));
        }
    }
    near.sort_by(|a, b| b.2.partial_cmp(&a.2).unwrap_or(std::cmp::Ordering::Equal));
    near.truncate(CANDIDATES);
    let mut list = Vec::new();
    let mut found = Vec::new();
    for (slug, id, _) in near {
        let key = format!("{slug}#{id}");
        if !known.contains(&key) {
            if let Some(h) = lib.read_section(&key, 0)?.into_iter().next() {
                found.push((key.clone(), h));
            }
        }
        list.push(key);
    }
    Ok((list, found))
}

/// Merge ranked lists: each item scores 1/(60 + its place) in each list.
pub fn fuse(lists: &[Vec<String>]) -> Vec<String> {
    let mut score: HashMap<&str, f64> = HashMap::new();
    let mut first: Vec<&str> = Vec::new();
    for l in lists {
        for (i, k) in l.iter().enumerate() {
            let e = score.entry(k.as_str()).or_insert_with(|| {
                first.push(k.as_str());
                0.0
            });
            *e += 1.0 / (60.0 + i as f64 + 1.0);
        }
    }
    let mut out: Vec<&str> = first;
    out.sort_by(|a, b| {
        score[b]
            .partial_cmp(&score[a])
            .unwrap_or(std::cmp::Ordering::Equal)
    });
    out.into_iter().map(str::to_string).collect()
}

/// How a search found its passages, for the task's log and the Docs page.
#[derive(Debug, Clone, Default, Serialize)]
pub struct HowFound {
    pub by_meaning: Vec<String>,
    pub reranked: bool,
    pub dropped: usize,
}

/// Search packs by words and, where ready, by meaning; then re-rank.
pub async fn search(
    lib: &Library,
    slugs: &[String],
    query: &str,
    limit: usize,
    m: Option<&Meaning>,
) -> Result<(Vec<Hit>, HowFound)> {
    let (l, s, q) = (lib.clone(), slugs.to_vec(), query.to_string());
    let words = tokio::task::spawn_blocking(move || l.search(&s, &q, CANDIDATES))
        .await
        .map_err(|e| anyhow!("search stopped: {e}"))??;
    let mut how = HowFound::default();
    let Some(m) = m else {
        return Ok((words.into_iter().take(limit).collect(), how));
    };
    let mut by_key: HashMap<String, Hit> = HashMap::new();
    let mut lists: Vec<Vec<String>> = vec![words.iter().map(Hit::reference).collect()];
    for h in words {
        by_key.insert(h.reference(), h);
    }
    let with_vectors: Vec<String> = slugs
        .iter()
        .filter(|s| ready(lib, s, &m.embed_model))
        .cloned()
        .collect();
    if !with_vectors.is_empty() {
        if let Some(qv) = m
            .backend
            .embed(&m.embed_model, &[query.to_string()])
            .await
            .ok()
            .and_then(|mut v| v.pop())
        {
            // Reading every stored vector of a big pack takes a while:
            // off the async threads, like the word search.
            let qv = normalise(qv);
            let (l, packs) = (lib.clone(), with_vectors.clone());
            let known: std::collections::HashSet<String> = by_key.keys().cloned().collect();
            let (list, found) =
                tokio::task::spawn_blocking(move || closest_sections(&l, &packs, &qv, &known))
                    .await
                    .map_err(|e| anyhow!("search stopped: {e}"))??;
            by_key.extend(found);
            how.by_meaning = with_vectors;
            lists.push(list);
        }
    }
    let mut hits: Vec<Hit> = fuse(&lists)
        .into_iter()
        .filter_map(|k| by_key.remove(&k))
        .collect();
    if let Some(model) = m.rerank_model.as_deref() {
        if hits.len() > 1 {
            if let Ok(scores) = rerank(&m.backend, model, query, &hits).await {
                let mut scored: Vec<(f64, Hit)> = hits
                    .into_iter()
                    .enumerate()
                    .map(|(i, h)| (scores.get(i).copied().unwrap_or(0.0), h))
                    .collect();
                // The scored ones by score; the rest after, as they were.
                scored.sort_by(|a, b| b.0.partial_cmp(&a.0).unwrap_or(std::cmp::Ordering::Equal));
                let before = scored.len().min(RERANK_AT_MOST);
                let mut kept: Vec<Hit> = Vec::new();
                for (i, (s, h)) in scored.into_iter().enumerate() {
                    if i < before && s < RERANK_FLOOR && !kept.is_empty() {
                        how.dropped += 1;
                        continue;
                    }
                    kept.push(h);
                }
                hits = kept;
                how.reranked = true;
            }
        }
    }
    hits.truncate(limit);
    Ok((hits, how))
}

/// Ask a model to score each passage 0-10 for the question, in one call.
async fn rerank(backend: &Backend, model: &str, query: &str, hits: &[Hit]) -> Result<Vec<f64>> {
    let n = hits.len().min(RERANK_AT_MOST);
    let mut prompt = format!(
        "Question: {query}\n\nScore how well each passage below helps answer the question, from 0 \
         (unrelated) to 10 (answers it directly). Judge only what the passage says.\n\n"
    );
    for (i, h) in hits.iter().take(n).enumerate() {
        prompt.push_str(&format!(
            "Passage {}: {}\n{}\n\n",
            i + 1,
            h.place(),
            crate::tools::truncate_middle(h.text.trim(), 1_200)
        ));
    }
    prompt.push_str(&format!(
        "Reply with only JSON: {{\"scores\": [s1, s2, ...]}}, {n} numbers in passage order."
    ));
    let schema = json!({
        "type": "object",
        "properties": {"scores": {"type": "array", "items": {"type": "number"}}},
        "required": ["scores"]
    });
    let opts = crate::chat::ChatOptions {
        temperature: Some(0.0),
        ..Default::default()
    };
    let reply = backend
        .chat_json(
            model,
            &[crate::chat::ChatMessage::user(prompt)],
            &opts,
            schema,
        )
        .await?;
    let v = crate::noticed::json_in(&crate::runner::visible(&reply.content))?;
    let scores: Vec<f64> = v["scores"]
        .as_array()
        .ok_or_else(|| anyhow!("{model} did not reply with scores"))?
        .iter()
        .map(|x| x.as_f64().unwrap_or(0.0).clamp(0.0, 10.0))
        .collect();
    if scores.len() != n {
        return Err(anyhow!("{model} scored {} of {n} passages", scores.len()));
    }
    Ok(scores)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fusion_rewards_agreement() {
        let words = vec!["a#1".to_string(), "a#2".into(), "a#3".into()];
        let meaning = vec!["a#9".to_string(), "a#3".into(), "a#1".into()];
        let f = fuse(&[words, meaning]);
        assert_eq!(f[0], "a#1", "in both lists, high in each");
        assert_eq!(f[1], "a#3");
        assert_eq!(f.len(), 4);
    }

    #[test]
    fn embedding_models_are_known_by_name() {
        assert!(is_embedding_model("nomic-embed-text:latest"));
        assert!(is_embedding_model("embeddinggemma"));
        assert!(is_embedding_model("bge-m3"));
        assert!(!is_embedding_model("qwen3:32b"));
    }

    #[test]
    fn vectors_round_trip_normalised() {
        let v = normalise(vec![3.0, 4.0]);
        let back = from_blob(&to_blob(&v));
        assert!((back[0] - 0.6).abs() < 1e-6 && (back[1] - 0.8).abs() < 1e-6);
    }
}
