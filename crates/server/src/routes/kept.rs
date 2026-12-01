//! Deleting and restoring kept files of several places from one request (#465).
//!
//! Planning makes one plan per place in the background, as a repair or build plan is made (#362): it changes nothing,
//! so it is no Job, and is kept here, in memory, while it is made and for a while after. Approving takes every place's
//! plan and digest together and queues one Kept Files Job, which approves and carries out each place's plan in turn:
//! it changes the places, so it is a durable Job, counted against the concurrent-jobs ceiling, followed by its events,
//! cancelled as any Job is, and settled at the next start if the service stops.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use axum::extract::rejection::{JsonRejection, PathRejection};
use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::routing::{get, post};
use axum::{Extension, Json, Router};
use stage_select_api::Job;
use stage_select_api::kept::{
    ApproveKept, KeptApproval, KeptPick, KeptPlanned, KeptPlanning, PlanKept,
};
use stage_select_store::Store;

use super::{ApiError, ApiResult, AppState, blocking};
use crate::auth::Actor;

pub(super) fn routes() -> Router<AppState> {
    Router::new()
        .route("/kept-plannings", post(start_planning))
        .route("/kept-plannings/{id}", get(planning))
        .route("/kept-plannings/{id}/cancellation", post(cancel_planning))
        .route("/kept-approvals", post(approve))
        .route("/kept-approvals/{job}", get(approval))
}

/// How long the plans made can still be read.
const READABLE_FOR: Duration = Duration::from_secs(10 * 60);

struct Task {
    id: u64,
    picks: Vec<KeptPick>,
    /// Each pick planned so far, in order.
    planned: Mutex<Vec<KeptPlanned>>,
    cancel: AtomicBool,
    ended: OnceLock<Instant>,
}

impl Task {
    fn view(&self) -> KeptPlanning {
        let planned = self
            .planned
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        let done = planned.len();
        let ended = self.ended.get().is_some();
        // A pick it hadn't reached has no plan.
        let rest = self.picks[done..].iter().map(|p| KeptPlanned {
            operation: p.operation,
            place: p.place,
            id: p.id,
            plan: None,
            error: None,
        });
        KeptPlanning {
            id: self.id,
            done: done as u64,
            total: self.picks.len() as u64,
            planned: planned.into_iter().chain(rest).collect(),
            ended,
            cancelled: ended && done < self.picks.len(),
        }
    }

    fn ended_before(&self, now: Instant) -> bool {
        self.ended
            .get()
            .is_some_and(|at| now.duration_since(*at) > READABLE_FOR)
    }
}

/// The plans of kept files being made, and those made lately.
#[derive(Default)]
pub struct KeptPlannings {
    last: AtomicU64,
    tasks: Mutex<HashMap<u64, Arc<Task>>>,
}

impl KeptPlannings {
    /// Starts making one plan per pick of `picks`, in order, each as that place's own plan is made.
    fn start(&self, store: Arc<Store>, picks: Vec<KeptPick>) -> KeptPlanning {
        let mut tasks = self.tasks.lock().unwrap_or_else(|e| e.into_inner());
        let now = Instant::now();
        tasks.retain(|_, task| !task.ended_before(now));
        let task = Arc::new(Task {
            id: self.last.fetch_add(1, Ordering::Relaxed) + 1,
            picks,
            planned: Mutex::default(),
            cancel: AtomicBool::new(false),
            ended: OnceLock::new(),
        });
        tasks.insert(task.id, task.clone());
        drop(tasks);
        let view = task.view();
        tokio::spawn(async move {
            let planning = task.clone();
            let ran = tokio::task::spawn_blocking(move || {
                for pick in &planning.picks {
                    // Cancelled: stops before the next place.
                    if planning.cancel.load(Ordering::Relaxed) {
                        break;
                    }
                    // One place's failure stays with it.
                    let made = store.plan_kept_pick(pick);
                    let (plan, error) = match made {
                        Ok(plan) => (Some(plan), None),
                        Err(e) => (None, Some(ApiError::from(e).1)),
                    };
                    (planning.planned.lock().unwrap_or_else(|e| e.into_inner())).push(
                        KeptPlanned {
                            operation: pick.operation,
                            place: pick.place,
                            id: pick.id,
                            plan,
                            error,
                        },
                    );
                }
            })
            .await;
            if let Err(e) = ran {
                eprintln!("stage-select: plans of kept files stopped unexpectedly: {e}");
            }
            let _ = task.ended.set(Instant::now());
        });
        view
    }

    fn task(&self, id: u64) -> Option<Arc<Task>> {
        let tasks = self.tasks.lock().unwrap_or_else(|e| e.into_inner());
        tasks
            .get(&id)
            .filter(|task| !task.ended_before(Instant::now()))
            .cloned()
    }
}

fn no_planning(id: u64) -> ApiError {
    ApiError(
        StatusCode::NOT_FOUND,
        format!("no planning {id} of kept files is being made, or was made lately"),
        None,
    )
}

/// Starts making one plan per place the request picks; `GET /kept-plannings/{id}` shows how far it has got, and each
/// place's plan, or why none was made, once made.
async fn start_planning(
    State(state): State<AppState>,
    body: Result<Json<PlanKept>, JsonRejection>,
) -> ApiResult<(StatusCode, Json<KeptPlanning>)> {
    let Json(request) = body?;
    if request.picks.is_empty() {
        return Err(ApiError(
            StatusCode::BAD_REQUEST,
            "pick at least one place's kept files to plan".into(),
            None,
        ));
    }
    let planning = state
        .kept_plannings
        .start(state.store.clone(), request.picks);
    Ok((StatusCode::ACCEPTED, Json(planning)))
}

async fn planning(
    State(state): State<AppState>,
    id: Result<Path<u64>, PathRejection>,
) -> ApiResult<Json<KeptPlanning>> {
    let Path(id) = id?;
    let task = state
        .kept_plannings
        .task(id)
        .ok_or_else(|| no_planning(id))?;
    Ok(Json(task.view()))
}

/// Stops making plans before the next place: the plans made so far stay, to review or leave.
async fn cancel_planning(
    State(state): State<AppState>,
    id: Result<Path<u64>, PathRejection>,
) -> ApiResult<Json<KeptPlanning>> {
    let Path(id) = id?;
    let task = state
        .kept_plannings
        .task(id)
        .ok_or_else(|| no_planning(id))?;
    if task.ended.get().is_some() {
        return Err(ApiError(
            StatusCode::CONFLICT,
            format!("plans of kept files {id} have already been made"),
            None,
        ));
    }
    task.cancel.store(true, Ordering::Relaxed);
    Ok(Json(task.view()))
}

/// Queues one Kept Files Job approving and carrying out every place's plan, each by the digest you reviewed. It runs
/// whether or not the client stays connected; `GET /kept-approvals/{job}` shows where each place's plan stands.
async fn approve(
    State(state): State<AppState>,
    Extension(Actor(actor)): Extension<Actor>,
    body: Result<Json<ApproveKept>, JsonRejection>,
) -> ApiResult<(StatusCode, Json<Job>)> {
    let Json(request) = body?;
    let job = blocking(&state, move |store| {
        store.enqueue_kept_files_job(&request, &actor)
    })
    .await?;
    state.jobs.changed(job.clone());
    Ok((StatusCode::ACCEPTED, Json(job)))
}

async fn approval(
    State(state): State<AppState>,
    job: Result<Path<i64>, PathRejection>,
) -> ApiResult<Json<KeptApproval>> {
    let Path(job) = job?;
    Ok(Json(
        blocking(&state, move |store| store.kept_approval(job)).await?,
    ))
}
