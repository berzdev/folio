#!/usr/bin/env python3
"""Print the UVC class requests and interrupt transfers of a USBPcap capture (pcapng).

Decodes control transfers to the scanner's UVC units (SET_CUR / GET_CUR / GET_LEN ... with
unit, interface, selector and payload) and interrupt packets (e.g. the pedal/button), with
timestamps relative to the first packet. Used to reverse-engineer the CZUR extension unit
from captures made on Windows (see captures/ and docs/protocol/).

Usage: tools/usbparse.py CAPTURE.pcapng
"""
import struct,sys
def pcapng(path):
    d=open(path,'rb').read(); i=0; tsres=1e-6
    while i<len(d):
        bt,bl=struct.unpack_from('<II',d,i)
        if bt==6:
            _,hi,lo,cl,ol=struct.unpack_from('<IIIII',d,i+8)
            yield ((hi<<32)|lo)*tsres, d[i+28:i+28+cl]
        i+=bl
if len(sys.argv)!=2 or sys.argv[1] in ('-h','--help'):
    sys.exit(__doc__.strip().splitlines()[-1])
pending={}
t0=None
for ts,p in pcapng(sys.argv[1]):
    hl,irp,st,fn,info,bus,dev,ep,tt,dl=struct.unpack_from('<HQIHBHHBBI',p,0)
    if tt!=2 and tt!=1: continue
    if t0 is None: t0=ts
    t=ts-t0
    if tt==1:
        print(f"{t:9.3f} INTERRUPT ep=0x{ep:02x} {p[hl:].hex(' ')}"); continue
    stage=p[27]; data=p[hl:]
    if stage==0 and len(data)>=8:
        rt,req,wv,wi,wl=struct.unpack_from('<BBHHH',data,0)
        pending[irp]=(rt,req,wv,wi,wl,data[8:])
    elif stage in (1,2,3) and irp in pending:
        rt,req,wv,wi,wl,out=pending.pop(irp)
        if rt&0x60!=0x20: continue
        names={0x01:'SET_CUR',0x81:'GET_CUR',0x82:'GET_MIN',0x83:'GET_MAX',0x85:'GET_LEN',0x86:'GET_INFO',0x87:'GET_DEF'}
        payload= out if rt==0x21 else data
        print(f"{t:9.3f} {names.get(req,hex(req)):8s} unit={wi>>8} if={wi&0xff} sel=0x{wv>>8:02x} len={wl} {payload.hex(' ')}")
