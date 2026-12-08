//! "Did the page actually change?" — compares two raw shots.
//!
//! Both JPEGs are decoded at 1/8 scale (DCT scaling, cheap), turned into a high-pass image
//! (gray minus a blurred copy: keeps print structure, drops lighting) and compared with a
//! normalized cross-correlation over small shifts (the book moves a little between shots).
//!
//! Measured on a real 82-spread book: the same spread shot twice in a row scores 0.44,
//! consecutive *different* spreads score at most 0.14 (median 0.08).

use anyhow::{anyhow, Result};

pub const DUPLICATE_THRESHOLD: f32 = 0.3;
const MAX_SHIFT: i32 = 16;
const SHIFT_STEP: usize = 2;

pub struct Signature {
    w: usize,
    h: usize,
    px: Vec<f32>,
}

pub fn signature(jpeg: &[u8]) -> Result<Signature> {
    let mut dec = jpeg_decoder::Decoder::new(jpeg);
    dec.read_info()?;
    let info = dec.info().ok_or_else(|| anyhow!("no jpeg info"))?;
    dec.scale(info.width / 8, info.height / 8)?;
    let pixels = dec.decode()?;
    let info = dec.info().unwrap();
    let (w, h) = (info.width as usize, info.height as usize);
    let gray: Vec<f32> = match info.pixel_format {
        jpeg_decoder::PixelFormat::L8 => pixels.iter().map(|&v| v as f32).collect(),
        jpeg_decoder::PixelFormat::RGB24 => pixels
            .chunks_exact(3)
            .map(|c| 0.299 * c[0] as f32 + 0.587 * c[1] as f32 + 0.114 * c[2] as f32)
            .collect(),
        other => return Err(anyhow!("unsupported pixel format {other:?}")),
    };
    // three box blurs ≈ gaussian (sigma ~3)
    let mut blur = gray.clone();
    for _ in 0..3 {
        blur = box_blur(&blur, w, h, 3);
    }
    let px = gray.iter().zip(&blur).map(|(g, b)| g - b).collect();
    Ok(Signature { w, h, px })
}

fn box_blur(src: &[f32], w: usize, h: usize, r: usize) -> Vec<f32> {
    let mut tmp = vec![0.0; src.len()];
    let mut out = vec![0.0; src.len()];
    for y in 0..h {
        let row = &src[y * w..(y + 1) * w];
        for x in 0..w {
            let (a, b) = (x.saturating_sub(r), (x + r).min(w - 1));
            tmp[y * w + x] = row[a..=b].iter().sum::<f32>() / (b - a + 1) as f32;
        }
    }
    for x in 0..w {
        for y in 0..h {
            let (a, b) = (y.saturating_sub(r), (y + r).min(h - 1));
            let s: f32 = (a..=b).map(|yy| tmp[yy * w + x]).sum();
            out[y * w + x] = s / (b - a + 1) as f32;
        }
    }
    out
}

/// Best normalized correlation of the center of `a` against `b` within ±MAX_SHIFT pixels.
pub fn similarity(a: &Signature, b: &Signature) -> f32 {
    if a.w != b.w || a.h != b.h {
        return 0.0;
    }
    let (w, h) = (a.w as i32, a.h as i32);
    let m = MAX_SHIFT;
    let (x0, x1, y0, y1) = (m, w - m, m, h - m);
    if x1 <= x0 || y1 <= y0 {
        return 0.0;
    }
    let mut na = 0.0f64;
    for y in y0..y1 {
        for x in x0..x1 {
            let v = a.px[(y * w + x) as usize] as f64;
            na += v * v;
        }
    }
    let mut best = 0.0f64;
    for dy in (-m..=m).step_by(SHIFT_STEP) {
        for dx in (-m..=m).step_by(SHIFT_STEP) {
            let (mut dot, mut nb) = (0.0f64, 0.0f64);
            for y in y0..y1 {
                let ra = (y * w) as usize;
                // row start of the shifted window (always >= 0 because |dx|,|dy| <= margin)
                let rb = ((y + dy) * w + dx + x0) as usize;
                for (k, x) in (x0 as usize..x1 as usize).enumerate() {
                    let va = a.px[ra + x] as f64;
                    let vb = b.px[rb + k] as f64;
                    dot += va * vb;
                    nb += vb * vb;
                }
            }
            if na > 0.0 && nb > 0.0 {
                best = best.max(dot / (na * nb).sqrt());
            }
        }
    }
    best as f32
}

#[cfg(test)]
mod tests {
    use super::*;

    fn jpeg(seed: u32, shift: usize) -> Vec<u8> {
        // pseudo-random "print" on paper, 640x480
        let (w, h) = (640usize, 480usize);
        let mut px = vec![230u8; w * h * 3];
        let mut s = seed;
        for _ in 0..4000 {
            s = s.wrapping_mul(1103515245).wrapping_add(12345);
            let x = (s >> 8) as usize % (w - 40) + shift;
            let y = (s >> 18) as usize % (h - 8);
            for yy in y..y + 3 {
                for xx in x..(x + 20).min(w) {
                    let i = (yy * w + xx) * 3;
                    px[i..i + 3].copy_from_slice(&[30, 30, 30]);
                }
            }
        }
        let mut out = Vec::new();
        jpeg_encoder::Encoder::new(&mut out, 90)
            .encode(&px, w as u16, h as u16, jpeg_encoder::ColorType::Rgb)
            .unwrap();
        out
    }

    #[test]
    fn same_page_is_similar_even_when_shifted() {
        let a = signature(&jpeg(1, 0)).unwrap();
        let b = signature(&jpeg(1, 16)).unwrap(); // 2 px at 1/8 scale
        assert!(similarity(&a, &b) > DUPLICATE_THRESHOLD);
    }

    #[test]
    fn different_pages_are_not_similar() {
        let a = signature(&jpeg(1, 0)).unwrap();
        let b = signature(&jpeg(2, 0)).unwrap();
        assert!(similarity(&a, &b) < DUPLICATE_THRESHOLD);
    }
}
