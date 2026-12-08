//! Camera abstraction shared by all platform backends.
//!
//! A backend runs on its own thread, keeps the camera streaming at capture resolution and
//! publishes into a [`Camera`] handle:
//! - `frames`: the latest full-resolution JPEG (as delivered by the camera),
//! - `info`: connection state, model, firmware, measured fps,
//! - `events`: pedal presses and connect/disconnect.
//!
//! Commands (autofocus, …) go the other way through `cmd`.

pub mod profile;

#[cfg(target_os = "linux")]
pub mod linux;

use bytes::Bytes;
use serde::Serialize;
use std::sync::Arc;

use tokio::sync::{broadcast, mpsc, oneshot, watch};

#[derive(Debug)]
pub struct Frame {
    pub seq: u64,
    pub jpeg: Bytes,
}

#[derive(Debug, Clone, Serialize, Default, PartialEq)]
pub struct DeviceInfo {
    pub connected: bool,
    pub model: Option<String>,
    pub model_id: Option<String>,
    pub firmware: Option<String>,
    pub width: u32,
    pub height: u32,
    pub fps: f64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DeviceEvent {
    Pedal,
}

pub enum DeviceCmd {
    /// Run autofocus; replies with the final lens position.
    Focus(oneshot::Sender<anyhow::Result<u8>>),
}

#[derive(Clone)]
pub struct Camera {
    pub frames: watch::Receiver<Option<Arc<Frame>>>,
    pub info: watch::Receiver<DeviceInfo>,
    pub events: broadcast::Sender<DeviceEvent>,
    pub cmd: mpsc::Sender<DeviceCmd>,
}

/// Sender side handed to a backend thread.
pub struct CameraSink {
    pub frames: watch::Sender<Option<Arc<Frame>>>,
    pub info: watch::Sender<DeviceInfo>,
    pub events: broadcast::Sender<DeviceEvent>,
    pub cmd: mpsc::Receiver<DeviceCmd>,
}

pub fn channel() -> (Camera, CameraSink) {
    let (ftx, frx) = watch::channel(None);
    let (itx, irx) = watch::channel(DeviceInfo::default());
    let (etx, _) = broadcast::channel(32);
    let (ctx, crx) = mpsc::channel(8);
    (
        Camera {
            frames: frx,
            info: irx,
            events: etx.clone(),
            cmd: ctx,
        },
        CameraSink {
            frames: ftx,
            info: itx,
            events: etx,
            cmd: crx,
        },
    )
}

impl Camera {
    /// Wait for the first frame newer than `after_seq` (or time out).
    pub async fn next_frame(
        &self,
        after_seq: u64,
        timeout: std::time::Duration,
    ) -> Option<Arc<Frame>> {
        let mut rx = self.frames.clone();
        let fut = async {
            loop {
                if let Some(f) = rx.borrow_and_update().clone() {
                    if f.seq > after_seq {
                        return Some(f);
                    }
                }
                if rx.changed().await.is_err() {
                    return None;
                }
            }
        };
        tokio::time::timeout(timeout, fut).await.ok().flatten()
    }

    pub fn latest(&self) -> Option<Arc<Frame>> {
        self.frames.borrow().clone()
    }
}

/// Start the platform backend. `device` optionally pins a device node / id.
pub fn start(device: Option<String>) -> Camera {
    let (cam, sink) = channel();
    #[cfg(target_os = "linux")]
    {
        std::thread::Builder::new()
            .name("camera".into())
            .spawn(move || linux::run(sink, device))
            .expect("spawn camera thread");
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = device;
        tracing::warn!("no camera backend for this platform yet; running without a scanner");
        std::mem::forget(sink);
    }
    cam
}
