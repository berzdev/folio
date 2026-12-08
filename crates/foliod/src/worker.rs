//! Runs the Python image-processing worker as short-lived subprocesses.
//!
//! One process per job keeps failures isolated: a crash or hang affects one page, never the
//! daemon or the camera. See "Worker contract" in docs/api.md.

use anyhow::{anyhow, bail, Context, Result};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::Arc;
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::process::Command;
use tokio::sync::Semaphore;

const PROCESS_TIMEOUT: Duration = Duration::from_secs(180);

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct Capabilities {
    #[serde(default)]
    pub available: bool,
    #[serde(default)]
    pub ocr: bool,
    #[serde(default)]
    pub ocr_languages: Vec<String>,
}

#[derive(Debug, Deserialize)]
pub struct ProcessedPage {
    pub image: PathBuf,
    pub thumb: PathBuf,
    pub width: u32,
    pub height: u32,
    #[serde(default)]
    pub corners: Option<[[f32; 2]; 4]>,
    #[serde(default)]
    pub sharpness: Option<f32>,
    /// 0..1, content-independent motion/focus blur estimate (1 = very blurry)
    #[serde(default)]
    pub blur: Option<f32>,
    /// copied from the result: what the shot looks like ("single"/"spread"), if the worker is sure
    #[serde(skip)]
    pub layout_hint: Option<String>,
}

#[derive(Debug, Deserialize)]
struct ProcessResult {
    pages: Vec<ProcessedPage>,
    #[serde(default)]
    layout_hint: Option<String>,
}

pub struct ProcessJob<'a> {
    pub input: &'a Path,
    pub output_dir: &'a Path,
    pub name: &'a str,
    pub profile: &'a crate::store::Profile,
    pub flatfield: Option<&'a Path>,
    pub corners: Option<[[f32; 2]; 4]>,
    pub side: Option<&'a crate::store::Side>,
    pub rotation: u16,
}

#[derive(Clone)]
pub struct Worker {
    python: PathBuf,
    script: PathBuf,
    slots: Arc<Semaphore>,
}

impl Worker {
    pub fn new(python: PathBuf, script: PathBuf, parallel: usize) -> Worker {
        Worker {
            python,
            script,
            slots: Arc::new(Semaphore::new(parallel.max(1))),
        }
    }

    fn cmd(&self) -> Command {
        let mut c = Command::new(&self.python);
        c.arg("-I").arg(&self.script);
        c.stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        c
    }

    pub async fn capabilities(&self) -> Capabilities {
        let run = async {
            let out = self.cmd().arg("capabilities").output().await?;
            if !out.status.success() {
                bail!("{}", String::from_utf8_lossy(&out.stderr));
            }
            let mut c: Capabilities = serde_json::from_slice(&out.stdout)?;
            c.available = true;
            Ok::<_, anyhow::Error>(c)
        };
        match tokio::time::timeout(Duration::from_secs(30), run).await {
            Ok(Ok(c)) => c,
            Ok(Err(e)) => {
                tracing::warn!("worker unavailable: {e:#}");
                Capabilities::default()
            }
            Err(_) => {
                tracing::warn!("worker capabilities timed out");
                Capabilities::default()
            }
        }
    }

    pub async fn process(&self, job: ProcessJob<'_>) -> Result<ProcessedPage> {
        let _slot = self.slots.acquire().await?;
        let mut c = self.cmd();
        c.arg("process")
            .arg("--input")
            .arg(job.input)
            .arg("--output-dir")
            .arg(job.output_dir)
            .arg("--name")
            .arg(job.name)
            .arg("--profile")
            .arg(serde_json::to_string(job.profile)?);
        if let Some(f) = job.flatfield {
            c.arg("--flatfield").arg(f);
        }
        if let Some(cs) = job.corners {
            c.arg("--corners").arg(serde_json::to_string(&cs)?);
        }
        if let Some(s) = job.side {
            c.arg("--side")
                .arg(serde_json::to_value(s)?.as_str().unwrap_or("left"));
        }
        if job.rotation != 0 {
            c.arg("--rotation").arg(job.rotation.to_string());
        }
        let out = tokio::time::timeout(PROCESS_TIMEOUT, c.output())
            .await
            .map_err(|_| anyhow!("processing timed out"))??;
        let stderr = String::from_utf8_lossy(&out.stderr);
        for line in stderr.lines().filter(|l| !l.trim().is_empty()) {
            tracing::debug!(target: "worker", "{line}");
        }
        if !out.status.success() {
            bail!("{}", failure_message(&out.stdout, &stderr));
        }
        let res: ProcessResult = serde_json::from_slice(&out.stdout).context("worker output")?;
        let mut page = res
            .pages
            .into_iter()
            .next()
            .ok_or_else(|| anyhow!("worker returned no page"))?;
        page.layout_hint = res.layout_hint;
        Ok(page)
    }

    /// Build a PDF; `progress` is called with 0..1.
    pub async fn export_pdf(
        &self,
        pages: &[PathBuf],
        output: &Path,
        title: &str,
        ocr: Option<&[String]>,
        progress: impl Fn(f32),
    ) -> Result<()> {
        let _slot = self.slots.acquire().await?;
        let list = output.with_extension("pages.json");
        std::fs::write(&list, serde_json::to_vec(pages)?)?;
        let mut c = self.cmd();
        c.arg("export-pdf")
            .arg("--list")
            .arg(&list)
            .arg("--output")
            .arg(output)
            // `=` form: a title starting with '-' must not be read as an option
            .arg(format!("--title={title}"));
        if let Some(langs) = ocr {
            c.arg("--ocr").arg("--languages").arg(if langs.is_empty() {
                "eng".into()
            } else {
                langs.join("+")
            });
        }
        // own process group, so a timeout or shutdown also stops ocrmypdf's tesseract/gs children
        #[cfg(unix)]
        c.process_group(0);
        let mut child = c.spawn()?;
        let _group = GroupKill(child.id());
        let stdout = child.stdout.take().unwrap();
        let stderr = child.stderr.take().unwrap();
        let err_task = tokio::spawn(async move {
            let mut lines = BufReader::new(stderr).lines();
            let mut last = String::new();
            while let Ok(Some(l)) = lines.next_line().await {
                tracing::debug!(target: "worker", "{l}");
                if !l.trim().is_empty() {
                    last = l;
                }
            }
            last
        });
        let mut error = None;
        let run = async {
            let mut lines = BufReader::new(stdout).lines();
            while let Some(l) = lines.next_line().await? {
                if let Some(e) = error_line(&l) {
                    error = Some(e);
                } else if let Ok(v) = serde_json::from_str::<serde_json::Value>(&l) {
                    if let Some(p) = v.get("progress").and_then(|p| p.as_f64()) {
                        progress(p as f32);
                    }
                }
            }
            Ok::<_, anyhow::Error>(child.wait().await?)
        };
        // generous: OCR of a 500-page book on a small box takes a while
        let status = match tokio::time::timeout(EXPORT_TIMEOUT, run).await {
            Ok(r) => r?,
            Err(_) => {
                std::fs::remove_file(&list).ok();
                bail!("PDF export timed out");
            }
        };
        let last = err_task.await.unwrap_or_default();
        std::fs::remove_file(&list).ok();
        if !status.success() {
            let msg = error.unwrap_or(if last.is_empty() {
                "PDF export failed".into()
            } else {
                last
            });
            bail!("{msg}");
        }
        Ok(())
    }
}

const EXPORT_TIMEOUT: Duration = Duration::from_secs(4 * 3600);

/// Kills a child's whole process group when dropped (timeout, cancelled task); after a normal
/// exit the group is empty and the signal goes nowhere.
struct GroupKill(Option<u32>);

impl Drop for GroupKill {
    fn drop(&mut self) {
        #[cfg(unix)]
        if let Some(pid) = self.0 {
            // SAFETY: plain syscall; a negative pid addresses the process group
            unsafe {
                libc::kill(-(pid as i32), libc::SIGKILL);
            }
        }
    }
}

/// Worker contract: on failure the last stdout line is `{"error": "..."}`; fall back to stderr.
fn failure_message(stdout: &[u8], stderr: &str) -> String {
    let out = String::from_utf8_lossy(stdout);
    if let Some(msg) = out.lines().rev().find_map(error_line) {
        return msg;
    }
    stderr
        .lines()
        .rev()
        .find(|l| !l.trim().is_empty())
        .unwrap_or("worker failed")
        .to_string()
}

fn error_line(l: &str) -> Option<String> {
    let v: serde_json::Value = serde_json::from_str(l.trim()).ok()?;
    v.get("error")?.as_str().map(str::to_string)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prefers_json_error() {
        assert_eq!(
            failure_message(b"{\"error\": \"bad image\"}\n", "Traceback\nValueError"),
            "bad image"
        );
        assert_eq!(failure_message(b"", "x\nValueError: y\n"), "ValueError: y");
    }
}
