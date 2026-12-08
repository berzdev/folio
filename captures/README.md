# USB captures

USBPcap captures of the vendor software on Windows with a CZUR Shine Ultra Pro, filtered to the
scanner's control and interrupt transfers (no isochronous video). They are the evidence for
[docs/protocol/czur-shine-ultra-pro.md](../docs/protocol/czur-shine-ultra-pro.md).

| File | Content |
|---|---|
| `ctrl_open.pcapng` | opening the scan preview: probe/commit, firmware read, autofocus, start of pedal polling |
| `btn3.pcapng` | three foot-pedal presses (status interrupts + polling replies `7a 20 01 a7`) |
| `ctrl.pcapng` | preview open while toggling the light and turning the brightness wheel: no USB events |

Decode the UVC class requests with `python3 tools/usbparse.py <file>` or open them in Wireshark.
