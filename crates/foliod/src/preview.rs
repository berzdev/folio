//! Live preview + motion detection.
//!
//! Decodes each full-resolution camera JPEG at 1/4 scale (DCT scaling: cheap), re-encodes a
//! small preview JPEG for browsers and computes a tiny grayscale thumbnail for motion
//! detection. Only runs while someone watches the preview or auto-capture is enabled.

use crate::device::Camera;
use bytes::Bytes;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::Arc;
use tokio::sync::watch;

pub const MOTION_W: usize = 64;
pub const MOTION_H: usize = 48;

#[derive(Debug, Clone)]
pub struct PreviewFrame {
    pub jpeg: Bytes,
    /// Mean absolute difference to the previous frame on a 64x48 grayscale, 0..1.
    pub motion: f32,
}

#[derive(Clone)]
pub struct Preview {
    pub frames: watch::Receiver<Option<Arc<PreviewFrame>>>,
    viewers: Arc<AtomicUsize>,
    pub motion_wanted: Arc<AtomicBool>,
}

/// RAII guard: the preview runs while at least one guard is alive.
pub struct ViewerGuard(Arc<AtomicUsize>);
impl Drop for ViewerGuard {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}

impl Preview {
    pub fn watch(&self) -> ViewerGuard {
        self.viewers.fetch_add(1, Ordering::SeqCst);
        ViewerGuard(self.viewers.clone())
    }
}

pub fn start(camera: Camera) -> Preview {
    let (tx, rx) = watch::channel(None);
    let viewers = Arc::new(AtomicUsize::new(0));
    let motion_wanted = Arc::new(AtomicBool::new(false));
    let p = Preview {
        frames: rx,
        viewers: viewers.clone(),
        motion_wanted: motion_wanted.clone(),
    };
    std::thread::Builder::new()
        .name("preview".into())
        .spawn(move || {
            let mut frames = camera.frames.clone();
            let mut last_gray: Option<Vec<u8>> = None;
            let rt = tokio::runtime::Builder::new_current_thread()
                .build()
                .unwrap();
            loop {
                // wait for a new camera frame
                if rt.block_on(frames.changed()).is_err() {
                    return;
                }
                let active =
                    viewers.load(Ordering::SeqCst) > 0 || motion_wanted.load(Ordering::SeqCst);
                if !active {
                    last_gray = None;
                    // nobody watches: don't keep an old frame around that a later
                    // /api/preview.jpg would serve as if it were current
                    if tx.borrow().is_some() {
                        tx.send_replace(None);
                    }
                    continue;
                }
                let Some(frame) = frames.borrow_and_update().clone() else {
                    last_gray = None;
                    tx.send_replace(None);
                    continue;
                };
                match render(&frame.jpeg) {
                    Ok((jpeg, gray)) => {
                        let motion = match &last_gray {
                            Some(prev) => diff(prev, &gray),
                            None => 0.0,
                        };
                        last_gray = Some(gray);
                        tx.send_replace(Some(Arc::new(PreviewFrame { jpeg, motion })));
                    }
                    Err(e) => tracing::debug!("preview decode: {e}"),
                }
            }
        })
        .expect("spawn preview thread");
    p
}

fn render(jpeg: &[u8]) -> anyhow::Result<(Bytes, Vec<u8>)> {
    let mut dec = jpeg_decoder::Decoder::new(jpeg);
    dec.read_info()?;
    let info = dec.info().ok_or_else(|| anyhow::anyhow!("no jpeg info"))?;
    let (w, h) = dec.scale(info.width / 4, info.height / 4)?;
    let pixels = dec.decode()?;
    let info = dec.info().unwrap();
    let (w, h) = (w as usize, h as usize);
    let channels = match info.pixel_format {
        jpeg_decoder::PixelFormat::L8 => 1,
        jpeg_decoder::PixelFormat::RGB24 => 3,
        other => anyhow::bail!("unsupported pixel format {other:?}"),
    };

    let mut out = Vec::with_capacity(w * h / 6);
    let enc = jpeg_encoder::Encoder::new(&mut out, 72);
    let ct = if channels == 1 {
        jpeg_encoder::ColorType::Luma
    } else {
        jpeg_encoder::ColorType::Rgb
    };
    enc.encode(&pixels, w as u16, h as u16, ct)?;

    // box-downsample to MOTION_W x MOTION_H grayscale
    let mut gray = vec![0u8; MOTION_W * MOTION_H];
    for gy in 0..MOTION_H {
        for gx in 0..MOTION_W {
            let (x0, x1) = (gx * w / MOTION_W, (gx + 1) * w / MOTION_W);
            let (y0, y1) = (gy * h / MOTION_H, (gy + 1) * h / MOTION_H);
            let mut sum = 0u32;
            let mut n = 0u32;
            for y in (y0..y1).step_by(2) {
                for x in (x0..x1).step_by(2) {
                    let i = (y * w + x) * channels;
                    let l = if channels == 1 {
                        pixels[i] as u32
                    } else {
                        (pixels[i] as u32 * 77
                            + pixels[i + 1] as u32 * 150
                            + pixels[i + 2] as u32 * 29)
                            >> 8
                    };
                    sum += l;
                    n += 1;
                }
            }
            gray[gy * MOTION_W + gx] = (sum / n.max(1)) as u8;
        }
    }
    Ok((Bytes::from(out), gray))
}

fn diff(a: &[u8], b: &[u8]) -> f32 {
    let s: u32 = a
        .iter()
        .zip(b)
        .map(|(x, y)| (*x as i32 - *y as i32).unsigned_abs())
        .sum();
    s as f32 / (a.len() as f32 * 255.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn diff_is_normalized() {
        assert_eq!(diff(&[0, 0], &[0, 0]), 0.0);
        assert!((diff(&[0, 0], &[255, 255]) - 1.0).abs() < 1e-6);
    }

    #[test]
    fn renders_a_jpeg() {
        // 64x48 gradient encoded with jpeg-encoder, then rendered
        let mut px = Vec::new();
        for y in 0..48u32 {
            for x in 0..64u32 {
                px.extend_from_slice(&[(x * 4) as u8, (y * 5) as u8, 128]);
            }
        }
        let mut j = Vec::new();
        jpeg_encoder::Encoder::new(&mut j, 90)
            .encode(&px, 64, 48, jpeg_encoder::ColorType::Rgb)
            .unwrap();
        let (preview, gray) = render(&j).unwrap();
        assert!(preview.len() > 100);
        assert_eq!(gray.len(), MOTION_W * MOTION_H);
    }
}
