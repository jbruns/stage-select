//! Requests to the Service's `/api/v1`, same-origin, so the trusted proxy's identity header or the loopback
//! dev identity authenticates them and no token is kept in the browser.

use std::sync::OnceLock;

use gloo_net::http::{Request, Response};
use leptos::prelude::{ArcRwSignal, Update};
use serde::Serialize;
use serde::de::DeserializeOwned;
use stage_select_api::{ErrorBody, GameRow, PREFIX, Page};

pub fn url(path: &str) -> String {
    format!("{PREFIX}{path}")
}

/// Escapes a name, such as a Source Set's, for use as one path segment.
pub fn segment(name: &str) -> String {
    String::from(js_sys::encode_uri_component(name))
}

async fn checked(response: Response) -> Result<Response, String> {
    refused(response).await.map_err(|body| body.error)
}

/// The response, or the Service's refusal with the Job it names, if any.
async fn refused(response: Response) -> Result<Response, ErrorBody> {
    if response.ok() {
        return Ok(response);
    }
    let status = response.status();
    match response.json::<ErrorBody>().await {
        Ok(body) => Err(body),
        Err(_) => Err(ErrorBody {
            error: format!("The service answered {status}."),
            job: None,
            blockers: None,
        }),
    }
}

/// Bumped after every write the Service accepted, whatever it changed. Some writes change a status without a Job, such
/// as proposing a repair or opening a plan, so whatever counts statuses outside the screen that wrote, like the
/// navigation badges, fetches again on it as well as on settled Jobs.
pub fn writes() -> ArcRwSignal<u64> {
    static WRITES: OnceLock<ArcRwSignal<u64>> = OnceLock::new();
    WRITES.get_or_init(|| ArcRwSignal::new(0)).clone()
}

fn wrote<T, E>(result: Result<T, E>) -> Result<T, E> {
    if result.is_ok() {
        writes().update(|n| *n += 1);
    }
    result
}

fn failed(err: gloo_net::Error) -> String {
    format!("The service could not be reached: {err}")
}

pub async fn get<T: DeserializeOwned>(path: &str) -> Result<T, String> {
    let response = Request::get(&url(path)).send().await.map_err(failed)?;
    checked(response)
        .await?
        .json()
        .await
        .map_err(|e| e.to_string())
}

/// Waits `ms` milliseconds.
pub async fn sleep(ms: i32) {
    let promise = js_sys::Promise::new(&mut |resolve, _| {
        if let Some(window) = web_sys::window() {
            let _ = window.set_timeout_with_callback_and_timeout_and_arguments_0(&resolve, ms);
        }
    });
    let _ = wasm_bindgen_futures::JsFuture::from(promise).await;
}

/// Like `get`, but `None` when the Service finds nothing there (404).
pub async fn get_found<T: DeserializeOwned>(path: &str) -> Result<Option<T>, String> {
    let response = Request::get(&url(path)).send().await.map_err(failed)?;
    if response.status() == 404 {
        return Ok(None);
    }
    checked(response)
        .await?
        .json()
        .await
        .map(Some)
        .map_err(|e| e.to_string())
}

pub async fn text(path: &str) -> Result<String, String> {
    let response = Request::get(&url(path)).send().await.map_err(failed)?;
    checked(response)
        .await?
        .text()
        .await
        .map_err(|e| e.to_string())
}

pub async fn post<B: Serialize, T: DeserializeOwned>(path: &str, body: &B) -> Result<T, String> {
    post_until(path, body, None).await
}

/// Like `post`, but a refusal keeps the Job it names, such as the one already doing the work.
pub async fn post_refusable<B: Serialize, T: DeserializeOwned>(
    path: &str,
    body: &B,
) -> Result<T, ErrorBody> {
    let plain = |error: String| ErrorBody {
        error,
        job: None,
        blockers: None,
    };
    let request = Request::post(&url(path))
        .json(body)
        .map_err(|e| plain(e.to_string()))?;
    let response = request.send().await.map_err(|e| plain(failed(e)))?;
    wrote(refused(response).await)?
        .json()
        .await
        .map_err(|e| plain(e.to_string()))
}

/// Like `post`, but `signal` aborts the request, which closes the connection so the Service stops the work.
pub async fn post_until<B: Serialize, T: DeserializeOwned>(
    path: &str,
    body: &B,
    signal: Option<&web_sys::AbortSignal>,
) -> Result<T, String> {
    let request = Request::post(&url(path))
        .abort_signal(signal)
        .json(body)
        .map_err(|e| e.to_string())?;
    let response = request.send().await.map_err(failed)?;
    wrote(checked(response).await)?
        .json()
        .await
        .map_err(|e| e.to_string())
}

/// Like `post`, for a request the Service answers with no body.
pub async fn post_empty<B: Serialize>(path: &str, body: &B) -> Result<(), String> {
    let request = Request::post(&url(path))
        .json(body)
        .map_err(|e| e.to_string())?;
    let response = request.send().await.map_err(failed)?;
    wrote(checked(response).await).map(drop)
}

pub async fn patch<B: Serialize, T: DeserializeOwned>(path: &str, body: &B) -> Result<T, String> {
    let request = Request::patch(&url(path))
        .json(body)
        .map_err(|e| e.to_string())?;
    let response = request.send().await.map_err(failed)?;
    wrote(checked(response).await)?
        .json()
        .await
        .map_err(|e| e.to_string())
}

pub async fn put<B: Serialize, T: DeserializeOwned>(path: &str, body: &B) -> Result<T, String> {
    let request = Request::put(&url(path))
        .json(body)
        .map_err(|e| e.to_string())?;
    let response = request.send().await.map_err(failed)?;
    wrote(checked(response).await)?
        .json()
        .await
        .map_err(|e| e.to_string())
}

pub async fn delete<T: DeserializeOwned>(path: &str) -> Result<T, String> {
    let response = Request::delete(&url(path)).send().await.map_err(failed)?;
    wrote(checked(response).await)?
        .json()
        .await
        .map_err(|e| e.to_string())
}

/// Like `delete`, but tells the Service refusing, changing nothing (`409`, as while something depends on what you
/// delete), apart from failing.
pub async fn delete_refusable<T: DeserializeOwned>(
    path: &str,
) -> Result<T, crate::parts::review_model::DirectError> {
    use crate::parts::review_model::DirectError;
    let response = Request::delete(&url(path))
        .send()
        .await
        .map_err(|e| DirectError::Failed(failed(e)))?;
    let conflict = response.status() == 409;
    wrote(checked(response).await)
        .map_err(|error| {
            if conflict {
                DirectError::Refused(error)
            } else {
                DirectError::Failed(error)
            }
        })?
        .json()
        .await
        .map_err(|e| DirectError::Failed(e.to_string()))
}

pub async fn post_form<T: DeserializeOwned>(
    path: &str,
    form: web_sys::FormData,
) -> Result<T, String> {
    let request = Request::post(&url(path))
        .body(form)
        .map_err(|e| e.to_string())?;
    let response = request.send().await.map_err(failed)?;
    wrote(checked(response).await)?
        .json()
        .await
        .map_err(|e| e.to_string())
}

/// Every Game Status of an Audit, a page of 1000 at a time.
pub async fn games(audit: i64) -> Result<Vec<GameRow>, String> {
    let mut games = Vec::new();
    let mut cursor: Option<String> = None;
    loop {
        let mut path = format!("/audits/{audit}/games?limit=1000");
        if let Some(cursor) = &cursor {
            path.push_str("&cursor=");
            path.push_str(&segment(cursor));
        }
        let page: Page<GameRow> = get(&path).await?;
        games.extend(page.items);
        match page.next_cursor {
            Some(next) => cursor = Some(next),
            None => return Ok(games),
        }
    }
}

/// Posts `body` to `path` and saves the file it answers, named by `name` from its `Content-Disposition` (or after the
/// path's last segment), as a download from the browser.
pub async fn download<B: Serialize>(
    path: &str,
    body: &B,
    name: impl Fn(&str) -> Option<String>,
) -> Result<(), String> {
    use wasm_bindgen::JsCast;
    let response = Request::post(&url(path))
        .json(body)
        .map_err(|e| e.to_string())?
        .send()
        .await
        .map_err(failed)?;
    let response = checked(response).await?;
    let file = response
        .headers()
        .get("content-disposition")
        .and_then(|d| name(&d))
        .unwrap_or_else(|| path.rsplit('/').next().unwrap_or("export").to_string());
    let kind = response.headers().get("content-type").unwrap_or_default();
    let bytes = response.binary().await.map_err(|e| e.to_string())?;
    let parts = js_sys::Array::of1(&js_sys::Uint8Array::from(bytes.as_slice()));
    let options = web_sys::BlobPropertyBag::new();
    options.set_type(&kind);
    let blob = web_sys::Blob::new_with_u8_array_sequence_and_options(&parts, &options)
        .map_err(|_| "Your browser couldn't hold the file.".to_string())?;
    let href = web_sys::Url::create_object_url_with_blob(&blob)
        .map_err(|_| "Your browser couldn't hold the file.".to_string())?;
    let document = leptos::prelude::document();
    let link: web_sys::HtmlAnchorElement = document
        .create_element("a")
        .map_err(|_| "Your browser couldn't save the file.".to_string())?
        .unchecked_into();
    link.set_href(&href);
    link.set_download(&file);
    link.click();
    // Freed once the browser has taken the file, not at once: some browsers read it after the click returns.
    leptos::prelude::set_timeout(
        move || {
            let _ = web_sys::Url::revoke_object_url(&href);
        },
        std::time::Duration::from_secs(10),
    );
    Ok(())
}
