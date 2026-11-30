//! The lifecycle of registrations: what holds each one, Unregistering it, setting a whole set aside, removing a
//! Library Folder's built files, moving a Library Folder, Retiring a Selection Profile, and the history an
//! Unregistered registration leaves until it is forgotten.

use axum::extract::rejection::{JsonRejection, PathRejection, QueryRejection};
use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::routing::{delete, get, post};
use axum::{Extension, Json, Router};
use stage_select_api::ProfileRecord;
use stage_select_api::additions::SystemQuery;
use stage_select_api::build::{
    ApprovePlan, LibraryFolder, Plan, PlanKeptDeletion, RemoveGames, RestoreGames,
};
use stage_select_api::lifecycle::{
    AdditionsSetAside, ApproveRecreation, FolderMove, Forgotten, Holds, PlanFolderMove, Recreation,
    RegistrationHistory, RegistrationKind, UnregisteredRecord, Unregistration,
};
use stage_select_api::repair::{RepairPlan, SourceKeptDeletion, SourceKeptFile};

use super::{ApiResult, AppState, blocking};
use crate::auth::Actor;

pub(super) fn routes() -> Router<AppState> {
    Router::new()
        .route("/roots/{name}/holds", get(root_holds))
        .route("/source-sets/{name}/holds", get(source_set_holds))
        .route(
            "/source-sets/{name}/unregistration",
            post(unregister_source_set),
        )
        .route("/source-sets/{name}/set-aside", post(plan_set_aside))
        .route("/libraries/{id}/holds", get(library_folder_holds))
        .route(
            "/libraries/{id}/unregistration",
            post(unregister_library_folder),
        )
        .route("/libraries/{id}/removals", post(plan_library_removal))
        .route(
            "/libraries/{id}/folder-deletions",
            post(plan_folder_deletion),
        )
        .route("/libraries/{id}/game-removals", post(plan_game_removal))
        .route("/libraries/{id}/game-restorations", post(restore_games))
        .route("/libraries/{id}/moves", post(plan_library_folder_move))
        .route("/library-moves/{id}", get(library_folder_move))
        .route(
            "/library-moves/{id}/approval",
            post(approve_library_folder_move),
        )
        .route(
            "/libraries/{id}/recreations",
            post(plan_library_folder_recreation),
        )
        .route("/library-recreations/{id}", get(library_folder_recreation))
        .route(
            "/library-recreations/{id}/approval",
            post(approve_library_folder_recreation),
        )
        .route("/additions-set/holds", get(additions_set_holds))
        .route(
            "/additions-set/unregistration",
            post(unregister_additions_set),
        )
        .route(
            "/additions-set/set-aside",
            get(plan_additions_set_aside).post(approve_additions_set_aside),
        )
        .route("/ingest-folders/{root}/holds", get(ingest_folder_holds))
        .route(
            "/ingest-folders/{root}/unregistration",
            post(unregister_ingest_folder),
        )
        .route("/profiles/{name}/retirement", post(retire_profile))
        .route("/profiles/{name}/restoration", post(restore_profile))
        .route("/unregistered", get(unregistered))
        .route("/unregistered/{kind}/{id}", delete(forget))
        .route(
            "/unregistered/{kind}/{id}/history",
            get(unregistered_history),
        )
        .route(
            "/unregistered/source_set/{id}/kept-files",
            get(unregistered_source_kept_files),
        )
        .route(
            "/unregistered/source_set/{id}/kept-deletions",
            post(plan_unregistered_source_kept_deletion),
        )
        .route(
            "/unregistered/additions_set/{id}/kept-files",
            get(unregistered_additions_kept_files),
        )
        .route(
            "/unregistered/additions_set/{id}/kept-deletions",
            post(plan_unregistered_additions_kept_deletion),
        )
}

/// What holds a configured Root: each registration in it.
async fn root_holds(
    State(state): State<AppState>,
    name: Result<Path<String>, PathRejection>,
) -> ApiResult<Json<Holds>> {
    let Path(name) = name?;
    Ok(Json(
        blocking(&state, move |store| store.root_holds(&name)).await?,
    ))
}

async fn source_set_holds(
    State(state): State<AppState>,
    name: Result<Path<String>, PathRejection>,
) -> ApiResult<Json<Holds>> {
    let Path(name) = name?;
    Ok(Json(
        blocking(&state, move |store| store.source_set_holds(&name)).await?,
    ))
}

/// Unregisters a Source Set; no game file is touched. Refused, saying what holds it, while anything does.
async fn unregister_source_set(
    State(state): State<AppState>,
    name: Result<Path<String>, PathRejection>,
) -> ApiResult<Json<Unregistration>> {
    let Path(name) = name?;
    Ok(Json(
        blocking(&state, move |store| store.unregister_source_set(&name)).await?,
    ))
}

/// Plans setting a whole Source Set aside: a repair that keeps every file in place, approved as any repair is.
async fn plan_set_aside(
    State(state): State<AppState>,
    name: Result<Path<String>, PathRejection>,
) -> ApiResult<(StatusCode, Json<RepairPlan>)> {
    let Path(name) = name?;
    let plan = blocking(&state, move |store| store.plan_set_aside(&name)).await?;
    Ok((StatusCode::CREATED, Json(plan)))
}

async fn library_folder_holds(
    State(state): State<AppState>,
    id: Result<Path<i64>, PathRejection>,
) -> ApiResult<Json<Holds>> {
    let Path(id) = id?;
    Ok(Json(
        blocking(&state, move |store| store.library_folder_holds(id)).await?,
    ))
}

/// Unregisters a Library Folder, leaving what was built in it as unmanaged files.
async fn unregister_library_folder(
    State(state): State<AppState>,
    id: Result<Path<i64>, PathRejection>,
) -> ApiResult<Json<Unregistration>> {
    let Path(id) = id?;
    Ok(Json(
        blocking(&state, move |store| store.unregister_library_folder(id)).await?,
    ))
}

/// Plans removing every built file of a Library Folder into its kept files; once the build that carries it out
/// succeeds, the folder is Unregistered. Approved as any plan is.
async fn plan_library_removal(
    State(state): State<AppState>,
    id: Result<Path<i64>, PathRejection>,
) -> ApiResult<(StatusCode, Json<Plan>)> {
    let Path(id) = id?;
    let plan = blocking(&state, move |store| store.plan_library_removal(id)).await?;
    Ok((StatusCode::CREATED, Json(plan)))
}

/// Plans deleting a Library Folder: every built file kept aside and each placed game returned to its source set; once
/// the build that carries it out succeeds, what it kept aside and the folder's other kept files are deleted, the
/// folder is removed unless something Stage Select didn't write is left in it, and it is Unregistered. Approved as any
/// plan is.
async fn plan_folder_deletion(
    State(state): State<AppState>,
    id: Result<Path<i64>, PathRejection>,
) -> ApiResult<(StatusCode, Json<Plan>)> {
    let Path(id) = id?;
    let plan = blocking(&state, move |store| store.plan_folder_deletion(id)).await?;
    Ok((StatusCode::CREATED, Json(plan)))
}

/// Plans removing chosen games from a Library Folder, each sent back, set aside or deleted; they join its removed
/// games once the plan is approved, as any plan is.
async fn plan_game_removal(
    State(state): State<AppState>,
    id: Result<Path<i64>, PathRejection>,
    body: Result<Json<RemoveGames>, JsonRejection>,
) -> ApiResult<(StatusCode, Json<Plan>)> {
    let Path(id) = id?;
    let Json(request) = body?;
    let plan = blocking(&state, move |store| store.plan_game_removal(id, &request)).await?;
    Ok((StatusCode::CREATED, Json(plan)))
}

/// Restores games removed from a Library Folder: the next build puts them back.
async fn restore_games(
    State(state): State<AppState>,
    id: Result<Path<i64>, PathRejection>,
    body: Result<Json<RestoreGames>, JsonRejection>,
) -> ApiResult<Json<LibraryFolder>> {
    let Path(id) = id?;
    let Json(request) = body?;
    Ok(Json(
        blocking(&state, move |store| store.restore_games(id, &request)).await?,
    ))
}

/// Plans moving or renaming a Library Folder within its Root; nothing moves until the plan is approved.
async fn plan_library_folder_move(
    State(state): State<AppState>,
    id: Result<Path<i64>, PathRejection>,
    body: Result<Json<PlanFolderMove>, JsonRejection>,
) -> ApiResult<(StatusCode, Json<FolderMove>)> {
    let Path(id) = id?;
    let Json(request) = body?;
    let plan = blocking(&state, move |store| {
        store.plan_library_folder_move(id, &request)
    })
    .await?;
    Ok((StatusCode::CREATED, Json(plan)))
}

async fn library_folder_move(
    State(state): State<AppState>,
    id: Result<Path<i64>, PathRejection>,
) -> ApiResult<Json<FolderMove>> {
    let Path(id) = id?;
    Ok(Json(
        blocking(&state, move |store| store.library_folder_move(id)).await?,
    ))
}

/// Approves a move with the digest you reviewed, and renames the folder before it answers.
async fn approve_library_folder_move(
    State(state): State<AppState>,
    Extension(Actor(actor)): Extension<Actor>,
    id: Result<Path<i64>, PathRejection>,
    body: Result<Json<ApprovePlan>, JsonRejection>,
) -> ApiResult<Json<FolderMove>> {
    let Path(id) = id?;
    let Json(approve) = body?;
    Ok(Json(
        blocking(&state, move |store| {
            store.approve_library_folder_move(id, &approve.digest, &actor)
        })
        .await?,
    ))
}

/// Plans recreating a Library Folder whose folder or marker is gone; nothing changes until the plan is approved.
async fn plan_library_folder_recreation(
    State(state): State<AppState>,
    id: Result<Path<i64>, PathRejection>,
) -> ApiResult<(StatusCode, Json<Recreation>)> {
    let Path(id) = id?;
    let plan = blocking(&state, move |store| {
        store.plan_library_folder_recreation(id)
    })
    .await?;
    Ok((StatusCode::CREATED, Json(plan)))
}

async fn library_folder_recreation(
    State(state): State<AppState>,
    id: Result<Path<i64>, PathRejection>,
) -> ApiResult<Json<Recreation>> {
    let Path(id) = id?;
    Ok(Json(
        blocking(&state, move |store| store.library_folder_recreation(id)).await?,
    ))
}

/// Approves a recreation with the digest you reviewed and each placed game you confirm it abandons, and recreates
/// the folder before it answers.
async fn approve_library_folder_recreation(
    State(state): State<AppState>,
    Extension(Actor(actor)): Extension<Actor>,
    id: Result<Path<i64>, PathRejection>,
    body: Result<Json<ApproveRecreation>, JsonRejection>,
) -> ApiResult<Json<Recreation>> {
    let Path(id) = id?;
    let Json(approve) = body?;
    Ok(Json(
        blocking(&state, move |store| {
            store.approve_library_folder_recreation(id, &approve, &actor)
        })
        .await?,
    ))
}

async fn additions_set_holds(
    State(state): State<AppState>,
    query: Result<Query<SystemQuery>, QueryRejection>,
) -> ApiResult<Json<Holds>> {
    let Query(query) = query?;
    Ok(Json(
        blocking(&state, move |store| {
            store.additions_set_holds(&query.system)
        })
        .await?,
    ))
}

/// Unregisters the Additions Set of `?system=`; no addition's file is touched.
async fn unregister_additions_set(
    State(state): State<AppState>,
    query: Result<Query<SystemQuery>, QueryRejection>,
) -> ApiResult<Json<Unregistration>> {
    let Query(query) = query?;
    Ok(Json(
        blocking(&state, move |store| {
            store.unregister_additions_set(&query.system)
        })
        .await?,
    ))
}

/// What setting the Additions Set of `?system=` aside would retire.
async fn plan_additions_set_aside(
    State(state): State<AppState>,
    query: Result<Query<SystemQuery>, QueryRejection>,
) -> ApiResult<Json<AdditionsSetAside>> {
    let Query(query) = query?;
    Ok(Json(
        blocking(&state, move |store| {
            store.plan_additions_set_aside(&query.system)
        })
        .await?,
    ))
}

/// Sets the Additions Set of `?system=` aside with the digest you reviewed: every addition is retired into kept
/// files, then the set is Unregistered.
async fn approve_additions_set_aside(
    State(state): State<AppState>,
    query: Result<Query<SystemQuery>, QueryRejection>,
    body: Result<Json<ApprovePlan>, JsonRejection>,
) -> ApiResult<Json<AdditionsSetAside>> {
    let Query(query) = query?;
    let Json(approve) = body?;
    let (plan, queued) = blocking(&state, move |store| {
        let plan = store.approve_additions_set_aside(&query.system, &approve.digest)?;
        Ok((plan, store.queued_additions_jobs()?))
    })
    .await?;
    queued.into_iter().for_each(|job| state.jobs.changed(job));
    Ok(Json(plan))
}

async fn ingest_folder_holds(
    State(state): State<AppState>,
    root: Result<Path<String>, PathRejection>,
) -> ApiResult<Json<Holds>> {
    let Path(root) = root?;
    Ok(Json(
        blocking(&state, move |store| store.ingest_folder_holds(&root)).await?,
    ))
}

/// Unregisters an Ingest Folder; no file in it is touched.
async fn unregister_ingest_folder(
    State(state): State<AppState>,
    root: Result<Path<String>, PathRejection>,
) -> ApiResult<Json<Unregistration>> {
    let Path(root) = root?;
    let unregistered = {
        let root = root.clone();
        blocking(&state, move |store| store.unregister_ingest_folder(&root)).await?
    };
    state.jobs.follow_ups.forget(&root);
    Ok(Json(unregistered))
}

/// Retires a Selection Profile: it is hidden from new choices, and its versions stay for the selections that used
/// them.
async fn retire_profile(
    State(state): State<AppState>,
    name: Result<Path<String>, PathRejection>,
) -> ApiResult<Json<ProfileRecord>> {
    let Path(name) = name?;
    Ok(Json(
        blocking(&state, move |store| store.retire_profile(&name)).await?,
    ))
}

async fn restore_profile(
    State(state): State<AppState>,
    name: Result<Path<String>, PathRejection>,
) -> ApiResult<Json<ProfileRecord>> {
    let Path(name) = name?;
    Ok(Json(
        blocking(&state, move |store| store.restore_profile(&name)).await?,
    ))
}

/// Every Unregistered registration whose history is still in the store.
async fn unregistered(State(state): State<AppState>) -> ApiResult<Json<Vec<UnregisteredRecord>>> {
    Ok(Json(
        blocking(&state, move |store| store.unregistered()).await?,
    ))
}

/// The history an Unregistered registration left in the store, read-only, by its id.
async fn unregistered_history(
    State(state): State<AppState>,
    path: Result<Path<(RegistrationKind, i64)>, PathRejection>,
) -> ApiResult<Json<RegistrationHistory>> {
    let Path((kind, id)) = path?;
    Ok(Json(
        blocking(&state, move |store| store.unregistered_history(kind, id)).await?,
    ))
}

/// Forgets an Unregistered registration: its history is removed from the store. No file is touched.
async fn forget(
    State(state): State<AppState>,
    path: Result<Path<(RegistrationKind, i64)>, PathRejection>,
) -> ApiResult<Json<Forgotten>> {
    let Path((kind, id)) = path?;
    Ok(Json(
        blocking(&state, move |store| store.forget(kind, id)).await?,
    ))
}

async fn unregistered_source_kept_files(
    State(state): State<AppState>,
    id: Result<Path<i64>, PathRejection>,
) -> ApiResult<Json<Vec<SourceKeptFile>>> {
    let Path(id) = id?;
    Ok(Json(
        blocking(&state, move |store| store.source_kept_files_by_id(id)).await?,
    ))
}

/// Plans deleting kept files an Unregistered Source Set left; approved at `/source-kept-deletions/{id}/approval`.
async fn plan_unregistered_source_kept_deletion(
    State(state): State<AppState>,
    id: Result<Path<i64>, PathRejection>,
    body: Result<Json<PlanKeptDeletion>, JsonRejection>,
) -> ApiResult<(StatusCode, Json<SourceKeptDeletion>)> {
    let Path(id) = id?;
    let Json(request) = body?;
    let plan = blocking(&state, move |store| {
        store.plan_source_kept_deletion_by_id(id, &request)
    })
    .await?;
    Ok((StatusCode::CREATED, Json(plan)))
}

async fn unregistered_additions_kept_files(
    State(state): State<AppState>,
    id: Result<Path<i64>, PathRejection>,
) -> ApiResult<Json<Vec<SourceKeptFile>>> {
    let Path(id) = id?;
    Ok(Json(
        blocking(&state, move |store| store.additions_kept_files_by_id(id)).await?,
    ))
}

/// Plans deleting kept files an Unregistered Additions Set left; approved at
/// `/additions-kept-deletions/{id}/approval`.
async fn plan_unregistered_additions_kept_deletion(
    State(state): State<AppState>,
    id: Result<Path<i64>, PathRejection>,
    body: Result<Json<PlanKeptDeletion>, JsonRejection>,
) -> ApiResult<(StatusCode, Json<SourceKeptDeletion>)> {
    let Path(id) = id?;
    let Json(request) = body?;
    let plan = blocking(&state, move |store| {
        store.plan_additions_kept_deletion_by_id(id, &request)
    })
    .await?;
    Ok((StatusCode::CREATED, Json(plan)))
}
