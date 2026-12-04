//! What Forge notices in folders you watch, in memory, and in what connections read.

use super::*;

/// Files piling up in folders you watch, such as Downloads.
pub fn from_folders(folders: &[String], now: DateTime<Utc>) -> (Vec<Candidate>, Checked) {
    let mut checked = Checked::new("folders");
    let mut out = Vec::new();
    for f in folders {
        let dir = PathBuf::from(f);
        let Ok(read) = std::fs::read_dir(&dir) else {
            checked.note = Some(format!("could not open {f}"));
            continue;
        };
        checked.looked_at.push(f.clone());
        let (mut all, mut new, mut bytes) = (0usize, 0usize, 0u64);
        let mut files: Vec<(String, u64, Option<DateTime<Utc>>)> = Vec::new();
        for e in read.flatten().take(5000) {
            let Ok(m) = e.metadata() else { continue };
            if !m.is_file() {
                continue;
            }
            all += 1;
            bytes += m.len();
            files.push((
                e.file_name().to_string_lossy().into_owned(),
                m.len(),
                m.modified().ok().map(DateTime::<Utc>::from),
            ));
            let recent = m
                .modified()
                .map(|t| now - DateTime::<Utc>::from(t) < Duration::days(7))
                .unwrap_or(false);
            if recent {
                new += 1;
            }
        }
        if all >= 40 || new >= 15 {
            let mut evidence = vec![Evidence::new(format!(
                "{all} files, {} in all; {new} arrived in the last 7 days",
                crate::resources::fmt_mb(bytes >> 20)
            ))];
            files.sort_by_key(|x| std::cmp::Reverse(x.1));
            evidence.extend(files.iter().take(5).map(|(name, size, at)| {
                let e = Evidence::new(format!(
                    "Big: {name} ({})",
                    crate::resources::fmt_mb(size >> 20)
                ));
                match at {
                    Some(t) => e.at(*t),
                    None => e,
                }
            }));
            out.push(Candidate {
                key: format!("folders:{}", f.to_lowercase()),
                source: "folders".into(),
                kind: "folder-pile".into(),
                title: format!("{f} has {all} files ({})", crate::resources::fmt_mb(bytes >> 20)),
                detail: format!("{new} arrived this week. A task can suggest where each belongs and point out duplicates and old installers; it moves nothing."),
                fix: format!(
                    "Look at the files in {f}. Suggest folders and clearer names, and list duplicates and old installers that are probably not needed, with their sizes. Do not move, rename or delete anything; I will choose."
                ),
                estimate: "About 5 min".into(),
                weight: 0.3,
                evidence,
                outcome: format!("Starts a task that looks through {f} and suggests folders and clearer names, and lists duplicates and old installers with their sizes. It moves, renames and deletes nothing; you choose."),
                ..Default::default()
            });
        }
    }
    checked.found = out.len();
    (out, checked)
}

/// Facts that may be out of date, and facts that clash.
pub fn from_memory(
    memory: &crate::memory::Memory,
    models: &[String],
) -> Result<(Vec<Candidate>, Checked)> {
    let mut checked = Checked::new("memory");
    let mut out = Vec::new();
    let all = memory.all()?.len();
    checked.looked_at.push(format!("{all} memory facts"));
    let stale = memory.stale(models)?;
    if stale.len() >= 2 {
        out.push(Candidate {
            key: "memory:stale".into(),
            source: "memory".into(),
            kind: "memory-stale".into(),
            title: format!("{} memory facts may be out of date", stale.len()),
            detail: stale
                .iter()
                .take(3)
                .map(|(f, why)| {
                    format!(
                        "\u{201c}{}\u{201d}: {}",
                        f.body.chars().take(80).collect::<String>(),
                        why.join("; ")
                    )
                })
                .collect::<Vec<_>>()
                .join("\n"),
            link: Some("#/memory".into()),
            weight: 0.35,
            evidence: stale
                .iter()
                .take(8)
                .map(|(f, why)| {
                    Evidence::new(format!(
                        "\u{201c}{}\u{201d}: {}",
                        f.body.chars().take(100).collect::<String>(),
                        why.join("; ")
                    ))
                    .link("#/memory")
                })
                .collect(),
            outcome:
                "Nothing to run. Show me opens Memory, where you confirm, fix or retire each fact."
                    .into(),
            ..Default::default()
        });
    }
    let clashes = memory.conflicts();
    if !clashes.is_empty() {
        out.push(Candidate {
            key: "memory:clash".into(),
            source: "memory".into(),
            kind: "memory-clash".into(),
            title: format!("{} memory facts disagree", clashes.len() * 2),
            detail: "Tasks may get mixed messages until you settle which is right.".into(),
            link: Some("#/memory".into()),
            weight: 0.45,
            evidence: clashes
                .iter()
                .take(5)
                .map(|(c, facts)| {
                    let said: Vec<String> = facts
                        .iter()
                        .map(|f| {
                            format!(
                                "\u{201c}{}\u{201d}",
                                f.body.chars().take(70).collect::<String>()
                            )
                        })
                        .collect();
                    Evidence::new(format!("{} {}", c.question, said.join(" vs "))).link("#/memory")
                })
                .collect(),
            outcome: "Nothing to run. Show me opens Memory, where you pick which fact is right."
                .into(),
            ..Default::default()
        });
    }
    checked.found = out.len();
    Ok((out, checked))
}

/// A connection Noticed read on its look that did not work: the link
/// changed, the key expired or the service is down.
pub fn from_connection_reads(
    reads: &[(
        crate::connections::Connection,
        std::result::Result<usize, String>,
    )],
) -> (Vec<Candidate>, Checked) {
    let mut checked = Checked::new("connections");
    let mut out = Vec::new();
    for (c, r) in reads {
        checked
            .looked_at
            .push(format!("{} ({})", c.title(), c.kind.label()));
        let Err(why) = r else { continue };
        let fix_hint = match &c.kind {
            crate::connections::Kind::WebApi { secret, .. } if why.contains("refused") => format!(
                "The key in {secret} may have expired: make a new one and save it with forge secrets set {}.",
                secret.trim_start_matches("secret:")
            ),
            _ => "Open it on the Connections page and press Test it; if the address changed, paste the new one.".into(),
        };
        out.push(Candidate {
            key: format!("connections:broken:{}", c.name),
            source: "connections".into(),
            kind: "connection-broken".into(),
            title: format!("Your {} connection stopped working", c.title()),
            detail: format!("Tasks and Noticed that use it get nothing from it until it is fixed. {fix_hint}"),
            link: Some("#/connections".into()),
            weight: 0.65,
            evidence: vec![Evidence::new(format!("Tonight's read: {why}")).link("#/connections")],
            outcome: "Nothing to run. Show me opens the Connections page, where Test it tries again and shows what came back.".into(),
            ..Default::default()
        });
    }
    checked.found = out.len();
    (out, checked)
}
