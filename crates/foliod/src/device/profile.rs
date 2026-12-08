//! Device profiles: everything model-specific lives here as data.
//!
//! Adding a scanner model = adding one `DeviceProfile` entry (plus a protocol document in
//! `docs/devices/`). The camera backends only need generic UVC + extension-unit access.

/// A framed vendor command sent to / read from a UVC extension unit control.
#[derive(Debug, Clone, Copy)]
pub struct XuCommand {
    pub selector: u8,
    /// Bytes for SET_CUR (also the length used for GET_CUR).
    pub payload: &'static [u8],
}

#[derive(Debug, Clone, Copy)]
pub enum PedalMethod {
    /// Poll a vendor XU control: SET `arm`, then GET periodically; `pressed_byte` != 0 means
    /// pressed; acknowledge by SET `arm` again (CZUR protocol).
    XuPoll { cmd: XuCommand, pressed_byte: usize },
    /// The device has no pedal / button.
    None,
}

#[derive(Debug, Clone, Copy)]
pub struct DeviceProfile {
    /// Stable id used in the API and config (e.g. "czur-et13s").
    pub id: &'static str,
    /// Human-readable name.
    pub name: &'static str,
    pub usb_vendor: u16,
    pub usb_product: u16,
    /// GUID of the vendor extension unit that carries commands (lowercase, dashed).
    pub xu_guid: &'static str,
    /// Capture resolution (MJPEG). The stream always runs at this size so a trigger can take the
    /// next frame immediately.
    pub capture: (u32, u32),
    pub pedal: PedalMethod,
    /// Command that starts the autofocus (optional).
    pub focus_start: Option<XuCommand>,
    /// Command whose GET reply reports focus `[.., .., type, position, state, ..]`.
    pub focus_query: Option<XuCommand>,
    /// GET returns the firmware version as ASCII starting at `firmware_offset`.
    pub firmware: Option<(XuCommand, usize)>,
}

/// CZUR Shine Ultra Pro (USB product "ET13S", firmware YHW_SH1600). See
/// docs/devices/czur-shine-ultra-pro.md.
pub const CZUR_ET13S: DeviceProfile = DeviceProfile {
    id: "czur-et13s",
    name: "CZUR Shine Ultra Pro",
    usb_vendor: 0x1e4f,
    usb_product: 0x1309,
    xu_guid: "63610682-5070-49ab-b8cc-b3855e8d221d",
    capture: (4608, 3456),
    pedal: PedalMethod::XuPoll {
        cmd: XuCommand {
            selector: 0x11,
            payload: &[0x7a, 0x20, 0x00, 0xa7],
        },
        pressed_byte: 2,
    },
    focus_start: Some(XuCommand {
        selector: 0x12,
        payload: &[0x7a, 0x21, 0x02, 0x00, 0x00, 0xa7],
    }),
    focus_query: Some(XuCommand {
        selector: 0x12,
        payload: &[0x7a, 0x21, 0x02, 0x00, 0x00, 0xa7],
    }),
    firmware: Some((
        XuCommand {
            selector: 0x1d,
            payload: &[0u8; 30],
        },
        2,
    )),
};

/// Generic fallback for any UVC camera with MJPEG (document cameras, webcams): no pedal, no
/// vendor commands, capture at the largest MJPEG size the camera offers.
pub const GENERIC_UVC: DeviceProfile = DeviceProfile {
    id: "generic-uvc",
    name: "UVC camera",
    usb_vendor: 0,
    usb_product: 0,
    xu_guid: "",
    capture: (0, 0),
    pedal: PedalMethod::None,
    focus_start: None,
    focus_query: None,
    firmware: None,
};

pub const KNOWN: &[DeviceProfile] = &[CZUR_ET13S];

pub fn by_usb_id(vendor: u16, product: u16) -> Option<&'static DeviceProfile> {
    KNOWN
        .iter()
        .find(|p| p.usb_vendor == vendor && p.usb_product == product)
}
