//! Approvals: the list waiting for you, and your answers.

use super::*;

#[derive(Deserialize)]
pub(super) struct ApprovalQuery {
    status: Option<String>,
}

pub(super) async fn list_approvals(
    State(shared): State<Arc<Shared>>,
    Query(q): Query<ApprovalQuery>,
) -> ApiResult {
    let status = q.status.map(|s| s.parse::<ApprovalStatus>()).transpose()?;
    Ok(Json(json!(shared.store()?.list_approvals(status)?)))
}

#[derive(Deserialize)]
pub(super) struct Decide {
    allow: bool,
    note: Option<String>,
    /// Also always allow this kind of command from now on.
    #[serde(default)]
    always: bool,
}

/// Approve or refuse an action. A run that is still waiting carries on at
/// once; a task that was set aside is queued to resume.
pub(super) async fn decide(
    State(shared): State<Arc<Shared>>,
    Extension(device): Extension<Device>,
    Path(id): Path<i64>,
    Json(b): Json<Decide>,
) -> ApiResult {
    let store = shared.store()?;
    if b.allow && b.always {
        let offered = store
            .get_approval(id)?
            .and_then(|a| a.details)
            .is_some_and(|d| !d.always.is_empty());
        if !offered {
            return Err(anyhow::anyhow!(
                "this action can't be always allowed: only commands that stay in the task folder and don't delete, install or use the internet can. Press Allow instead."
            )
            .into());
        }
    }
    let approval = store.decide_approval(id, b.allow, &device.name, b.note.as_deref())?;
    let resumed_live = carry_on(
        &shared,
        &store,
        &approval,
        b.allow,
        &device.name,
        b.note.clone(),
    )?;
    // "Always allow": remember the kind, and let other waiting commands of
    // the same kinds go ahead too.
    let mut also_allowed = Vec::new();
    let mut added = Vec::new();
    if b.allow && b.always {
        let kinds = approval
            .details
            .as_ref()
            .map(|d| d.always.clone())
            .unwrap_or_default();
        let mut rules = forge_core::allow::CommandRules::load(&store);
        let example = approval
            .details
            .as_ref()
            .map(|d| d.command.clone())
            .unwrap_or_default();
        added = rules.add(&kinds, &example, &device.name);
        rules.save(&store)?;
        for other in store.list_approvals(Some(ApprovalStatus::Pending))? {
            let covered = other.details.as_ref().is_some_and(|d| {
                !d.always.is_empty() && d.always.iter().all(|k| rules.allows_kind(k))
            });
            if covered {
                let by = format!("{} (always allow)", device.name);
                let a = store.decide_approval(other.id, true, &by, None)?;
                carry_on(&shared, &store, &a, true, &by, None)?;
                also_allowed.push(other.id);
            }
        }
    }
    Ok(Json(
        json!({"approval": approval, "resumed_live": resumed_live, "always_added": added, "also_allowed": also_allowed}),
    ))
}

/// Tell a waiting run the answer, or queue its task to resume.
pub(super) fn carry_on(
    shared: &Arc<Shared>,
    store: &forge_core::store::Store,
    approval: &forge_core::store::Approval,
    allow: bool,
    by: &str,
    note: Option<String>,
) -> anyhow::Result<bool> {
    let id = approval.id;
    let sender = shared.approvals.locked().remove(&id);
    let resumed_live = match sender {
        Some(tx) => {
            let answer = if allow {
                Answer::Allow { by: by.to_string() }
            } else {
                Answer::Deny {
                    by: by.to_string(),
                    note,
                }
            };
            tx.send(answer).is_ok()
        }
        None => false,
    };
    if !resumed_live {
        if let Some(task) = store.get_task(approval.task_id)? {
            if task.status == TaskStatus::Waiting {
                store.set_task_status(task.id, TaskStatus::Queued)?;
                shared.wake.notify_one();
            }
        }
    }
    Ok(resumed_live)
}
