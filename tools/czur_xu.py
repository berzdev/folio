#!/usr/bin/env python3
"""CZUR/Sonix UVC extension-unit probe for Linux (uvcvideo UVCIOC_CTRL_QUERY).

Reverse-engineered from CZUR Shine V2.2 (LibCDL.dll):
  - XU GUID {63610682-5070-49ab-b8cc-b3855e8d221d} carries framed commands 0x7a ... 0xa7
  - key/pedal poll (device types 0xd/0xe/0x11): selector 0x11, 4 bytes
      SET 7a 20 00 a7 ; GET -> byte[2] != 0 means pressed ; SET 7a 20 00 a7 to clear

Usage:
  czur_xu.py info   [-d /dev/video0]
  czur_xu.py get    SEL LEN
  czur_xu.py set    SEL HEXBYTES          e.g. set 0x11 7a2000a7
  czur_xu.py xfer   SEL HEXBYTES          SET then GET same length
  czur_xu.py keys                         poll buttons/pedal every 100 ms
"""
import argparse, ctypes, fcntl, glob, os, re, subprocess, sys, time

XU_GUID_CMD = "63610682-5070-49ab-b8cc-b3855e8d221d"
XU_GUID_SONIX = "46394292-0cd0-4ae3-8783-3133f9eaaa3b"

SET_CUR, GET_CUR, GET_MIN, GET_MAX, GET_RES, GET_LEN, GET_INFO, GET_DEF = 0x01, 0x81, 0x82, 0x83, 0x84, 0x85, 0x86, 0x87


class XuQuery(ctypes.Structure):
    _fields_ = [("unit", ctypes.c_uint8), ("selector", ctypes.c_uint8), ("query", ctypes.c_uint8),
                ("size", ctypes.c_uint16), ("data", ctypes.c_void_p)]


def _IOWR(t, nr, size):
    return (3 << 30) | (size << 16) | (ord(t) << 8) | nr


UVCIOC_CTRL_QUERY = _IOWR("u", 0x21, ctypes.sizeof(XuQuery))


def find_units():
    """Return {guid: unit_id} by parsing the device's raw configuration descriptor from sysfs."""
    units = {}
    for dev in glob.glob("/sys/bus/usb/devices/*"):
        try:
            if open(f"{dev}/idVendor").read().strip() != "1e4f":
                continue
            raw = open(f"{dev}/descriptors", "rb").read()
        except OSError:
            continue
        i = 0
        while i < len(raw) - 2:
            ln, typ = raw[i], raw[i + 1]
            if ln == 0:
                break
            # CS_INTERFACE (0x24), VC_EXTENSION_UNIT (0x06)
            if typ == 0x24 and raw[i + 2] == 0x06 and ln >= 24:
                unit = raw[i + 3]
                g = raw[i + 4:i + 20]
                guid = "%08x-%04x-%04x-%s-%s" % (int.from_bytes(g[0:4], "little"), int.from_bytes(g[4:6], "little"),
                                                 int.from_bytes(g[6:8], "little"), g[8:10].hex(), g[10:16].hex())
                units[guid] = unit
            i += ln
    return units


class Xu:
    def __init__(self, dev, unit):
        self.fd = os.open(dev, os.O_RDWR)
        self.unit = unit

    def q(self, sel, query, size, data=b""):
        buf = (ctypes.c_uint8 * max(size, 1)).from_buffer_copy(data.ljust(max(size, 1), b"\0"))
        x = XuQuery(self.unit, sel, query, size, ctypes.addressof(buf))
        fcntl.ioctl(self.fd, UVCIOC_CTRL_QUERY, x)
        return bytes(buf)[:size]

    def length(self, sel):
        return int.from_bytes(self.q(sel, GET_LEN, 2), "little")

    def get(self, sel, n):
        return self.q(sel, GET_CUR, n)

    def set(self, sel, data):
        self.q(sel, SET_CUR, len(data), data)


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("-d", "--device", default="/dev/video0")
    ap.add_argument("--unit", type=lambda s: int(s, 0), help="override XU unit id")
    ap.add_argument("cmd", choices=["info", "get", "set", "xfer", "keys"])
    ap.add_argument("args", nargs="*")
    a = ap.parse_args()

    units = find_units()
    unit = a.unit if a.unit is not None else units.get(XU_GUID_CMD)
    if a.cmd == "info":
        print("extension units:", {g: u for g, u in units.items()})
    if unit is None:
        sys.exit("command XU not found (scanner not connected?)")
    xu = Xu(a.device, unit)

    if a.cmd == "info":
        for g, u in units.items():
            xu.unit = u
            print(f"--- unit {u} {g}")
            for sel in range(1, 32):
                try:
                    n = xu.length(sel)
                    info = xu.q(sel, GET_INFO, 1)[0]
                    cur = ""
                    if info & 1:
                        try:
                            cur = xu.get(sel, n).hex(" ")
                        except OSError as e:
                            cur = f"(get: {e.strerror})"
                    print(f"  sel 0x{sel:02x} len={n:3d} info=0x{info:02x} {'GET' if info & 1 else ''}{' SET' if info & 2 else ''}  {cur}")
                except OSError:
                    pass
    elif a.cmd == "get":
        print(xu.get(int(a.args[0], 0), int(a.args[1], 0)).hex(" "))
    elif a.cmd == "set":
        xu.set(int(a.args[0], 0), bytes.fromhex(a.args[1]))
        print("ok")
    elif a.cmd == "xfer":
        sel, data = int(a.args[0], 0), bytes.fromhex(a.args[1])
        xu.set(sel, data)
        print(xu.get(sel, len(data)).hex(" "))
    elif a.cmd == "keys":
        clear = bytes.fromhex("7a2000a7")
        xu.set(0x11, clear)
        print("polling buttons/pedal (Ctrl-C to stop)...")
        last = None
        while True:
            r = xu.get(0x11, 4)
            if r != last:
                print(time.strftime("%H:%M:%S"), r.hex(" "), "PRESSED" if r[2] else "")
                last = r
            if r[2]:
                xu.set(0x11, clear)
            time.sleep(0.1)


if __name__ == "__main__":
    main()
