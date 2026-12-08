//! Projects on disk.
//!
//! ```text
//! <data>/projects/<project>/project.json   metadata + page list (atomic writes)
//! <data>/projects/<project>/raw/<shot>.jpg  untouched camera JPEG (archival master)
//! <data>/projects/<project>/pages/<page>.{jpg,png}
//! <data>/projects/<project>/thumbs/<page>.jpg
//! <data>/calibration.jpg                    flat-field shot of the empty mat
//! <data>/settings.json
//! ```
//! Raw shots are written before anything else happens, so a crash never loses a capture.

use anyhow::{anyhow, bail, Context, Result};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "lowercase")]
pub enum ColorMode {
    Color,
    Gray,
    Bw,
    Original,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "lowercase")]
pub enum Layout {
    Single,
    Spread,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Profile {
    pub color: ColorMode,
    pub layout: Layout,
    pub crop: bool,
    pub deskew: bool,
    pub flatfield: bool,
}

impl Default for Profile {
    fn default() -> Self {
        Profile {
            color: ColorMode::Color,
            layout: Layout::Single,
            crop: true,
            deskew: true,
            flatfield: true,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "lowercase")]
pub enum PageState {
    Processing,
    Ready,
    Error,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "lowercase")]
pub enum Side {
    Left,
    Right,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Page {
    pub id: String,
    pub shot: String,
    pub side: Option<Side>,
    pub created: String,
    pub state: PageState,
    pub error: Option<String>,
    pub rotation: u16,
    pub corners: Option<[[f32; 2]; 4]>,
    pub profile: Option<Profile>,
    pub width: u32,
    pub height: u32,
    /// file name inside pages/ (e.g. "abc.png"); None while processing for the first time
    pub file: Option<String>,
    pub rev: u32,
    /// sharpness of the raw shot (variance of Laplacian, see docs/processing.md)
    #[serde(default)]
    pub sharpness: Option<f32>,
    /// 0..1 blur estimate of the worker (1 = very blurry), see docs/processing.md
    #[serde(default)]
    pub blur: Option<f32>,
    /// things the user should look at: "blurry", "duplicate", "layout"
    #[serde(default)]
    pub warnings: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Project {
    pub id: String,
    pub name: String,
    pub created: String,
    pub updated: String,
    pub profile: Profile,
    pub pages: Vec<Page>,
}

/// Page as sent to clients (adds URLs).
#[derive(Debug, Clone, Serialize)]
pub struct PageView {
    #[serde(flatten)]
    pub page: Page,
    pub raw: String,
    pub image: Option<String>,
    pub thumb: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct ProjectView {
    pub id: String,
    pub name: String,
    pub created: String,
    pub updated: String,
    pub profile: Profile,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pages: Option<Vec<PageView>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub page_count: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cover: Option<Option<String>>,
}

impl Page {
    pub fn view(&self, project: &str) -> PageView {
        let base = format!("/files/{project}");
        PageView {
            raw: format!("{base}/raw/{}.jpg", self.shot),
            image: self
                .file
                .as_ref()
                .map(|f| format!("{base}/pages/{f}?v={}", self.rev)),
            thumb: self
                .file
                .as_ref()
                .map(|_| format!("{base}/thumbs/{}.jpg?v={}", self.id, self.rev)),
            page: self.clone(),
        }
    }
}

impl Project {
    pub fn view_full(&self) -> ProjectView {
        ProjectView {
            id: self.id.clone(),
            name: self.name.clone(),
            created: self.created.clone(),
            updated: self.updated.clone(),
            profile: self.profile.clone(),
            pages: Some(self.pages.iter().map(|p| p.view(&self.id)).collect()),
            page_count: None,
            cover: None,
        }
    }
    pub fn view_list(&self) -> ProjectView {
        let cover = self
            .pages
            .iter()
            .find(|p| p.file.is_some())
            .map(|p| p.view(&self.id).thumb.unwrap_or_default());
        ProjectView {
            id: self.id.clone(),
            name: self.name.clone(),
            created: self.created.clone(),
            updated: self.updated.clone(),
            profile: self.profile.clone(),
            pages: None,
            page_count: Some(self.pages.len()),
            cover: Some(cover),
        }
    }
    pub fn page_mut(&mut self, id: &str) -> Result<&mut Page> {
        self.pages
            .iter_mut()
            .find(|p| p.id == id)
            .ok_or_else(|| anyhow!("page not found"))
    }
}

pub struct Store {
    pub root: PathBuf,
    projects: Mutex<HashMap<String, Project>>,
}

pub fn now() -> String {
    time::OffsetDateTime::now_utc()
        .format(&time::format_description::well_known::Rfc3339)
        .unwrap_or_default()
}

pub fn new_id() -> String {
    use rand::Rng;
    const A: &[u8] = b"abcdefghijkmnpqrstuvwxyz23456789";
    let mut r = rand::rng();
    (0..8)
        .map(|_| A[r.random_range(0..A.len())] as char)
        .collect()
}

/// Ids come from URLs: only allow our alphabet so they can never escape the data dir.
pub fn valid_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 32
        && id
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}

#[cfg(target_os = "linux")]
fn fs_info(path: &Path) -> Option<(Option<u64>, bool)> {
    use std::os::unix::ffi::OsStrExt;
    let c = std::ffi::CString::new(path.as_os_str().as_bytes()).ok()?;
    let mut s: libc::statfs = unsafe { std::mem::zeroed() };
    if unsafe { libc::statfs(c.as_ptr(), &mut s) } != 0 {
        return None;
    }
    const TMPFS_MAGIC: i64 = 0x0102_1994;
    const RAMFS_MAGIC: i64 = 0x8584_58f6;
    let kind = s.f_type as i64;
    let free = (s.f_bavail as u64).saturating_mul(s.f_bsize as u64);
    Some((Some(free), kind == TMPFS_MAGIC || kind == RAMFS_MAGIC))
}

#[cfg(not(target_os = "linux"))]
fn fs_info(_path: &Path) -> Option<(Option<u64>, bool)> {
    None
}

pub fn write_atomic(path: &Path, data: &[u8]) -> Result<()> {
    // unique temp name: two writers of the same file must not share one temp file
    let tmp = path.with_extension(format!("{}.tmp", new_id()));
    {
        use std::io::Write;
        let mut f =
            std::fs::File::create(&tmp).with_context(|| format!("create {}", tmp.display()))?;
        f.write_all(data)?;
        f.sync_all()?;
    }
    if let Err(e) = std::fs::rename(&tmp, path) {
        std::fs::remove_file(&tmp).ok();
        return Err(e.into());
    }
    // make the rename itself durable
    #[cfg(unix)]
    if let Some(dir) = path.parent() {
        if let Ok(d) = std::fs::File::open(dir) {
            d.sync_all().ok();
        }
    }
    Ok(())
}

impl Store {
    pub fn open(root: PathBuf) -> Result<Store> {
        std::fs::create_dir_all(root.join("projects"))
            .with_context(|| format!("create {}", root.display()))?;
        let mut map = HashMap::new();
        for e in std::fs::read_dir(root.join("projects"))?.flatten() {
            let f = e.path().join("project.json");
            match std::fs::read(&f)
                .map_err(anyhow::Error::from)
                .and_then(|b| Ok(serde_json::from_slice::<Project>(&b)?))
            {
                Ok(mut p) => {
                    // pages that were processing when we stopped need another run
                    for pg in &mut p.pages {
                        if pg.state == PageState::Processing {
                            pg.state = PageState::Error;
                            pg.error = Some("interrupted".into());
                        }
                    }
                    map.insert(p.id.clone(), p);
                }
                Err(e) => tracing::warn!("skipping {}: {e:#}", f.display()),
            }
        }
        tracing::info!(projects = map.len(), root = %root.display(), "store opened");
        Ok(Store {
            root,
            projects: Mutex::new(map),
        })
    }

    pub fn project_dir(&self, id: &str) -> PathBuf {
        self.root.join("projects").join(id)
    }

    /// Free space and whether the data dir is volatile (tmpfs/ramfs: gone after a reboot).
    pub fn storage(&self) -> serde_json::Value {
        let (free, volatile) = fs_info(&self.root).unwrap_or((None, false));
        serde_json::json!({
            "path": self.root.display().to_string(),
            "free_bytes": free,
            "volatile": volatile,
        })
    }

    pub fn calibration_path(&self) -> PathBuf {
        self.root.join("calibration.jpg")
    }

    fn save(&self, p: &Project) -> Result<()> {
        let dir = self.project_dir(&p.id);
        write_atomic(&dir.join("project.json"), &serde_json::to_vec_pretty(p)?)
    }

    pub fn list(&self) -> Vec<Project> {
        let mut v: Vec<Project> = self.projects.lock().unwrap().values().cloned().collect();
        v.sort_by(|a, b| b.updated.cmp(&a.updated));
        v
    }

    pub fn get(&self, id: &str) -> Option<Project> {
        self.projects.lock().unwrap().get(id).cloned()
    }

    pub fn create(&self, name: String, profile: Profile) -> Result<Project> {
        let id = new_id();
        let dir = self.project_dir(&id);
        for sub in ["raw", "pages", "thumbs"] {
            std::fs::create_dir_all(dir.join(sub))?;
        }
        let t = now();
        let p = Project {
            id: id.clone(),
            name,
            created: t.clone(),
            updated: t,
            profile,
            pages: vec![],
        };
        self.save(&p)?;
        self.projects.lock().unwrap().insert(id, p.clone());
        Ok(p)
    }

    /// Mutate a project under the lock and persist it.
    pub fn update<R>(
        &self,
        id: &str,
        f: impl FnOnce(&mut Project) -> Result<R>,
    ) -> Result<(Project, R)> {
        let mut map = self.projects.lock().unwrap();
        let p = map
            .get_mut(id)
            .ok_or_else(|| anyhow!("project not found"))?;
        let mut copy = p.clone();
        let r = f(&mut copy)?;
        copy.updated = now();
        self.save(&copy)?;
        *p = copy.clone();
        Ok((copy, r))
    }

    pub fn delete(&self, id: &str) -> Result<()> {
        let mut projects = self.projects.lock().unwrap();
        if !projects.contains_key(id) {
            bail!("project not found");
        }
        let dir = self.project_dir(id);
        // move to trash first so a half-deleted project never looks valid
        let trash = self.root.join("trash").join(format!("{id}-{}", new_id()));
        std::fs::create_dir_all(trash.parent().unwrap())?;
        std::fs::rename(&dir, &trash)?;
        projects.remove(id);
        drop(projects);
        std::fs::remove_dir_all(&trash).ok();
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp() -> PathBuf {
        let d = std::env::temp_dir().join(format!("folio-test-{}", new_id()));
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn create_update_reload() {
        let root = tmp();
        let s = Store::open(root.clone()).unwrap();
        let p = s.create("Buch".into(), Profile::default()).unwrap();
        s.update(&p.id, |p| {
            p.pages.push(Page {
                id: "aaaa".into(),
                shot: "bbbb".into(),
                side: None,
                created: now(),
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
            });
            Ok(())
        })
        .unwrap();
        drop(s);
        let s = Store::open(root.clone()).unwrap();
        let p2 = s.get(&p.id).unwrap();
        assert_eq!(p2.pages.len(), 1);
        // interrupted processing is surfaced as an error so it can be retried
        assert_eq!(p2.pages[0].state, PageState::Error);
        s.delete(&p.id).unwrap();
        assert!(s.get(&p.id).is_none());
        std::fs::remove_dir_all(root).ok();
    }

    #[test]
    fn ids_are_safe() {
        assert!(valid_id(&new_id()));
        assert!(!valid_id("../etc"));
        assert!(!valid_id(""));
        assert!(!valid_id("A"));
    }

    #[test]
    fn profile_json_matches_api() {
        let j = serde_json::to_value(Profile::default()).unwrap();
        assert_eq!(j["color"], "color");
        assert_eq!(j["layout"], "single");
    }
}
