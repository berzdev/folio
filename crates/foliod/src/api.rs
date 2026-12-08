//! HTTP API (see docs/api.md), live stream, events and the embedded web UI.

use crate::app::{settings_view, ExportRequest, Shared};
use crate::store::{self, Profile};
use axum::body::Body;
use axum::extract::{Path, State};
use axum::http::{header, HeaderMap, HeaderValue, StatusCode, Uri};
use axum::response::sse::{Event as SseEvent, KeepAlive, Sse};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post, put};
use axum::{Json, Router};
use futures::stream::Stream;
use serde::Deserialize;
use serde_json::{json, Value};
use std::convert::Infallible;
use std::time::Duration;

pub struct ApiError(StatusCode, String);

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        (self.0, Json(json!({ "error": self.1 }))).into_response()
    }
}

impl From<anyhow::Error> for ApiError {
    fn from(e: anyhow::Error) -> Self {
        let msg = format!("{e:#}");
        // disk and file errors are the server's fault, not the request's
        let server_side = e
            .chain()
            .any(|c| c.is::<std::io::Error>() || c.is::<serde_json::Error>());
        let code = if server_side {
            StatusCode::INTERNAL_SERVER_ERROR
        } else if msg.contains("not found") {
            StatusCode::NOT_FOUND
        } else if msg.contains("no scanner") || msg.contains("not available") {
            StatusCode::SERVICE_UNAVAILABLE
        } else {
            StatusCode::BAD_REQUEST
        };
        ApiError(code, msg)
    }
}

type R<T> = Result<T, ApiError>;

/// `Json` whose rejections (bad JSON, wrong content type) are `{"error": ...}` like every other
/// API error, instead of axum's plain text.
#[derive(axum::extract::FromRequest)]
#[from_request(via(Json), rejection(ApiError))]
struct JsonBody<T>(T);

impl From<axum::extract::rejection::JsonRejection> for ApiError {
    fn from(r: axum::extract::rejection::JsonRejection) -> Self {
        ApiError(r.status(), r.body_text())
    }
}

fn bad(msg: &str) -> ApiError {
    ApiError(StatusCode::BAD_REQUEST, msg.into())
}

fn check_id(id: &str) -> R<()> {
    if store::valid_id(id) {
        Ok(())
    } else {
        Err(ApiError(StatusCode::NOT_FOUND, "not found".into()))
    }
}

pub fn router(app: Shared, guard: crate::guard::HostGuard) -> Router {
    Router::new()
        .route("/api/status", get(status))
        .route("/api/events", get(events))
        .route("/api/stream.mjpg", get(stream))
        .route("/api/preview.jpg", get(preview_jpg))
        .route("/api/snapshot.jpg", get(snapshot_jpg))
        .route("/api/projects", get(list_projects).post(create_project))
        .route(
            "/api/projects/{id}",
            get(get_project).patch(patch_project).delete(delete_project),
        )
        .route("/api/projects/{id}/capture", post(capture))
        .route(
            "/api/projects/{id}/pages/{page}",
            axum::routing::patch(patch_page).delete(delete_page),
        )
        .route(
            "/api/projects/{id}/pages/{page}/reprocess",
            post(reprocess_page),
        )
        .route("/api/projects/{id}/pages/{page}/layout", post(set_layout))
        .route("/api/projects/{id}/export", post(export))
        .route("/api/exports/{job}", get(export_status))
        .route("/api/exports/{job}/download", get(export_download))
        .route("/api/active", put(set_active))
        .route("/api/device/focus", post(focus))
        .route("/api/device/calibrate", post(calibrate).delete(uncalibrate))
        .route("/api/settings", get(get_settings).put(put_settings))
        .route("/files/{id}/{kind}/{file}", get(files))
        .fallback(web)
        .with_state(app)
        .layer(axum::middleware::from_fn_with_state(
            guard,
            crate::guard::check,
        ))
}

// ---------------------------------------------------------------------------------------------

async fn status(State(app): State<Shared>) -> Json<Value> {
    Json(app.status())
}

async fn events(
    State(app): State<Shared>,
) -> Sse<impl Stream<Item = Result<SseEvent, Infallible>>> {
    let mut rx = app.events.subscribe();
    let first = app.status();
    let stream = async_stream(move |tx| async move {
        let _ = tx
            .send(SseEvent::default().event("status").data(first.to_string()))
            .await;
        loop {
            match rx.recv().await {
                Ok(ev) => {
                    if tx
                        .send(SseEvent::default().event(ev.name).data(ev.data.to_string()))
                        .await
                        .is_err()
                    {
                        return;
                    }
                }
                Err(tokio::sync::broadcast::error::RecvError::Lagged(n)) => {
                    // the client missed events: end the stream, it reconnects and reloads
                    tracing::debug!("sse client lagged by {n} events, closing");
                    return;
                }
                Err(_) => return,
            }
        }
    });
    Sse::new(stream).keep_alive(KeepAlive::new().interval(Duration::from_secs(15)))
}

/// Tiny helper: turn a producer task into a Stream without extra dependencies.
fn async_stream<F, Fut>(f: F) -> impl Stream<Item = Result<SseEvent, Infallible>>
where
    F: FnOnce(tokio::sync::mpsc::Sender<SseEvent>) -> Fut,
    Fut: std::future::Future<Output = ()> + Send + 'static,
{
    let (tx, rx) = tokio::sync::mpsc::channel(64);
    tokio::spawn(f(tx));
    futures::StreamExt::map(tokio_stream::wrappers::ReceiverStream::new(rx), Ok)
}

const BOUNDARY: &str = "foliofb";

async fn stream(State(app): State<Shared>) -> Response {
    let guard = app.preview.watch();
    let mut rx = app.preview.frames.clone();
    let (tx, body_rx) = tokio::sync::mpsc::channel::<Result<bytes::Bytes, Infallible>>(2);
    tokio::spawn(async move {
        let _guard = guard;
        loop {
            let frame = rx.borrow_and_update().clone();
            if let Some(f) = frame {
                let head = format!(
                    "--{BOUNDARY}\r\nContent-Type: image/jpeg\r\nContent-Length: {}\r\n\r\n",
                    f.jpeg.len()
                );
                if tx.send(Ok(head.into())).await.is_err()
                    || tx.send(Ok(f.jpeg.clone())).await.is_err()
                    || tx.send(Ok("\r\n".into())).await.is_err()
                {
                    return;
                }
            }
            // wait for the next frame, but notice closed clients within a few seconds
            match tokio::time::timeout(Duration::from_secs(5), rx.changed()).await {
                Ok(Ok(())) => {}
                Ok(Err(_)) => return,
                Err(_) => {
                    if tx.is_closed() {
                        return;
                    }
                }
            }
        }
    });
    Response::builder()
        .header(
            header::CONTENT_TYPE,
            format!("multipart/x-mixed-replace; boundary={BOUNDARY}"),
        )
        .header(header::CACHE_CONTROL, "no-store")
        .body(Body::from_stream(
            tokio_stream::wrappers::ReceiverStream::new(body_rx),
        ))
        .unwrap()
}

async fn preview_jpg(State(app): State<Shared>) -> R<Response> {
    let _guard = app.preview.watch();
    let mut rx = app.preview.frames.clone();
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    loop {
        if let Some(f) = rx.borrow_and_update().clone() {
            return Ok(jpeg_response(f.jpeg.clone()));
        }
        if tokio::time::timeout_at(deadline, rx.changed())
            .await
            .is_err()
        {
            return Err(ApiError(
                StatusCode::SERVICE_UNAVAILABLE,
                "no preview (scanner connected?)".into(),
            ));
        }
    }
}

async fn snapshot_jpg(State(app): State<Shared>) -> R<Response> {
    let f = app.camera.latest().ok_or_else(|| {
        ApiError(
            StatusCode::SERVICE_UNAVAILABLE,
            "no scanner connected".into(),
        )
    })?;
    Ok(jpeg_response(f.jpeg.clone()))
}

fn jpeg_response(b: bytes::Bytes) -> Response {
    (
        [
            (header::CONTENT_TYPE, "image/jpeg"),
            (header::CACHE_CONTROL, "no-store"),
        ],
        b,
    )
        .into_response()
}

// ---------------------------------------------------------------------------------------------
// projects

async fn list_projects(State(app): State<Shared>) -> Json<Value> {
    Json(json!(app
        .store
        .list()
        .iter()
        .map(|p| p.view_list())
        .collect::<Vec<_>>()))
}

#[derive(Deserialize)]
struct CreateProject {
    name: Option<String>,
    profile: Option<Profile>,
}

async fn create_project(
    State(app): State<Shared>,
    JsonBody(b): JsonBody<CreateProject>,
) -> R<(StatusCode, Json<Value>)> {
    let name = b
        .name
        .map(|n| n.trim().to_string())
        .filter(|n| !n.is_empty())
        .unwrap_or_else(|| "Untitled".into());
    let profile = b
        .profile
        .unwrap_or_else(|| app.settings.lock().unwrap().default_profile.clone());
    let p = app.store.create(name, profile)?;
    app.emit("project", p.view_list());
    app.set_active(Some(p.id.clone()))?;
    Ok((StatusCode::CREATED, Json(project_json(&app, &p))))
}

fn project_json(app: &Shared, p: &store::Project) -> Value {
    let mut v = serde_json::to_value(p.view_full()).unwrap();
    if let Some(pages) = v.get_mut("pages").and_then(|x| x.as_array_mut()) {
        for pg in pages {
            let id = pg["id"].as_str().unwrap_or_default().to_string();
            pg["detected_corners"] = json!(app.detected_corners(&p.id, &id));
        }
    }
    v
}

async fn get_project(State(app): State<Shared>, Path(id): Path<String>) -> R<Json<Value>> {
    check_id(&id)?;
    let p = app
        .store
        .get(&id)
        .ok_or_else(|| ApiError(StatusCode::NOT_FOUND, "project not found".into()))?;
    Ok(Json(project_json(&app, &p)))
}

#[derive(Deserialize)]
struct PatchProject {
    name: Option<String>,
    profile: Option<Profile>,
    order: Option<Vec<String>>,
}

async fn patch_project(
    State(app): State<Shared>,
    Path(id): Path<String>,
    JsonBody(b): JsonBody<PatchProject>,
) -> R<Json<Value>> {
    check_id(&id)?;
    let (p, profile_changed) = app.store.update(&id, |p| {
        if let Some(n) = &b.name {
            let n = n.trim();
            if n.is_empty() {
                anyhow::bail!("name must not be empty");
            }
            p.name = n.to_string();
        }
        let mut changed = false;
        if let Some(pr) = &b.profile {
            // layout only affects new captures; other changes need reprocessing
            let mut a = pr.clone();
            a.layout = p.profile.layout.clone();
            changed = a != p.profile;
            p.profile = pr.clone();
        }
        if let Some(order) = &b.order {
            let mut ids: Vec<&String> = order.iter().collect();
            ids.sort();
            ids.dedup();
            if ids.len() != order.len() || order.len() != p.pages.len() {
                anyhow::bail!("order must contain every page exactly once");
            }
            let mut pages = Vec::with_capacity(p.pages.len());
            for oid in order {
                let pg = p
                    .pages
                    .iter()
                    .find(|x| &x.id == oid)
                    .ok_or_else(|| anyhow::anyhow!("unknown page {oid}"))?;
                pages.push(pg.clone());
            }
            p.pages = pages;
        }
        Ok(changed)
    })?;
    app.emit("project", p.view_list());
    if profile_changed {
        app.reprocess_all(&id, true);
    }
    Ok(Json(project_json(&app, &p)))
}

async fn delete_project(State(app): State<Shared>, Path(id): Path<String>) -> R<StatusCode> {
    check_id(&id)?;
    {
        let (app, id) = (app.clone(), id.clone());
        // deleting thousands of scans takes a moment: keep it off the async threads
        tokio::task::spawn_blocking(move || app.store.delete(&id))
            .await
            .map_err(|e| anyhow::anyhow!("{e}"))??;
    }
    app.emit("project_deleted", json!({ "id": id }));
    if app.settings.lock().unwrap().active_project.as_deref() == Some(id.as_str()) {
        app.set_active(None)?;
    }
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize)]
struct SetActive {
    project: Option<String>,
}

async fn set_active(State(app): State<Shared>, JsonBody(b): JsonBody<SetActive>) -> R<Json<Value>> {
    app.set_active(b.project)?;
    Ok(Json(app.status()))
}

// ---------------------------------------------------------------------------------------------
// capture & pages

#[derive(Deserialize, Default)]
struct CaptureReq {
    replace: Option<String>,
    after: Option<String>,
    source: Option<String>,
}

async fn capture(
    State(app): State<Shared>,
    Path(id): Path<String>,
    body: Option<Json<CaptureReq>>,
) -> R<(StatusCode, Json<Value>)> {
    check_id(&id)?;
    let b = body.map(|j| j.0).unwrap_or_default();
    let source = match b.source.as_deref() {
        Some("key") => "key",
        Some("ui") | None => "ui",
        Some(_) => "api",
    };
    let shot = app.capture(&id, source, b.replace, b.after).await?;
    Ok((StatusCode::ACCEPTED, Json(json!({ "shot": shot }))))
}

#[derive(Deserialize)]
struct PatchPage {
    rotation: Option<u16>,
    #[serde(default, deserialize_with = "double_option")]
    corners: Option<Option<[[f32; 2]; 4]>>,
    #[serde(default, deserialize_with = "double_option")]
    profile: Option<Option<Profile>>,
}

/// Distinguish "field missing" (None) from "field: null" (Some(None)).
fn double_option<'de, T, D>(d: D) -> Result<Option<Option<T>>, D::Error>
where
    T: Deserialize<'de>,
    D: serde::Deserializer<'de>,
{
    Option::<T>::deserialize(d).map(Some)
}

async fn patch_page(
    State(app): State<Shared>,
    Path((id, page)): Path<(String, String)>,
    JsonBody(b): JsonBody<PatchPage>,
) -> R<Json<Value>> {
    check_id(&id)?;
    check_id(&page)?;
    if let Some(r) = b.rotation {
        if ![0, 90, 180, 270].contains(&r) {
            return Err(bad("rotation must be 0, 90, 180 or 270"));
        }
    }
    if let Some(Some(c)) = &b.corners {
        if c.iter().flatten().any(|v| !(0.0..=1.0).contains(v)) {
            return Err(bad("corners must be normalized to 0..1"));
        }
    }
    let (p, _) = app.store.update(&id, |p| {
        let pg = p.page_mut(&page)?;
        if let Some(r) = b.rotation {
            pg.rotation = r;
        }
        if let Some(c) = b.corners {
            pg.corners = c;
        }
        if let Some(pr) = b.profile {
            pg.profile = pr;
        }
        pg.state = store::PageState::Processing;
        Ok(())
    })?;
    app.spawn_process(id.clone(), page.clone());
    let pg = p.pages.iter().find(|x| x.id == page).unwrap();
    Ok(Json(serde_json::to_value(pg.view(&id)).unwrap()))
}

async fn delete_page(
    State(app): State<Shared>,
    Path((id, page)): Path<(String, String)>,
) -> R<StatusCode> {
    check_id(&id)?;
    check_id(&page)?;
    app.delete_page(&id, &page)?;
    Ok(StatusCode::NO_CONTENT)
}

async fn reprocess_page(
    State(app): State<Shared>,
    Path((id, page)): Path<(String, String)>,
) -> R<Json<Value>> {
    check_id(&id)?;
    check_id(&page)?;
    let p = app
        .store
        .get(&id)
        .ok_or_else(|| ApiError(StatusCode::NOT_FOUND, "project not found".into()))?;
    let pg = p
        .pages
        .iter()
        .find(|x| x.id == page)
        .ok_or_else(|| ApiError(StatusCode::NOT_FOUND, "page not found".into()))?;
    app.spawn_process(id.clone(), page.clone());
    Ok(Json(serde_json::to_value(pg.view(&id)).unwrap()))
}

#[derive(Deserialize)]
struct SetLayout {
    layout: store::Layout,
}

/// Re-split the page's shot as one page or a spread (fixes a wrong Page/Book choice).
async fn set_layout(
    State(app): State<Shared>,
    Path((id, page)): Path<(String, String)>,
    JsonBody(b): JsonBody<SetLayout>,
) -> R<Json<Value>> {
    check_id(&id)?;
    check_id(&page)?;
    let pages = app.set_shot_layout(&id, &page, b.layout)?;
    Ok(Json(json!({
        "pages": pages.iter().map(|p| p.view(&id)).collect::<Vec<_>>()
    })))
}

// ---------------------------------------------------------------------------------------------
// export

async fn export(
    State(app): State<Shared>,
    Path(id): Path<String>,
    JsonBody(b): JsonBody<ExportRequest>,
) -> R<(StatusCode, Json<Value>)> {
    check_id(&id)?;
    let job = app.start_export(&id, b)?;
    Ok((StatusCode::ACCEPTED, Json(json!({ "job": job }))))
}

async fn export_status(State(app): State<Shared>, Path(job): Path<String>) -> R<Json<Value>> {
    let ex = app.exports.lock().unwrap();
    let j = ex
        .get(&job)
        .ok_or_else(|| ApiError(StatusCode::NOT_FOUND, "export not found".into()))?;
    Ok(Json(serde_json::to_value(j).unwrap()))
}

async fn export_download(State(app): State<Shared>, Path(job): Path<String>) -> R<Response> {
    let (file, name) = {
        let ex = app.exports.lock().unwrap();
        let j = ex
            .get(&job)
            .ok_or_else(|| ApiError(StatusCode::NOT_FOUND, "export not found".into()))?;
        (
            j.file.clone().ok_or_else(|| bad("export not finished"))?,
            j.filename.clone(),
        )
    };
    let f = tokio::fs::File::open(&file)
        .await
        .map_err(|e| ApiError(StatusCode::NOT_FOUND, e.to_string()))?;
    let len = f.metadata().await.map(|m| m.len()).unwrap_or(0);
    let mime = mime_guess::from_path(&name).first_or_octet_stream();
    let ascii: String = name
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || ".-_ ".contains(c) {
                c
            } else {
                '_'
            }
        })
        .collect();
    Ok(Response::builder()
        .header(header::CONTENT_TYPE, mime.as_ref())
        .header(header::CONTENT_LENGTH, len)
        .header(
            header::CONTENT_DISPOSITION,
            format!(
                "attachment; filename=\"{ascii}\"; filename*=UTF-8''{}",
                percent(&name)
            ),
        )
        .body(Body::from_stream(tokio_util::io::ReaderStream::new(f)))
        .unwrap())
}

fn percent(s: &str) -> String {
    s.bytes()
        .map(|b| {
            if b.is_ascii_alphanumeric() || b"-._~".contains(&b) {
                (b as char).to_string()
            } else {
                format!("%{b:02X}")
            }
        })
        .collect()
}

// ---------------------------------------------------------------------------------------------
// device & settings

async fn focus(State(app): State<Shared>) -> R<Json<Value>> {
    let pos = app.focus().await?;
    Ok(Json(json!({ "position": pos })))
}

async fn calibrate(State(app): State<Shared>) -> R<Json<Value>> {
    app.calibrate().await?;
    // pages processed from now on use the calibration; existing pages keep theirs
    Ok(Json(app.status()))
}

async fn uncalibrate(State(app): State<Shared>) -> R<Json<Value>> {
    std::fs::remove_file(app.store.calibration_path()).ok();
    app.emit_status();
    Ok(Json(app.status()))
}

async fn get_settings(State(app): State<Shared>) -> Json<Value> {
    Json(settings_view(&app.settings.lock().unwrap()))
}

async fn put_settings(State(app): State<Shared>, JsonBody(b): JsonBody<Value>) -> R<Json<Value>> {
    {
        let mut s = app.settings.lock().unwrap();
        if let Some(v) = b.get("auto_capture") {
            s.auto_capture = v
                .as_bool()
                .ok_or_else(|| bad("auto_capture must be a boolean"))?;
        }
        if let Some(v) = b.get("auto_sensitivity") {
            s.auto_sensitivity = v
                .as_f64()
                .ok_or_else(|| bad("auto_sensitivity must be a number"))?
                .clamp(0.0, 1.0) as f32;
        }
        if let Some(v) = b.get("settle_ms") {
            s.settle_ms = v
                .as_u64()
                .ok_or_else(|| bad("settle_ms must be a number"))?
                .min(3000);
        }
        if let Some(v) = b.get("default_profile") {
            s.default_profile =
                serde_json::from_value(v.clone()).map_err(|e| bad(&e.to_string()))?;
        }
    }
    app.save_settings()?;
    app.emit_status();
    Ok(Json(settings_view(&app.settings.lock().unwrap())))
}

// ---------------------------------------------------------------------------------------------
// files & web UI

async fn files(
    State(app): State<Shared>,
    Path((id, kind, file)): Path<(String, String, String)>,
    headers: HeaderMap,
) -> R<Response> {
    check_id(&id)?;
    if !["raw", "pages", "thumbs"].contains(&kind.as_str()) {
        return Err(ApiError(StatusCode::NOT_FOUND, "not found".into()));
    }
    let (stem, ext) = file
        .rsplit_once('.')
        .ok_or_else(|| ApiError(StatusCode::NOT_FOUND, "not found".into()))?;
    if !store::valid_id(stem) || !["jpg", "png"].contains(&ext) {
        return Err(ApiError(StatusCode::NOT_FOUND, "not found".into()));
    }
    let path = app.store.project_dir(&id).join(&kind).join(&file);
    let meta = tokio::fs::metadata(&path)
        .await
        .map_err(|_| ApiError(StatusCode::NOT_FOUND, "not found".into()))?;
    let etag = format!(
        "\"{:x}-{:x}\"",
        meta.len(),
        meta.modified()
            .ok()
            .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
            .map(|d| d.as_millis())
            .unwrap_or(0)
    );
    if headers
        .get(header::IF_NONE_MATCH)
        .and_then(|v| v.to_str().ok())
        == Some(etag.as_str())
    {
        return Ok(StatusCode::NOT_MODIFIED.into_response());
    }
    let f = tokio::fs::File::open(&path)
        .await
        .map_err(|_| ApiError(StatusCode::NOT_FOUND, "not found".into()))?;
    Ok(Response::builder()
        .header(
            header::CONTENT_TYPE,
            if ext == "png" {
                "image/png"
            } else {
                "image/jpeg"
            },
        )
        .header(header::CONTENT_LENGTH, meta.len())
        .header(header::ETAG, etag)
        .header(header::CACHE_CONTROL, "private, max-age=0, must-revalidate")
        .body(Body::from_stream(tokio_util::io::ReaderStream::new(f)))
        .unwrap())
}

#[derive(rust_embed::RustEmbed)]
#[folder = "../../web/dist"]
struct WebAssets;

async fn web(uri: Uri) -> Response {
    let path = uri.path().trim_start_matches('/');
    if path.starts_with("api/") {
        return ApiError(StatusCode::NOT_FOUND, "unknown endpoint".into()).into_response();
    }
    let (file, asset) = match WebAssets::get(path).filter(|_| !path.is_empty()) {
        Some(a) => (path, a),
        None => match WebAssets::get("index.html") {
            Some(a) => ("index.html", a), // SPA fallback
            None => return (StatusCode::NOT_FOUND, "web UI missing").into_response(),
        },
    };
    let mime = asset.metadata.mimetype().to_string();
    // hashed assets are immutable; index.html must always revalidate
    let cache = if file.starts_with("assets/") {
        "public, max-age=31536000, immutable"
    } else {
        "no-cache"
    };
    let mut r = Response::new(Body::from(asset.data.into_owned()));
    r.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_str(&mime)
            .unwrap_or(HeaderValue::from_static("application/octet-stream")),
    );
    r.headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static(cache));
    r
}
