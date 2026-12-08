//! Linux backend: V4L2 streaming + UVC extension-unit commands via `UVCIOC_CTRL_QUERY`.
//!
//! Runs forever on its own thread: find the scanner, stream MJPEG at capture resolution,
//! poll the pedal between frames, execute commands, and recover from unplug/replug.

use super::profile::{self, DeviceProfile, PedalMethod, XuCommand, GENERIC_UVC};
use super::{CameraSink, DeviceCmd, DeviceEvent, DeviceInfo, Frame};
use anyhow::{anyhow, bail, Context, Result};
use bytes::Bytes;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};
use v4l::buffer::Type;
use v4l::io::traits::CaptureStream;
use v4l::video::Capture;
use v4l::{Device, FourCC};

const PEDAL_INTERVAL: Duration = Duration::from_millis(100);
const FOCUS_DEADLINE: Duration = Duration::from_secs(10);
const RETRY: Duration = Duration::from_secs(2);

pub fn run(mut sink: CameraSink, pinned: Option<String>) {
    let mut announced_missing = false;
    loop {
        match find_device(pinned.as_deref()) {
            Some(found) => {
                announced_missing = false;
                tracing::info!(node = %found.node.display(), model = found.profile.name, "scanner found");
                if let Err(e) = session(&mut sink, &found) {
                    tracing::warn!("camera session ended: {e:#}");
                }
                sink.info.send_replace(DeviceInfo::default());
                sink.frames.send_replace(None);
            }
            None => {
                if !announced_missing {
                    tracing::info!("waiting for a scanner to be connected");
                    announced_missing = true;
                }
            }
        }
        // drain commands while disconnected so callers get an answer
        while let Ok(cmd) = sink.cmd.try_recv() {
            match cmd {
                DeviceCmd::Focus(reply) => {
                    let _ = reply.send(Err(anyhow!("no scanner connected")));
                }
            }
        }
        std::thread::sleep(RETRY);
    }
}

struct Found {
    node: PathBuf,
    usb_dir: PathBuf,
    profile: &'static DeviceProfile,
}

/// Find the first capture node of a known scanner (or the pinned node / any UVC camera).
fn find_device(pinned: Option<&str>) -> Option<Found> {
    let mut candidates: Vec<(PathBuf, PathBuf, u16, u16)> = Vec::new();
    let entries = std::fs::read_dir("/sys/class/video4linux").ok()?;
    let mut names: Vec<_> = entries
        .flatten()
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    for name in names {
        let sys = Path::new("/sys/class/video4linux").join(&name);
        // only the first node of a camera is the capture node (others are metadata)
        if read_trim(&sys.join("index")).as_deref() != Some("0") {
            continue;
        }
        let Ok(iface) = std::fs::canonicalize(sys.join("device")) else {
            continue;
        };
        let Some(usb_dir) = iface.parent().map(Path::to_path_buf) else {
            continue;
        };
        let vid = read_hex(&usb_dir.join("idVendor"));
        let pid = read_hex(&usb_dir.join("idProduct"));
        let (Some(vid), Some(pid)) = (vid, pid) else {
            continue;
        };
        candidates.push((PathBuf::from("/dev").join(&name), usb_dir, vid, pid));
    }
    if let Some(p) = pinned {
        // accept stable symlinks like /dev/v4l/by-id/... too
        let want = std::fs::canonicalize(p).unwrap_or_else(|_| PathBuf::from(p));
        let c = candidates.into_iter().find(|(node, ..)| *node == want)?;
        let profile = profile::by_usb_id(c.2, c.3).unwrap_or(&GENERIC_UVC);
        return Some(Found {
            node: c.0,
            usb_dir: c.1,
            profile,
        });
    }
    candidates
        .into_iter()
        .find_map(|(node, usb_dir, vid, pid)| {
            profile::by_usb_id(vid, pid).map(|profile| Found {
                node,
                usb_dir,
                profile,
            })
        })
}

fn session(sink: &mut CameraSink, found: &Found) -> Result<()> {
    let dev =
        Device::with_path(&found.node).with_context(|| format!("open {}", found.node.display()))?;
    let profile = found.profile;

    // capture size: profile value, or the largest MJPEG size for generic cameras
    let (w, h) = if profile.capture.0 > 0 {
        profile.capture
    } else {
        largest_mjpeg(&dev)?
    };
    let mut fmt = dev.format()?;
    fmt.width = w;
    fmt.height = h;
    fmt.fourcc = FourCC::new(b"MJPG");
    let fmt = dev.set_format(&fmt)?;
    if fmt.fourcc != FourCC::new(b"MJPG") {
        bail!("camera refused MJPEG");
    }

    let xu = Xu::new(&dev, &found.usb_dir, profile)?;
    let firmware = xu.as_ref().and_then(|x| x.firmware().ok());
    if let Some(x) = &xu {
        x.pedal_arm().ok();
    }

    let mut info = DeviceInfo {
        connected: true,
        model: Some(profile.name.to_string()),
        model_id: Some(profile.id.to_string()),
        firmware,
        width: fmt.width,
        height: fmt.height,
        fps: 0.0,
    };
    sink.info.send_replace(info.clone());

    let mut stream = v4l::io::mmap::Stream::with_buffers(&dev, Type::VideoCapture, 4)?;
    stream.set_timeout(Duration::from_millis(1500));

    let mut seq: u64 = sink.frames.borrow().as_ref().map(|f| f.seq).unwrap_or(0);
    let mut last_pedal = Instant::now();
    let mut fps_window = (Instant::now(), 0u32);
    let mut pending_focus: Vec<tokio::sync::oneshot::Sender<Result<u8>>> = Vec::new();
    let mut focus_since = Instant::now();

    loop {
        let (buf, meta) = stream.next().context("stream")?;
        let used = (meta.bytesused as usize).min(buf.len());
        // drop broken/partial frames (must start with SOI and end with EOI)
        if used > 4
            && buf[0] == 0xff
            && buf[1] == 0xd8
            && buf[used - 2] == 0xff
            && buf[used - 1] == 0xd9
        {
            seq += 1;
            sink.frames.send_replace(Some(Arc::new(Frame {
                seq,
                jpeg: Bytes::copy_from_slice(&buf[..used]),
            })));
            fps_window.1 += 1;
        }

        let elapsed = fps_window.0.elapsed();
        if elapsed >= Duration::from_secs(2) {
            info.fps = (fps_window.1 as f64 / elapsed.as_secs_f64() * 10.0).round() / 10.0;
            sink.info.send_if_modified(|cur| {
                if *cur != info {
                    *cur = info.clone();
                    true
                } else {
                    false
                }
            });
            fps_window = (Instant::now(), 0);
        }

        if let Some(x) = &xu {
            if last_pedal.elapsed() >= PEDAL_INTERVAL {
                last_pedal = Instant::now();
                match x.pedal_pressed() {
                    Ok(true) => {
                        tracing::debug!("pedal");
                        let _ = sink.events.send(DeviceEvent::Pedal);
                    }
                    Ok(false) => {}
                    Err(e) => tracing::debug!("pedal poll: {e}"),
                }
            }
        }

        while let Ok(cmd) = sink.cmd.try_recv() {
            match cmd {
                DeviceCmd::Focus(reply) => match &xu {
                    Some(x) if x.profile.focus_start.is_some() => match x.focus_start() {
                        Ok(()) => {
                            if pending_focus.is_empty() {
                                focus_since = Instant::now();
                            }
                            pending_focus.push(reply)
                        }
                        Err(e) => {
                            let _ = reply.send(Err(e));
                        }
                    },
                    _ => {
                        let _ = reply.send(Err(anyhow!("this device has no focus control")));
                    }
                },
            }
        }
        if !pending_focus.is_empty() && focus_since.elapsed() > FOCUS_DEADLINE {
            // the lens never reported "settled": stop asking (the API gave up already)
            pending_focus.clear();
        }
        if !pending_focus.is_empty() {
            if let Some(x) = &xu {
                // the firmware needs ~1-2 s; state byte becomes 1 when settled
                match x.focus_state() {
                    Ok((pos, true)) => {
                        for r in pending_focus.drain(..) {
                            let _ = r.send(Ok(pos));
                        }
                    }
                    Ok(_) => {}
                    Err(e) => {
                        for r in pending_focus.drain(..) {
                            let _ = r.send(Err(anyhow!("focus: {e}")));
                        }
                    }
                }
            }
        }
    }
}

fn largest_mjpeg(dev: &Device) -> Result<(u32, u32)> {
    let mut best = (0, 0);
    for fs in dev.enum_framesizes(FourCC::new(b"MJPG"))? {
        for d in fs.size.to_discrete() {
            if d.width * d.height > best.0 * best.1 {
                best = (d.width, d.height);
            }
        }
    }
    if best.0 == 0 {
        bail!("camera offers no MJPEG");
    }
    Ok(best)
}

// ---------------------------------------------------------------------------------------------
// UVC extension unit access

#[repr(C)]
struct UvcXuControlQuery {
    unit: u8,
    selector: u8,
    query: u8,
    size: u16,
    data: *mut u8,
}

const UVC_SET_CUR: u8 = 0x01;
const UVC_GET_CUR: u8 = 0x81;
// _IOWR('u', 0x21, struct uvc_xu_control_query)
const UVCIOC_CTRL_QUERY: libc::c_ulong = (3 << 30)
    | ((std::mem::size_of::<UvcXuControlQuery>() as libc::c_ulong) << 16)
    | ((b'u' as libc::c_ulong) << 8)
    | 0x21;

struct Xu {
    fd: i32,
    unit: u8,
    profile: &'static DeviceProfile,
    _handle: Arc<v4l::device::Handle>,
}

impl Xu {
    fn new(dev: &Device, usb_dir: &Path, profile: &'static DeviceProfile) -> Result<Option<Xu>> {
        if profile.xu_guid.is_empty() {
            return Ok(None);
        }
        let units = extension_units(usb_dir)?;
        let unit = units
            .iter()
            .find(|(g, _)| g == profile.xu_guid)
            .map(|(_, u)| *u)
            .ok_or_else(|| anyhow!("extension unit {} not found", profile.xu_guid))?;
        let handle = dev.handle();
        Ok(Some(Xu {
            fd: handle.fd(),
            unit,
            profile,
            _handle: handle,
        }))
    }

    fn query(&self, selector: u8, query: u8, data: &mut [u8]) -> Result<()> {
        let mut q = UvcXuControlQuery {
            unit: self.unit,
            selector,
            query,
            size: data.len() as u16,
            data: data.as_mut_ptr(),
        };
        let r = unsafe {
            libc::ioctl(
                self.fd,
                UVCIOC_CTRL_QUERY as _,
                &mut q as *mut UvcXuControlQuery,
            )
        };
        if r < 0 {
            return Err(std::io::Error::last_os_error())
                .with_context(|| format!("XU unit {} sel {selector:#04x}", self.unit));
        }
        Ok(())
    }

    fn set(&self, cmd: &XuCommand) -> Result<()> {
        let mut b = cmd.payload.to_vec();
        self.query(cmd.selector, UVC_SET_CUR, &mut b)
    }

    fn get(&self, cmd: &XuCommand) -> Result<Vec<u8>> {
        let mut b = vec![0u8; cmd.payload.len()];
        self.query(cmd.selector, UVC_GET_CUR, &mut b)?;
        Ok(b)
    }

    fn firmware(&self) -> Result<String> {
        let (cmd, off) = self
            .profile
            .firmware
            .ok_or_else(|| anyhow!("no firmware command"))?;
        let b = self.get(&cmd)?;
        let s: String = b
            .iter()
            .skip(off)
            .take_while(|&&c| c != 0)
            .map(|&c| c as char)
            .collect();
        Ok(s.trim().to_string())
    }

    fn pedal_arm(&self) -> Result<()> {
        if let PedalMethod::XuPoll { cmd, .. } = self.profile.pedal {
            self.set(&cmd)?;
        }
        Ok(())
    }

    fn pedal_pressed(&self) -> Result<bool> {
        let PedalMethod::XuPoll { cmd, pressed_byte } = self.profile.pedal else {
            return Ok(false);
        };
        let b = self.get(&cmd)?;
        let pressed = b.get(pressed_byte).copied().unwrap_or(0) != 0;
        if pressed {
            self.set(&cmd)?; // acknowledge
        }
        Ok(pressed)
    }

    fn focus_start(&self) -> Result<()> {
        let cmd = self
            .profile
            .focus_start
            .ok_or_else(|| anyhow!("no focus command"))?;
        self.set(&cmd)
    }

    /// (position, settled)
    fn focus_state(&self) -> Result<(u8, bool)> {
        let cmd = self
            .profile
            .focus_query
            .ok_or_else(|| anyhow!("no focus command"))?;
        let b = self.get(&cmd)?;
        Ok((
            b.get(3).copied().unwrap_or(0),
            b.get(4).copied().unwrap_or(0) == 1,
        ))
    }
}

/// Parse the raw USB configuration descriptor (sysfs) for VideoControl extension units.
/// Returns (guid, unit id) pairs.
fn extension_units(usb_dir: &Path) -> Result<Vec<(String, u8)>> {
    let raw = std::fs::read(usb_dir.join("descriptors")).context("read USB descriptors")?;
    let mut out = Vec::new();
    let mut i = 0;
    while i + 2 < raw.len() {
        let len = raw[i] as usize;
        if len == 0 {
            break;
        }
        // CS_INTERFACE (0x24) / VC_EXTENSION_UNIT (0x06)
        if raw[i + 1] == 0x24 && raw.get(i + 2) == Some(&0x06) && len >= 24 && i + 20 <= raw.len() {
            let unit = raw[i + 3];
            let g = &raw[i + 4..i + 20];
            let guid = format!(
                "{:08x}-{:04x}-{:04x}-{}-{}",
                u32::from_le_bytes([g[0], g[1], g[2], g[3]]),
                u16::from_le_bytes([g[4], g[5]]),
                u16::from_le_bytes([g[6], g[7]]),
                hex(&g[8..10]),
                hex(&g[10..16])
            );
            out.push((guid, unit));
        }
        i += len;
    }
    Ok(out)
}

fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

fn read_trim(p: &Path) -> Option<String> {
    std::fs::read_to_string(p)
        .ok()
        .map(|s| s.trim().to_string())
}

fn read_hex(p: &Path) -> Option<u16> {
    u16::from_str_radix(&read_trim(p)?, 16).ok()
}
