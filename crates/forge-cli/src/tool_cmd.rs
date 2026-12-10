//! `forge tool`: find a tool from the library (Library › Tools), My tools
//! or a project's saved commands by plain words, fill in its values and
//! run it in this terminal.

use std::collections::HashMap;
use std::io::{BufRead, Write};

use anyhow::{bail, Result};
use forge_core::backend::ForgeConfig;
use forge_core::commands::{self, Saved};
use forge_core::store::Store;
use forge_core::toolkit::{self, Risk};

/// A tool found by a search: built-in or saved.
struct Found {
    group: String,
    name: String,
    what: String,
    command: String,
    risk: Risk,
    conda_env: String,
}

fn from_saved(s: &Saved, group: String) -> Found {
    Found {
        group,
        name: s.name.clone(),
        what: s.note.clone(),
        command: s.command.clone(),
        // Your own commands: you know what they do, but say yes first.
        risk: Risk::AsksFirst,
        conda_env: s.conda_env.clone(),
    }
}

fn find(store: &Store, q: &str) -> Result<Vec<Found>> {
    let mut out: Vec<(u32, Found)> = Vec::new();
    let mut add = |s: &Saved, group: String| {
        let score = toolkit::score(q, &s.name, &s.note, &group, &s.command, &s.conda_env);
        if score > 0 {
            // Your own come first when they match as well.
            out.push((score + 1, from_saved(s, group)));
        }
    };
    let data_dir = forge_core::config::data_dir()?;
    for s in commands::mine_with_files(store, &data_dir)? {
        add(&s, "My tools".into());
    }
    for p in store.list_projects()? {
        for s in commands::project_with_files(store, &p.name, p.root.as_deref())? {
            add(&s, p.name.clone());
        }
    }
    for t in toolkit::BUILT_IN {
        let score = toolkit::score(q, t.name, t.what, t.group, t.command, t.also);
        if score > 0 {
            out.push((
                score,
                Found {
                    group: t.group.into(),
                    name: t.name.into(),
                    what: t.what.into(),
                    command: t.command.into(),
                    risk: t.risk,
                    conda_env: String::new(),
                },
            ));
        }
    }
    out.sort_by_key(|f| std::cmp::Reverse(f.0));
    Ok(out.into_iter().map(|(_, f)| f).collect())
}

fn ask(prompt: &str) -> Result<String> {
    print!("{prompt}");
    std::io::stdout().flush()?;
    let mut line = String::new();
    std::io::stdin().lock().read_line(&mut line)?;
    Ok(line.trim().to_string())
}

/// Find tools, and run the one picked (`--run N`, or the only match).
pub async fn run(
    cfg: &ForgeConfig,
    store: &Store,
    words: &[String],
    pick: Option<usize>,
    set: &[String],
) -> Result<()> {
    let q = words.join(" ");
    let found = find(store, &q)?;
    if found.is_empty() {
        bail!("no tool matches \"{q}\"; try other words, or `forge tool` for them all");
    }
    let chosen = match pick {
        Some(n) if n >= 1 && n <= found.len() => &found[n - 1],
        Some(n) => bail!("there is no tool {n}: pick 1 to {}", found.len()),
        None if found.len() == 1 && !q.is_empty() => &found[0],
        None => {
            for (i, f) in found.iter().take(25).enumerate() {
                let risk = match f.risk {
                    Risk::Safe => "",
                    Risk::AsksFirst => "  (asks first)",
                    Risk::Changes => "  (changes things)",
                };
                println!("{:>2}. [{}] {}{risk}", i + 1, f.group, f.name);
                if !f.what.is_empty() {
                    println!("      {}", f.what);
                }
                println!("      {}", f.command);
            }
            println!("\nRun one with `forge tool {q} --run N`.");
            return Ok(());
        }
    };
    let mut values: HashMap<String, String> = set
        .iter()
        .filter_map(|s| s.split_once('='))
        .map(|(k, v)| (k.trim().to_string(), v.trim().to_string()))
        .collect();
    let docker = forge_core::sandbox::effective(store, &cfg.sandbox)
        .map(|(c, _)| c.docker)
        .unwrap_or_else(|_| "docker".into());
    for slot in commands::slots(&chosen.command) {
        if values.contains_key(&slot.label) {
            continue;
        }
        let mut choices: Vec<String> = Vec::new();
        if let Some(kind) = &slot.pick {
            match toolkit::pick_list(kind, &docker).await {
                Ok(v) => choices = v,
                Err(e) => println!("(Couldn't list {kind}: {e:#})"),
            }
            for (i, c) in choices.iter().enumerate() {
                println!("  {}. {c}", i + 1);
            }
        }
        let hint = slot
            .default
            .as_deref()
            .map(|d| format!(" [{d}]"))
            .unwrap_or_default();
        let typed = ask(&format!("{}{hint}: ", slot.label))?;
        let value = match typed.parse::<usize>() {
            Ok(n) if n >= 1 && n <= choices.len() => choices[n - 1].clone(),
            _ => typed,
        };
        if !value.is_empty() {
            values.insert(slot.label.clone(), value);
        }
    }
    let mut line = commands::fill(&chosen.command, &values)?;
    if !chosen.conda_env.is_empty() {
        forge_core::conda::load_choice(store);
        let Some(c) = forge_core::conda::find() else {
            bail!(
                "it runs in the conda environment {}, but conda isn't on this PC",
                chosen.conda_env
            );
        };
        line = c.wrap(std::path::Path::new(&chosen.conda_env), &line);
    }
    println!("\n{line}\n");
    if chosen.risk != Risk::Safe {
        let yes = ask("Run it? [y/N] ")?;
        if !yes.eq_ignore_ascii_case("y") && !yes.eq_ignore_ascii_case("yes") {
            println!("Not run.");
            return Ok(());
        }
    }
    let status = if cfg!(windows) {
        std::process::Command::new("cmd")
            .args(["/C", &line])
            .status()?
    } else {
        std::process::Command::new("sh")
            .args(["-c", &line])
            .status()?
    };
    if !status.success() {
        bail!("it ended with {status}");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn your_own_tools_come_first() {
        let store = Store::open_in_memory().unwrap();
        commands::add_mine(
            &store,
            Saved {
                name: "Container logs".into(),
                command: "docker logs -f open-webui".into(),
                minutes: 5,
                note: String::new(),
                conda_env: String::new(),
                group: String::new(),
                ..Default::default()
            },
        )
        .unwrap();
        let found = find(&store, "container logs").unwrap();
        assert_eq!(found[0].group, "My tools");
        assert_eq!(found[1].name, "A container's last lines");
    }
}
