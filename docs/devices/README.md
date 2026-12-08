# Devices

## Supported

| Profile id | Device | USB id | Video | Pedal | Autofocus | Protocol |
|---|---|---|---|---|---|---|
| `czur-et13s` | CZUR Shine Ultra Pro | `1e4f:1309` | MJPEG 4608×3456 @ ~7 fps | ✅ | ✅ | [czur-shine-ultra-pro.md](../protocol/czur-shine-ultra-pro.md) |
| `generic-uvc` | any UVC camera with MJPEG | any | largest MJPEG size | — | — | standard UVC |

`foliod` auto-detects known scanners. A generic camera is used only when pinned:
`foliod --device /dev/video2`.

## Adding a scanner model

Most book scanners are UVC cameras with a vendor extension unit for buttons, pedal and focus.
Then folio needs **no new code**, only a profile.

### 1. Is it a UVC camera?

```sh
lsusb                                   # note vendor:product
v4l2-ctl --list-devices
v4l2-ctl -d /dev/video0 --list-formats-ext   # MJPEG sizes and frame rates
python3 tools/czur_xu.py info           # extension units (GUID → unit id) and readable selectors
```

If it streams with `v4l2-ctl` or any webcam app, video already works with the `generic-uvc` profile.

### 2. Find the pedal / button

Try in this order:

1. **Standard UVC button**: `evtest` shows a "… Camera Button" input device that reports
   `KEY_CAMERA`. (Not the case for the CZUR, see its protocol doc.)
2. **Polled extension-unit control**: read every selector with `czur_xu.py get` before and after
   pressing the pedal and look for a changing byte. `tools/czur_xu.py keys` shows how polling and
   acknowledging work for the CZUR.
3. **Capture the vendor software** on Windows with USBPcap + Wireshark while pressing the pedal,
   then decode the control transfers with `tools/usbparse.py capture.pcapng`. The protocol doc
   describes the full method.

### 3. Add a profile

In `crates/foliod/src/device/profile.rs`:

```rust
pub const ACME_X1: DeviceProfile = DeviceProfile {
    id: "acme-x1",
    name: "ACME BookCam X1",
    usb_vendor: 0x1234,
    usb_product: 0x5678,
    xu_guid: "…",                       // the vendor extension unit, lowercase with dashes
    capture: (4000, 3000),              // MJPEG size that still streams at a usable rate
    pedal: PedalMethod::XuPoll {
        cmd: XuCommand { selector: 0x11, payload: &[0x7a, 0x20, 0x00, 0xa7] },
        pressed_byte: 2,
    },
    focus_start: None,
    focus_query: None,
    firmware: None,
};

pub const KNOWN: &[DeviceProfile] = &[CZUR_ET13S, ACME_X1];
```

Add the USB id to `packaging/udev/70-folio.rules`, too.

If the device needs something the profile cannot express (another pedal mechanism, a different
command framing), extend `PedalMethod` or `DeviceProfile` with a new variant. Keep model-specific
logic as data where you can.

### 4. Document it

Add `docs/protocol/<vendor>-<model>.md` (use the CZUR document as a template: device overview,
video modes with measured frame rates, command channel, selector table, startup sequence, open
questions) and a row in the table above. Put small sample captures in `captures/` if they contain
nothing personal.

### Choosing the capture resolution

Prefer the largest MJPEG size that still streams at **≥ 5 fps**: capture then takes the next frame
instantly and the preview stays smooth. Measure with:

```sh
v4l2-ctl -d /dev/video0 --set-fmt-video=width=4608,height=3456,pixelformat=MJPG \
         --stream-mmap --stream-count=50
```
