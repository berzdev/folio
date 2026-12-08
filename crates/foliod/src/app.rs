//! Application core: capture, processing, pedal, auto-capture, export, events.

use crate::device::{Camera, DeviceEvent, DeviceInfo};
use crate::preview::Preview;
use crate::similarity;
use crate::store::{self, Page, PageState, Profile, Project, Side, Store};
use crate::worker::{Capabilities, ProcessJob, Worker};
use anyhow::{anyhow, bail, Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::sync::{broadcast, oneshot, Mutex as AsyncMutex};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub auto_capture: bool,
    pub auto_sensitivity: f32,
    pub settle_ms: u64,
    pub default_profile: Profile,
    /// project that receives pedal/auto/keyboard captures (persisted)
    pub active_project: Option<String>,
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            auto_capture: false,
            auto_sensitivity: 0.5,
            settle_ms: 250,
            default_profile: Profile::default(),
            active_project: None,
        }
    }
}

/// A server-sent event: name + JSON payload.
#[derive(Debug, Clone)]
pub struct Event {
    pub name: &'static str,
    pub data: Value,
}

#[derive(Debug, Clone, Serialize)]
pub struct ExportJob {
    pub job: String,
    pub project: String,
    pub state: &'static str,
    pub progress: f32,
    pub download: Option<String>,
    pub error: Option<String>,
    #[serde(skip)]
    pub file: Option<PathBuf>,
    #[serde(skip)]
    pub filename: String,
    #[serde(skip)]
    pub finished: Option<Instant>,
}

/// Finished exports are kept this long for download, then deleted (they can be huge).
const EXPORT_TTL: Duration = Duration::from_secs(6 * 3600);

/// Local UTC offset, determined at startup (it cannot be queried safely once threads run).
pub static LOCAL_OFFSET: std::sync::OnceLock<time::UtcOffset> = std::sync::OnceLock::new();

pub fn now_local() -> time::OffsetDateTime {
    time::OffsetDateTime::now_utc().to_offset(*LOCAL_OFFSET.get().unwrap_or(&time::UtcOffset::UTC))
}

pub struct App {
    pub store: Store,
    pub camera: Camera,
    pub preview: Preview,
    pub worker: Worker,
    pub caps: Mutex<Capabilities>,
    pub settings: Mutex<Settings>,
    pub events: broadcast::Sender<Event>,
    pub exports: Mutex<HashMap<String, ExportJob>>,
    capture_lock: AsyncMutex<()>,
    last_capture: Mutex<Option<Instant>>,
    /// serialises writes of settings.json
    settings_write: Mutex<()>,
    /// serialises "create a project when there is none"
    active_lock: Mutex<()>,
    /// per page: latest requested processing run, and a lock so runs of one page never overlap
    runs: Mutex<HashMap<String, PageRuns>>,
}

pub type Shared = Arc<App>;

/// Latest requested run number of a page, and the lock its runs take.
type PageRuns = (u64, Arc<AsyncMutex<()>>);

impl App {
    pub fn new(store: Store, camera: Camera, preview: Preview, worker: Worker) -> Shared {
        let settings: Settings = std::fs::read(store.root.join("settings.json"))
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default();
        // exports of an earlier run are unreachable (jobs live in memory): delete them
        if let Ok(rd) = std::fs::read_dir(store.root.join("exports")) {
            for e in rd.flatten() {
                std::fs::remove_file(e.path()).ok();
            }
        }
        let (events, _) = broadcast::channel(256);
        Arc::new(App {
            store,
            camera,
            preview,
            worker,
            caps: Mutex::new(Capabilities::default()),
            settings: Mutex::new(settings),
            events,
            exports: Mutex::new(HashMap::new()),
            capture_lock: AsyncMutex::new(()),
            last_capture: Mutex::new(None),
            settings_write: Mutex::new(()),
            active_lock: Mutex::new(()),
            runs: Mutex::new(HashMap::new()),
        })
    }

    pub fn emit(&self, name: &'static str, data: impl Serialize) {
        let data = serde_json::to_value(data).unwrap_or(Value::Null);
        let _ = self.events.send(Event { name, data });
    }

    pub fn error(&self, msg: impl std::fmt::Display) {
        tracing::warn!("{msg}");
        self.emit("error", json!({ "message": msg.to_string() }));
    }

    pub fn status(&self) -> Value {
        let device: DeviceInfo = self.camera.info.borrow().clone();
        let caps = self.caps.lock().unwrap().clone();
        let settings = self.settings.lock().unwrap().clone();
        let active = settings
            .active_project
            .clone()
            .filter(|id| self.store.get(id).is_some());
        json!({
            "version": env!("CARGO_PKG_VERSION"),
            "device": device,
            "worker": caps,
            "active_project": active,
            "calibrated": self.store.calibration_path().exists(),
            "storage": self.store.storage(),
            "settings": settings_view(&settings),
        })
    }

    pub fn emit_status(&self) {
        self.emit("status", self.status());
    }

    pub fn save_settings(&self) -> Result<()> {
        let _w = self.settings_write.lock().unwrap();
        let s = self.settings.lock().unwrap().clone();
        store::write_atomic(
            &self.store.root.join("settings.json"),
            &serde_json::to_vec_pretty(&s)?,
        )?;
        self.preview
            .motion_wanted
            .store(s.auto_capture, std::sync::atomic::Ordering::SeqCst);
        Ok(())
    }

    pub fn active_project(&self) -> Option<String> {
        let id = self.settings.lock().unwrap().active_project.clone()?;
        self.store.get(&id).map(|_| id)
    }

    pub fn set_active(&self, id: Option<String>) -> Result<()> {
        if let Some(id) = &id {
            if self.store.get(id).is_none() {
                bail!("project not found");
            }
        }
        self.settings.lock().unwrap().active_project = id;
        self.save_settings()?;
        self.emit_status();
        Ok(())
    }

    /// Active project, creating one when there is none (so the pedal always works).
    pub fn ensure_active(&self) -> Result<String> {
        let _one = self.active_lock.lock().unwrap();
        if let Some(id) = self.active_project() {
            return Ok(id);
        }
        let name = now_local()
            .format(time::macros::format_description!(
                "Scan [year]-[month]-[day] [hour]:[minute]"
            ))
            .unwrap_or_else(|_| "Scan".into());
        let profile = self.settings.lock().unwrap().default_profile.clone();
        let p = self.store.create(name, profile)?;
        self.emit("project", p.view_list());
        self.set_active(Some(p.id.clone()))?;
        Ok(p.id)
    }

    // -----------------------------------------------------------------------------------------
    // capture

    pub async fn capture(
        self: &Arc<Self>,
        project: &str,
        source: &str,
        replace: Option<String>,
        after: Option<String>,
    ) -> Result<String> {
        let proj = self
            .store
            .get(project)
            .ok_or_else(|| anyhow!("project not found"))?;
        if !self.camera.info.borrow().connected {
            bail!("no scanner connected");
        }
        for (id, what) in [
            (&replace, "page to replace"),
            (&after, "page to insert after"),
        ] {
            if let Some(id) = id {
                if !proj.pages.iter().any(|p| &p.id == id) {
                    bail!("{what} not found");
                }
            }
        }
        // one capture at a time: a second trigger waits and takes the next frame
        let _guard = self.capture_lock.lock().await;
        self.emit(
            "trigger",
            json!({ "source": source, "project": project, "replace": replace }),
        );

        let settle = Duration::from_millis(self.settings.lock().unwrap().settle_ms.min(3000));
        let seq = self.camera.latest().map(|f| f.seq).unwrap_or(0);
        tokio::time::sleep(settle).await;
        // first frame that started after the settle time
        let base = self.camera.latest().map(|f| f.seq).unwrap_or(seq);
        let frame = self
            .camera
            .next_frame(base, Duration::from_secs(5))
            .await
            .ok_or_else(|| anyhow!("no frame from the scanner"))?;

        let shot = store::new_id();
        let dir = self.store.project_dir(project);
        store::write_atomic(&dir.join("raw").join(format!("{shot}.jpg")), &frame.jpeg)
            .context("save raw shot")?;
        *self.last_capture.lock().unwrap() = Some(Instant::now());

        let sides: Vec<Option<Side>> = match proj.profile.layout {
            store::Layout::Single => vec![None],
            store::Layout::Spread => vec![Some(Side::Left), Some(Side::Right)],
        };
        let new_pages: Vec<Page> = sides
            .into_iter()
            .map(|side| Page {
                id: store::new_id(),
                shot: shot.clone(),
                side,
                created: store::now(),
                state: PageState::Processing,
                error: None,
                rotation: 0,
                corners: None,
                profile: None,
                width: 0,
                height: 0,
                file: None,
                rev: 0,
                sharpness: None,
                blur: None,
                warnings: vec![],
            })
            .collect();

        let (proj, (index, removed)) = self.store.update(project, |p| {
            let mut removed = Vec::new();
            let mut index = p.pages.len();
            if let Some(rid) = &replace {
                let old_shot = p
                    .pages
                    .iter()
                    .find(|x| &x.id == rid)
                    .map(|x| x.shot.clone())
                    .ok_or_else(|| anyhow!("page to replace not found"))?;
                index = p.pages.iter().position(|x| x.shot == old_shot).unwrap();
                removed = p
                    .pages
                    .iter()
                    .filter(|x| x.shot == old_shot)
                    .cloned()
                    .collect();
                p.pages.retain(|x| x.shot != old_shot);
            } else if let Some(aid) = &after {
                index = p
                    .pages
                    .iter()
                    .position(|x| &x.id == aid)
                    .map(|i| i + 1)
                    .unwrap_or(p.pages.len());
            }
            for (k, pg) in new_pages.iter().enumerate() {
                p.pages.insert(index + k, pg.clone());
            }
            Ok((index, removed))
        })?;

        for r in &removed {
            self.remove_page_files(project, r, &proj);
            self.emit("page_deleted", json!({ "project": project, "page": r.id }));
        }
        for (k, pg) in new_pages.iter().enumerate() {
            self.emit(
                "page",
                json!({ "project": project, "page": pg.view(project), "index": index + k }),
            );
        }
        self.emit("project", proj.view_list());
        // the shot before the new one, to notice "page not turned" / double captures
        let previous = index
            .checked_sub(1)
            .and_then(|i| proj.pages.get(i))
            .map(|p| p.shot.clone());
        for pg in new_pages {
            self.spawn_process(project.to_string(), pg.id);
        }
        if let Some(prev) = previous {
            self.spawn_duplicate_check(project.to_string(), prev, shot.clone(), frame.jpeg.clone());
        }
        Ok(shot)
    }

    fn spawn_duplicate_check(
        self: &Arc<Self>,
        project: String,
        prev: String,
        shot: String,
        jpeg: bytes::Bytes,
    ) {
        let app = self.clone();
        tokio::spawn(async move {
            let raw_prev = app
                .store
                .project_dir(&project)
                .join("raw")
                .join(format!("{prev}.jpg"));
            let score = tokio::task::spawn_blocking(move || -> Result<f32> {
                let a = similarity::signature(&std::fs::read(raw_prev)?)?;
                let b = similarity::signature(&jpeg)?;
                Ok(similarity::similarity(&a, &b))
            })
            .await;
            let score = match score {
                Ok(Ok(s)) => s,
                Ok(Err(e)) => return tracing::debug!("duplicate check: {e:#}"),
                Err(e) => return tracing::debug!("duplicate check: {e}"),
            };
            tracing::debug!(shot, prev, score, "similarity to previous shot");
            if score < similarity::DUPLICATE_THRESHOLD {
                return;
            }
            app.add_warning(&project, |p| p.shot == shot, "duplicate");
        });
    }

    /// Add a warning to matching pages; emits `page_updated` and one `warning` event.
    fn add_warning(&self, project: &str, matches: impl Fn(&Page) -> bool, kind: &str) {
        let Ok((proj, changed)) = self.store.update(project, |p| {
            let mut changed = Vec::new();
            for pg in p.pages.iter_mut().filter(|pg| matches(pg)) {
                if !pg.warnings.iter().any(|w| w == kind) {
                    pg.warnings.push(kind.to_string());
                    changed.push(pg.id.clone());
                }
            }
            Ok(changed)
        }) else {
            return;
        };
        for id in &changed {
            if let Some(pg) = proj.pages.iter().find(|p| &p.id == id) {
                self.emit(
                    "page_updated",
                    json!({ "project": project, "page": pg.view(project) }),
                );
            }
        }
        if let Some(first) = changed.first() {
            let index = proj.pages.iter().position(|p| &p.id == first);
            self.emit(
                "warning",
                json!({ "project": project, "page": first, "index": index, "kind": kind }),
            );
        }
    }

    fn remove_page_files(&self, project: &str, page: &Page, proj_after: &Project) {
        let dir = self.store.project_dir(project);
        if let Some(f) = &page.file {
            std::fs::remove_file(dir.join("pages").join(f)).ok();
        }
        std::fs::remove_file(dir.join("thumbs").join(format!("{}.jpg", page.id))).ok();
        std::fs::remove_file(dir.join("pages").join(format!("{}.corners.json", page.id))).ok();
        if !proj_after.pages.iter().any(|p| p.shot == page.shot) {
            std::fs::remove_file(dir.join("raw").join(format!("{}.jpg", page.shot))).ok();
        }
    }

    pub fn delete_page(&self, project: &str, page: &str) -> Result<()> {
        let (proj, removed) = self.store.update(project, |p| {
            let i = p
                .pages
                .iter()
                .position(|x| x.id == page)
                .ok_or_else(|| anyhow!("page not found"))?;
            Ok(p.pages.remove(i))
        })?;
        self.remove_page_files(project, &removed, &proj);
        self.emit("page_deleted", json!({ "project": project, "page": page }));
        self.emit("project", proj.view_list());
        Ok(())
    }

    /// Process a shot again as one page or as a spread (fixes a wrong Page/Book choice): the
    /// shot's pages are replaced in place by 1 or 2 new pages. Returns the new pages.
    pub fn set_shot_layout(
        self: &Arc<Self>,
        project: &str,
        page: &str,
        layout: store::Layout,
    ) -> Result<Vec<Page>> {
        let sides: Vec<Option<Side>> = match layout {
            store::Layout::Single => vec![None],
            store::Layout::Spread => vec![Some(Side::Left), Some(Side::Right)],
        };
        let (proj, (index, removed, new_pages)) = self.store.update(project, |p| {
            let old = p
                .pages
                .iter()
                .find(|x| x.id == page)
                .cloned()
                .ok_or_else(|| anyhow!("page not found"))?;
            let index = p.pages.iter().position(|x| x.shot == old.shot).unwrap();
            let removed: Vec<Page> = p
                .pages
                .iter()
                .filter(|x| x.shot == old.shot)
                .cloned()
                .collect();
            p.pages.retain(|x| x.shot != old.shot);
            let new_pages: Vec<Page> = sides
                .iter()
                .map(|side| Page {
                    id: store::new_id(),
                    side: side.clone(),
                    state: PageState::Processing,
                    error: None,
                    rotation: 0,
                    corners: None,
                    width: 0,
                    height: 0,
                    file: None,
                    rev: 0,
                    sharpness: None,
                    blur: None,
                    warnings: vec![],
                    ..old.clone()
                })
                .collect();
            for (k, pg) in new_pages.iter().enumerate() {
                p.pages.insert(index + k, pg.clone());
            }
            Ok((index, removed, new_pages))
        })?;
        for r in &removed {
            // the raw shot stays: the new pages use it
            let dir = self.store.project_dir(project);
            if let Some(f) = &r.file {
                std::fs::remove_file(dir.join("pages").join(f)).ok();
            }
            std::fs::remove_file(dir.join("thumbs").join(format!("{}.jpg", r.id))).ok();
            std::fs::remove_file(dir.join("pages").join(format!("{}.corners.json", r.id))).ok();
            self.emit("page_deleted", json!({ "project": project, "page": r.id }));
        }
        for (k, pg) in new_pages.iter().enumerate() {
            self.emit(
                "page",
                json!({ "project": project, "page": pg.view(project), "index": index + k }),
            );
            self.spawn_process(project.to_string(), pg.id.clone());
        }
        self.emit("project", proj.view_list());
        Ok(new_pages)
    }

    /// Mark a page as processing and run the worker in the background.
    pub fn spawn_process(self: &Arc<Self>, project: String, page: String) {
        let app = self.clone();
        let (run, lock) = {
            let mut runs = self.runs.lock().unwrap();
            let e = runs.entry(page.clone()).or_default();
            e.0 += 1;
            (e.0, e.1.clone())
        };
        tokio::spawn(async move {
            // runs of one page never overlap, and a run that was superseded while it waited
            // is skipped: rotating 90° then 180° quickly must end with the 180° result
            let _one = lock.lock().await;
            if !app.is_latest_run(&page, run) {
                return;
            }
            if let Err(e) = app.process(&project, &page).await {
                if !app.is_latest_run(&page, run) {
                    return;
                }
                let msg = format!("{e:#}");
                tracing::warn!(project, page, "processing failed: {msg}");
                if let Ok((proj, _)) = app.store.update(&project, |p| {
                    let pg = p.page_mut(&page)?;
                    pg.state = PageState::Error;
                    pg.error = Some(msg.clone());
                    Ok(())
                }) {
                    if let Some(pg) = proj.pages.iter().find(|p| p.id == page) {
                        app.emit(
                            "page_updated",
                            json!({ "project": project, "page": pg.view(&project) }),
                        );
                    }
                }
            }
        });
    }

    fn is_latest_run(&self, page: &str, run: u64) -> bool {
        self.runs.lock().unwrap().get(page).map(|e| e.0) == Some(run)
    }

    async fn process(&self, project: &str, page_id: &str) -> Result<()> {
        let (proj, page) = self.store.update(project, |p| {
            let profile = p.profile.clone();
            let pg = p.page_mut(page_id)?;
            pg.state = PageState::Processing;
            pg.error = None;
            Ok((pg.clone(), profile))
        })?;
        let (page, project_profile) = page;
        if let Some(pg) = proj.pages.iter().find(|p| p.id == page_id) {
            self.emit(
                "page_updated",
                json!({ "project": project, "page": pg.view(project) }),
            );
        }
        let mut profile = page.profile.clone().unwrap_or(project_profile);
        // the layout is fixed per shot at capture time: a single page stays single and the
        // halves of a spread stay halves, even if the project layout changes later
        profile.layout = if page.side.is_some() {
            store::Layout::Spread
        } else {
            store::Layout::Single
        };
        let dir = self.store.project_dir(project);
        let raw = dir.join("raw").join(format!("{}.jpg", page.shot));
        let work = dir.join("pages").join(format!(".work-{}", store::new_id()));
        std::fs::create_dir_all(&work)?;
        let calib = self.store.calibration_path();
        let result = self
            .worker
            .process(ProcessJob {
                input: &raw,
                output_dir: &work,
                name: &page.id,
                profile: &profile,
                flatfield: (profile.flatfield && calib.exists()).then_some(calib.as_path()),
                corners: page.corners,
                side: page.side.as_ref(),
                rotation: page.rotation,
            })
            .await;
        let out = match result {
            Ok(o) => o,
            Err(e) => {
                std::fs::remove_dir_all(&work).ok();
                return Err(e);
            }
        };
        let ext = out
            .image
            .extension()
            .and_then(|e| e.to_str())
            .unwrap_or("jpg")
            .to_string();
        let file = format!("{}.{ext}", page.id);
        let still_there = self
            .store
            .get(project)
            .is_some_and(|p| p.pages.iter().any(|x| x.id == page_id));
        if !still_there {
            // deleted or replaced while it was processed: drop the result
            std::fs::remove_dir_all(&work).ok();
            return Ok(());
        }
        let page_path = dir.join("pages").join(&file);
        let thumb_path = dir.join("thumbs").join(format!("{}.jpg", page.id));
        let moved = std::fs::rename(&out.image, &page_path)
            .context("move page")
            .and_then(|_| std::fs::rename(&out.thumb, &thumb_path).context("move thumb"));
        std::fs::remove_dir_all(&work).ok();
        moved?;

        let shot_layout = if page.side.is_some() {
            "spread"
        } else {
            "single"
        };
        let layout_wrong = out.layout_hint.as_deref().is_some_and(|h| h != shot_layout);
        let updated = self.store.update(project, |p| {
            let blurry = match out.blur {
                Some(b) => b >= BLUR_THRESHOLD,
                // older workers: relative sharpness
                None => out
                    .sharpness
                    .map(|s| is_blurry(s, &p.pages))
                    .unwrap_or(false),
            };
            // "this shot looks like a single page / a spread": both halves of a shot share it
            let mut layout_new = false;
            for pg in p.pages.iter_mut().filter(|x| x.shot == page.shot) {
                let had = pg.warnings.iter().any(|w| w == "layout");
                if layout_wrong && !had {
                    pg.warnings.push("layout".into());
                    layout_new = true;
                } else if !layout_wrong && had {
                    pg.warnings.retain(|w| w != "layout");
                }
            }
            let pg = p.page_mut(page_id)?;
            pg.sharpness = out.sharpness;
            pg.blur = out.blur;
            let had = pg.warnings.iter().any(|w| w == "blurry");
            pg.warnings.retain(|w| w != "blurry");
            if blurry {
                pg.warnings.push("blurry".into());
            }
            let old = pg.file.replace(file.clone());
            pg.state = PageState::Ready;
            pg.error = None;
            pg.width = out.width;
            pg.height = out.height;
            pg.rev += 1;
            Ok((old, blurry && !had, layout_new))
        });
        let (proj, (old_file, newly_blurry, layout_new)) = match updated {
            Ok(v) => v,
            Err(e) => {
                // the page vanished between the check above and now
                std::fs::remove_file(&page_path).ok();
                std::fs::remove_file(&thumb_path).ok();
                return Err(e);
            }
        };
        if let Some(old) = old_file.filter(|o| o != &file) {
            std::fs::remove_file(dir.join("pages").join(old)).ok();
        }
        // detected corners are reported to clients but not stored as a manual override
        if let Some(pg) = proj.pages.iter().find(|p| p.id == page_id) {
            let mut v = serde_json::to_value(pg.view(project))?;
            if pg.corners.is_none() {
                if let Some(c) = out.corners {
                    v["detected_corners"] = json!(c);
                    self.remember_detected(project, page_id, c);
                }
            }
            self.emit("page_updated", json!({ "project": project, "page": v }));
        }
        self.emit("project", proj.view_list());
        // one warning per shot is enough (left and right half share the raw)
        let shot = proj
            .pages
            .iter()
            .find(|p| p.id == page_id)
            .map(|p| p.shot.clone());
        let first_of_shot = shot
            .as_ref()
            .and_then(|s| proj.pages.iter().find(|p| &p.shot == s))
            .map(|p| p.id == page_id)
            .unwrap_or(true);
        let index = proj.pages.iter().position(|p| p.id == page_id);
        if newly_blurry && first_of_shot {
            self.emit(
                "warning",
                json!({ "project": project, "page": page_id, "index": index, "kind": "blurry" }),
            );
        }
        if layout_new {
            // the other half of the shot changed too (warning added above)
            for pg in proj
                .pages
                .iter()
                .filter(|p| p.shot == page.shot && p.id != page_id)
            {
                self.emit(
                    "page_updated",
                    json!({ "project": project, "page": pg.view(project) }),
                );
            }
            self.emit(
                "warning",
                json!({ "project": project, "page": page_id, "index": index, "kind": "layout",
                        "hint": out.layout_hint }),
            );
        }
        Ok(())
    }

    fn remember_detected(&self, project: &str, page: &str, corners: [[f32; 2]; 4]) {
        let dir = self.store.project_dir(project).join("pages");
        let _ = std::fs::write(
            dir.join(format!("{page}.corners.json")),
            serde_json::to_vec(&corners).unwrap_or_default(),
        );
    }

    pub fn detected_corners(&self, project: &str, page: &str) -> Option<[[f32; 2]; 4]> {
        let f = self
            .store
            .project_dir(project)
            .join("pages")
            .join(format!("{page}.corners.json"));
        serde_json::from_slice(&std::fs::read(f).ok()?).ok()
    }

    /// Re-run every page that uses the project profile (after a profile change).
    pub fn reprocess_all(self: &Arc<Self>, project: &str, only_inherited: bool) {
        if let Some(p) = self.store.get(project) {
            for pg in p.pages {
                if !only_inherited || pg.profile.is_none() {
                    self.spawn_process(project.to_string(), pg.id);
                }
            }
        }
    }

    // -----------------------------------------------------------------------------------------
    // device

    pub async fn focus(&self) -> Result<u8> {
        let (tx, rx) = oneshot::channel();
        self.camera
            .cmd
            .send(crate::device::DeviceCmd::Focus(tx))
            .await
            .map_err(|_| anyhow!("camera thread gone"))?;
        tokio::time::timeout(Duration::from_secs(8), rx)
            .await
            .map_err(|_| anyhow!("autofocus timed out"))??
    }

    pub async fn calibrate(&self) -> Result<()> {
        let seq = self
            .camera
            .latest()
            .map(|f| f.seq)
            .ok_or_else(|| anyhow!("no scanner connected"))?;
        let f = self
            .camera
            .next_frame(seq, Duration::from_secs(5))
            .await
            .ok_or_else(|| anyhow!("no frame from the scanner"))?;
        store::write_atomic(&self.store.calibration_path(), &f.jpeg)?;
        self.emit_status();
        Ok(())
    }

    // -----------------------------------------------------------------------------------------
    // export

    pub fn start_export(self: &Arc<Self>, project: &str, req: ExportRequest) -> Result<String> {
        let proj = self
            .store
            .get(project)
            .ok_or_else(|| anyhow!("project not found"))?;
        if proj.pages.is_empty() {
            bail!("project has no pages");
        }
        if proj.pages.iter().any(|p| p.state != PageState::Ready) {
            bail!("some pages are still processing or failed");
        }
        if req.format != "pdf" && req.format != "zip" {
            bail!("unknown export format (use pdf or zip)");
        }
        if req.format == "pdf" && req.ocr {
            let caps = self.caps.lock().unwrap();
            if !caps.ocr {
                bail!("OCR is not available (install ocrmypdf and tesseract)");
            }
            if let Some(l) = req
                .languages
                .iter()
                .find(|l| !caps.ocr_languages.contains(l))
            {
                bail!("OCR language '{l}' is not installed");
            }
        }
        self.prune_exports();
        let job = store::new_id();
        let safe_name: String = proj
            .name
            .chars()
            .map(|c| {
                if c.is_alphanumeric() || c == '-' || c == '_' || c == ' ' {
                    c
                } else {
                    '_'
                }
            })
            .collect::<String>()
            .trim()
            .to_string();
        let ext = if req.format == "pdf" { "pdf" } else { "zip" };
        let filename = format!(
            "{}.{ext}",
            if safe_name.is_empty() {
                "folio"
            } else {
                &safe_name
            }
        );
        let j = ExportJob {
            job: job.clone(),
            project: project.into(),
            state: "running",
            progress: 0.0,
            download: None,
            error: None,
            file: None,
            filename,
            finished: None,
        };
        self.exports.lock().unwrap().insert(job.clone(), j.clone());
        self.emit("export", &j);
        let app = self.clone();
        let jid = job.clone();
        tokio::spawn(async move {
            let res = app.run_export(&jid, &proj, &req).await;
            let mut exports = app.exports.lock().unwrap();
            if let Some(j) = exports.get_mut(&jid) {
                match res {
                    Ok(file) => {
                        j.state = "done";
                        j.progress = 1.0;
                        j.file = Some(file);
                        j.download = Some(format!("/api/exports/{jid}/download"));
                    }
                    Err(e) => {
                        j.state = "error";
                        j.error = Some(format!("{e:#}"));
                        for ext in ["pdf", "zip", "pages.json", "pdf.ocr.tmp.pdf"] {
                            let f = app.store.root.join("exports").join(format!("{jid}.{ext}"));
                            std::fs::remove_file(f).ok();
                        }
                    }
                }
                j.finished = Some(Instant::now());
                let _ = app.events.send(Event {
                    name: "export",
                    data: serde_json::to_value(&*j).unwrap(),
                });
            }
        });
        Ok(job)
    }

    /// Forget finished exports older than [`EXPORT_TTL`] and delete their files.
    fn prune_exports(&self) {
        self.exports.lock().unwrap().retain(|_, j| {
            let keep = j.finished.is_none_or(|t| t.elapsed() < EXPORT_TTL);
            if !keep {
                if let Some(f) = &j.file {
                    std::fs::remove_file(f).ok();
                }
            }
            keep
        });
    }

    async fn run_export(
        self: &Arc<Self>,
        job: &str,
        proj: &Project,
        req: &ExportRequest,
    ) -> Result<PathBuf> {
        let dir = self.store.root.join("exports");
        std::fs::create_dir_all(&dir)?;
        let pdir = self.store.project_dir(&proj.id);
        let pages: Vec<PathBuf> = proj
            .pages
            .iter()
            .filter_map(|p| p.file.as_ref().map(|f| pdir.join("pages").join(f)))
            .collect();
        let progress = |p: f32| {
            let mut ex = self.exports.lock().unwrap();
            if let Some(j) = ex.get_mut(job) {
                j.progress = p.clamp(0.0, 0.99);
                let _ = self.events.send(Event {
                    name: "export",
                    data: serde_json::to_value(&*j).unwrap(),
                });
            }
        };
        if req.format == "pdf" {
            let out = dir.join(format!("{job}.pdf"));
            let langs = req.ocr.then(|| req.languages.clone());
            self.worker
                .export_pdf(&pages, &out, &proj.name, langs.as_deref(), progress)
                .await?;
            Ok(out)
        } else if req.format == "zip" {
            let out = dir.join(format!("{job}.zip"));
            let proj = proj.clone();
            let include_raw = req.raw;
            let out2 = out.clone();
            let job_id = job.to_string();
            let app = self.clone();
            tokio::task::spawn_blocking(move || {
                write_zip(&out2, &proj, &pdir, include_raw, |p| {
                    let mut ex = app.exports.lock().unwrap();
                    if let Some(j) = ex.get_mut(&job_id) {
                        j.progress = p.clamp(0.0, 0.99);
                        let _ = app.events.send(Event {
                            name: "export",
                            data: serde_json::to_value(&*j).unwrap(),
                        });
                    }
                })
            })
            .await??;
            Ok(out)
        } else {
            bail!("unknown export format");
        }
    }
}

fn write_zip(
    out: &std::path::Path,
    proj: &Project,
    pdir: &std::path::Path,
    include_raw: bool,
    progress: impl Fn(f32),
) -> Result<()> {
    use std::io::Write;
    let f = std::fs::File::create(out)?;
    let mut z = zip::ZipWriter::new(f);
    // images are already compressed: store them
    let now = now_local();
    let mtime = zip::DateTime::from_date_and_time(
        now.year() as u16,
        now.month() as u8,
        now.day(),
        now.hour(),
        now.minute(),
        now.second(),
    )
    .unwrap_or_default();
    let stored = zip::write::SimpleFileOptions::default()
        .compression_method(zip::CompressionMethod::Stored)
        .last_modified_time(mtime);
    let deflate = zip::write::SimpleFileOptions::default().last_modified_time(mtime);
    let total = proj.pages.len().max(1) as f32;
    let mut book_pages = Vec::new();
    for (i, p) in proj.pages.iter().enumerate() {
        let Some(file) = &p.file else { continue };
        let ext = file.rsplit('.').next().unwrap_or("jpg");
        let name = format!("{:04}.{ext}", i + 1);
        z.start_file(&name, stored)?;
        z.write_all(&std::fs::read(pdir.join("pages").join(file))?)?;
        book_pages.push(json!({
            "file": name, "id": p.id, "shot": p.shot, "side": p.side, "rotation": p.rotation,
            "width": p.width, "height": p.height, "raw": include_raw.then(|| format!("raw/{}.jpg", p.shot)),
        }));
        progress((i + 1) as f32 / total * if include_raw { 0.5 } else { 1.0 });
    }
    if include_raw {
        let mut seen = std::collections::HashSet::new();
        for (i, p) in proj.pages.iter().enumerate() {
            if seen.insert(p.shot.clone()) {
                z.start_file(format!("raw/{}.jpg", p.shot), stored)?;
                z.write_all(&std::fs::read(
                    pdir.join("raw").join(format!("{}.jpg", p.shot)),
                )?)?;
            }
            progress(0.5 + (i + 1) as f32 / total * 0.5);
        }
    }
    z.start_file("book.json", deflate)?;
    let book = json!({
        "format": "folio-book/1",
        "name": proj.name, "created": proj.created, "profile": proj.profile,
        "generator": format!("folio {}", env!("CARGO_PKG_VERSION")),
        "pages": book_pages,
    });
    z.write_all(&serde_json::to_vec_pretty(&book)?)?;
    z.finish()?;
    Ok(())
}

#[derive(Debug, Clone, Deserialize)]
pub struct ExportRequest {
    pub format: String,
    #[serde(default)]
    pub ocr: bool,
    #[serde(default)]
    pub languages: Vec<String>,
    #[serde(default)]
    pub raw: bool,
}

/// `blur` (0..1 from the worker) at or above this means the shot is blurry.
/// Calibrated on three real books (10 of 12 blurry pages caught, 2 false alarms on
/// large-print/photo pages), see docs/processing.md.
pub const BLUR_THRESHOLD: f32 = 0.7;

/// Fallback for workers without `blur`: a shot is blurry when it is far below the project's typical sharpness (the worker measures
/// inside the page region). Measured on a dense multi-column book: blurry shot 92–144, median 10,585, photo/ad pages
/// 1,100–2,500, a nearly blank divider page 167. Without enough history only extreme cases count.
pub fn is_blurry(sharpness: f32, pages: &[Page]) -> bool {
    let mut known: Vec<f32> = pages.iter().filter_map(|p| p.sharpness).collect();
    if known.len() < 4 {
        return sharpness < 100.0;
    }
    known.sort_by(|a, b| a.partial_cmp(b).unwrap());
    sharpness < known[known.len() / 2] * 0.03
}

pub fn settings_view(s: &Settings) -> Value {
    json!({
        "auto_capture": s.auto_capture,
        "auto_sensitivity": s.auto_sensitivity,
        "settle_ms": s.settle_ms,
        "default_profile": s.default_profile,
    })
}

// ---------------------------------------------------------------------------------------------
// background tasks

/// Pedal presses -> capture into the active project.
pub fn spawn_pedal(app: Shared) {
    tokio::spawn(async move {
        let mut rx = app.camera.events.subscribe();
        loop {
            match rx.recv().await {
                Ok(DeviceEvent::Pedal) => {
                    let app = app.clone();
                    tokio::spawn(async move {
                        let r = async {
                            let id = app.ensure_active()?;
                            app.capture(&id, "pedal", None, None).await
                        }
                        .await;
                        if let Err(e) = r {
                            app.error(format!("Capture failed: {e:#}"));
                        }
                    });
                }
                Err(broadcast::error::RecvError::Lagged(_)) => {}
                Err(_) => return,
            }
        }
    });
}

/// Forward device info changes as status events.
pub fn spawn_status(app: Shared) {
    tokio::spawn(async move {
        let mut info = app.camera.info.clone();
        let mut last_connected = None;
        let mut last_emit = Instant::now() - Duration::from_secs(60);
        while info.changed().await.is_ok() {
            let connected = info.borrow().connected;
            // connection changes immediately, fps updates at most every 10 s
            if last_connected != Some(connected) || last_emit.elapsed() > Duration::from_secs(10) {
                last_connected = Some(connected);
                last_emit = Instant::now();
                app.emit_status();
            }
        }
    });
}

/// Auto-capture: after a page turn (motion) the scene must be still for a moment.
pub fn spawn_auto_capture(app: Shared) {
    tokio::spawn(async move {
        let mut frames = app.preview.frames.clone();
        let mut moved = false;
        let mut still_since: Option<Instant> = None;
        let mut last_motion_event = Instant::now();
        let mut level_smooth = 0.0f32;
        loop {
            if frames.changed().await.is_err() {
                return;
            }
            let (enabled, sens) = {
                let s = app.settings.lock().unwrap();
                (s.auto_capture, s.auto_sensitivity.clamp(0.0, 1.0))
            };
            if !enabled {
                moved = false;
                still_since = None;
                continue;
            }
            let Some(f) = frames.borrow_and_update().clone() else {
                continue;
            };
            // sensitivity 0..1 -> threshold 0.06..0.01 mean abs difference
            let thr = 0.06 - 0.05 * sens;
            level_smooth = level_smooth * 0.5 + f.motion * 0.5;
            let stable = level_smooth < thr * 0.5;
            if level_smooth > thr {
                moved = true;
                still_since = None;
            } else if stable {
                still_since.get_or_insert_with(Instant::now);
            }
            if last_motion_event.elapsed() > Duration::from_millis(250) {
                last_motion_event = Instant::now();
                app.emit(
                    "motion",
                    json!({ "level": (level_smooth / thr).min(1.0), "stable": stable }),
                );
            }
            let recent_capture = app
                .last_capture
                .lock()
                .unwrap()
                .map(|t| t.elapsed() < Duration::from_millis(1500))
                .unwrap_or(false);
            if moved
                && !recent_capture
                && still_since
                    .map(|t| t.elapsed() >= Duration::from_millis(700))
                    .unwrap_or(false)
            {
                moved = false;
                still_since = None;
                let app2 = app.clone();
                tokio::spawn(async move {
                    let r = async {
                        let id = app2.ensure_active()?;
                        app2.capture(&id, "auto", None, None).await
                    }
                    .await;
                    if let Err(e) = r {
                        app2.error(format!("Auto capture failed: {e:#}"));
                    }
                });
            }
        }
    });
}

/// Retry pages that were interrupted by a restart.
pub fn resume_interrupted(app: &Shared) {
    for p in app.store.list() {
        // half-finished worker output of a crash
        if let Ok(rd) = std::fs::read_dir(app.store.project_dir(&p.id).join("pages")) {
            for e in rd.flatten() {
                if e.file_name().to_string_lossy().starts_with(".work-") {
                    std::fs::remove_dir_all(e.path()).ok();
                }
            }
        }
        for pg in &p.pages {
            if pg.state == PageState::Error && pg.error.as_deref() == Some("interrupted") {
                app.spawn_process(p.id.clone(), pg.id.clone());
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn page(sharpness: f32) -> Page {
        Page {
            id: store::new_id(),
            shot: store::new_id(),
            side: None,
            created: store::now(),
            state: PageState::Ready,
            error: None,
            rotation: 0,
            corners: None,
            profile: None,
            width: 0,
            height: 0,
            file: None,
            rev: 1,
            sharpness: Some(sharpness),
            blur: None,
            warnings: vec![],
        }
    }

    #[test]
    fn blurry_thresholds_match_the_real_book() {
        // values measured on a real 82-spread scan
        let pages: Vec<Page> = [10585.0, 12000.0, 1167.0, 2500.0, 9000.0, 11000.0]
            .iter()
            .map(|&s| page(s))
            .collect();
        assert!(is_blurry(92.0, &pages));
        assert!(is_blurry(144.0, &pages));
        assert!(!is_blurry(1167.0, &pages)); // photo/ad page: sharp
        assert!(is_blurry(80.0, &[])); // extreme blur without history
        assert!(!is_blurry(167.0, &[])); // blank page must not alarm on its own
    }
}
