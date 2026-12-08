# CZUR Shine Ultra Pro — USB protocol

Reference for the USB interface of the CZUR Shine Ultra Pro book scanner (USB product
string `ET13S`, model string `S1300`). Everything here was verified on real hardware, on
Windows (USB capture of the vendor software) and on Linux (direct access via `uvcvideo`).

> **TL;DR** — It is a standard UVC camera (MJPEG up to 4608×3456). The foot pedal and
> autofocus are vendor commands on a UVC *extension unit*: framed payloads `7a … a7` via
> `SET_CUR` / `GET_CUR`. Light and brightness are hardware-only. No driver, no SDK and no
> online activation are needed.

- [Device overview](#device-overview)
- [Video](#video)
- [Command channel](#command-channel)
- [Selector reference](#selector-reference)
- [Foot pedal](#foot-pedal)
- [Autofocus](#autofocus)
- [Startup sequence of the vendor software](#startup-sequence-of-the-vendor-software)
- [Linux access](#linux-access)
- [Open questions](#open-questions)
- [How this was found](#how-this-was-found)

## Device overview

| | |
|---|---|
| USB ID | `1e4f:1309` (vendor 0x1e4f, product "ET13S") |
| Chip / firmware | Sonix UVC bridge, firmware `YHW_SH1600_2021.04.02A_V316` |
| Video | USB Video Class 1.x, **MJPEG only**, up to 4608×3456 |
| Audio | "CZUR USB HD MIC" (USB Audio Class 1), not used by folio |
| Extension units | `{46394292-0cd0-4ae3-8783-3133f9eaaa3b}` — unit 2, Sonix generic (10 controls)<br>`{63610682-5070-49ab-b8cc-b3855e8d221d}` — **unit 9, CZUR command channel** (10 controls) |
| Controls on the device | foot pedal (USB), light on/off switch and brightness wheel (**hardware only**) |

Unit IDs are those of the tested firmware. Software should look them up by GUID in the
configuration descriptor (folio does), not hard-code them.

## Video

Plain UVC: any V4L2 / Media Foundation / AVFoundation client can stream it.

| Resolution | Continuous rate (measured, Linux) | JPEG size |
|---|---|---|
| 4608×3456 (16 MP) | ≈ 7–7.5 fps | ≈ 1.8–1.9 MB |
| 4160×3120 | ≈ 7 fps (vendor software preview mode) | |
| 3672×2754 | ≈ 13.9 fps | |
| 2048×1536 | ≈ 14.6 fps | |

- Frames are complete baseline JFIF files **including Huffman tables** (DHT). They can be
  stored as-is without decoding — folio keeps them as the lossless archival master.
- At 7 fps full resolution the camera can stream continuously, so "taking a picture" is
  just picking the next frame. No mode switch, no still-image pipeline, no delay.
- The vendor software previews at format index 2, frame index 14 (4160×3120),
  `dwFrameInterval` 1428571 (7 fps).

## Command channel

All vendor commands are UVC class requests on extension unit
`{63610682-5070-49ab-b8cc-b3855e8d221d}` (unit 9):

| Request | Code | Use |
|---|---|---|
| `SET_CUR` | `0x01` | send a command |
| `GET_CUR` | `0x81` | read state |
| `GET_LEN` | `0x85` | payload length of a selector |
| `GET_INFO` | `0x86` | capabilities of a selector |

The control *selector* is the command id. Payloads are **framed**: the first byte is `0x7a`,
the last byte is `0xa7`, the second byte is a command group (`0x20` pedal, `0x21` focus,
`0x10` info).

On Windows the vendor software sends them as DirectShow `IKsControl` properties on node 2
(`KSPROPERTY_TYPE_SET|TOPOLOGY` = `0x10000002`, `GET|TOPOLOGY` = `0x10000001`), property id
= selector.

## Selector reference

Unit 9 (`{63610682-…}`):

| Sel | Len | Dir | Meaning | Payload |
|---|---|---|---|---|
| `0x11` | 4 | SET / GET | **Foot pedal** | `7a 20 SS a7`, SS = 1 after a press |
| `0x12` | 6 | SET | **Start autofocus** | `7a 21 TT PP 00 a7` (vendor: TT=2, PP=0) |
| `0x12` | 6 | GET | **Focus state** | `7a 21 TT PP ST a7`, PP = lens position, ST = 1 settled |
| `0x1d` | 30 | GET | **Firmware version** | `7a 10` + ASCII, e.g. `YHW_SH1600_2021.04.02A_V316` |
| `0x1f` | 5 | GET | **Model** | ASCII `S1300` |
| `0x14` | 5 | SET | unknown; vendor sends `7a 10 9e 01 a7` only for another device type | — |
| `0x02` `0x09` `0x0a` `0x0b` `0x0e` `0x0f` `0x10` `0x19` `0x1e` | | GET | readable, meaning unknown | — |

Unit 2 (Sonix generic XU) exposes the usual Sonix ASIC register access; it is not needed.

## Foot pedal

The pedal is reported **two ways**:

1. **UVC status interrupt** on endpoint `0x81`: `02 01 00 01`
   (bStatusType 2 = VideoStreaming, bOriginator 1, bEvent 0 = button, bValue 1 = pressed).
   This is the standard UVC still-image button. However, the streaming interface's input
   header says `bTriggerSupport = 0`, so Linux `uvcvideo` creates **no** input device
   (`KEY_CAMERA`) for it.
2. **Latched state on selector `0x11`** — what the vendor software uses and what folio uses:

```
once:            SET_CUR sel 0x11  7a 20 00 a7        arm / clear
every ~100 ms:   GET_CUR sel 0x11  → 7a 20 00 a7      idle
                                   → 7a 20 01 a7      pressed since last clear
on press:        SET_CUR sel 0x11  7a 20 00 a7        acknowledge
```

The press is *latched*: a short tap is never missed even with slow polling. Each press
produced exactly one interrupt and one `01` reading in the captures (3 presses, 3 events).

Verified on Linux with the video stream running. Whether the latch also works with the
stream stopped is untested (folio streams continuously, so it does not matter for folio).

## Autofocus

```
SET_CUR sel 0x12  7a 21 02 00 00 a7          start (type 2, position 0)
GET_CUR sel 0x12  → 7a 21 02 PP 00 a7         focusing
                  → 7a 21 02 29 01 a7         settled (position 0x29 = 41)
```

The vendor software polls about every 500 ms; settling takes 1–2 s. The lens position for a
book on the mat was around 40–41. folio exposes this as `POST /api/device/focus`.

## Startup sequence of the vendor software

Captured when opening the scan preview:

1. UVC probe/commit on the streaming interface: format 2, frame 14 (4160×3120), 7 fps.
2. `GET_CUR sel 0x1d` → firmware version.
3. `SET_CUR sel 0x12 7a 21 02 00 00 a7` → start autofocus.
4. `GET_CUR sel 0x12` every ~500 ms until state = 1.
5. Pedal polling on `sel 0x11` every ~100 ms.

Besides that the vendor software checks the serial number online (`vfy_sn.do`) and talks to
the camera through the Sonix SDK (`SonixCamera.dll`). Neither is required to use the device.

## Light and brightness

The light switch and brightness wheel produce **no USB traffic at all** (90 s capture with
the preview open, light toggled 3× and wheel moved end to end: no interrupt, no change in
any polled value). They act directly on the LEDs. Software cannot and need not control them.

## Linux access

```c
struct uvc_xu_control_query {
    __u8  unit;      // 9
    __u8  selector;  // e.g. 0x11
    __u8  query;     // UVC_SET_CUR 0x01 / UVC_GET_CUR 0x81
    __u16 size;      // payload length from the table above
    __u8 *data;
};
ioctl(fd, UVCIOC_CTRL_QUERY, &q);   // _IOWR('u', 0x21, struct uvc_xu_control_query)
```

- `fd` is the open capture node (`/dev/videoN`). The same fd can stream at the same time.
- The unit id comes from the raw descriptors (`/sys/bus/usb/devices/<dev>/descriptors`):
  class-specific interface descriptor (`0x24`), subtype `0x06` (extension unit), `bUnitID` at
  offset 3, GUID at offsets 4–19 (little-endian fields).
- Access needs read/write on the device node (group `video` or the udev rule in
  `packaging/udev/`).

Tools in this repository:

```sh
python3 tools/czur_xu.py info          # list extension units + readable selectors
python3 tools/czur_xu.py get 0x1d 30   # firmware (unit found by GUID)
python3 tools/czur_xu.py keys          # live pedal monitor
```

`tools/usbparse.py` decodes UVC control transfers from USBPcap/Wireshark `pcapng` files;
the raw captures used for this document are in `captures/`.

## Open questions

1. Does the pedal latch work while not streaming?
2. Is the JPEG quality adjustable? (~1.8 MB per 16 MP frame is fairly strong compression.)
   The UVC `wCompQuality` field and the unknown selectors are candidates.
3. Meaning of the remaining readable selectors.

Contributions with captures are welcome — see [adding a device](../devices/README.md).

## How this was found

1. Static analysis of the Windows vendor software (CZUR Shine 2.2) with Ghidra:
   `LibCDL.dll` (device library, pedal thread `CDL_StartDetectHardwareScan`) and the main
   executable (focus and info commands), plus the software's own log files.
2. USB captures (USBPcap + Wireshark) of the vendor software while opening the preview,
   pressing the pedal, toggling the light and turning the wheel.
3. Replay on Linux through `UVCIOC_CTRL_QUERY` (`tools/czur_xu.py`).

This was done for interoperability. No vendor code, binaries or firmware are included in this
repository; the captures in `captures/` contain only the scanner's own USB control traffic.

Older CZUR models use a different path: they read a Sonix ASIC register through the Sonix
XU `{28f03370-6311-4a2e-ba2c-6890eb334016}` (selector 1). The ET13S does not have that unit.
Laser-based dewarping in the vendor software belongs to other models (ET16/ET18).

This project is not affiliated with CZUR. "CZUR" is a trademark of its owner and is used here
only to identify compatible hardware.
