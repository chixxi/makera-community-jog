#!/usr/bin/env python3
"""Drive a devtools build over USB.  drive.py PORT OUTDIR 'cmd; cmd; ...'
  tap X Y | hold X Y SECS | swipe X0 Y0 X1 Y1 | knob N [GAP] | wait S | shot NAME | reset"""
import serial, sys, time, struct, zlib, re
port, out, script = sys.argv[1:4]
s = serial.Serial(); s.port = port; s.baudrate = 115200; s.timeout = 0.05; s.dtr = False; s.rts = False; s.open()
log = bytearray()
def pump(t):
    e = time.time() + t
    while time.time() < e: log.extend(s.read(8192))
def send(l): s.write((l + "\n").encode()); s.flush()
def png(name, raw):
    rows = bytearray()
    for y in range(360):
        rows.append(0)
        for x in range(360):
            v = raw[(y*360+x)*2] << 8 | raw[(y*360+x)*2+1]
            if (x-179.5)**2 + (y-179.5)**2 > 181**2: rows += b"\x18\x18\x18"; continue
            rows += bytes(((v >> 11)*255//31, (v >> 5 & 63)*255//63, (v & 31)*255//31))
    ch = lambda t, d: struct.pack(">I", len(d)) + t + d + struct.pack(">I", zlib.crc32(t+d))
    open(f"{out}/{name}.png", "wb").write(b"\x89PNG\r\n\x1a\n" + ch(b"IHDR", struct.pack(">IIBBBBB", 360, 360, 8, 2, 0, 0, 0)) + ch(b"IDAT", zlib.compress(bytes(rows))) + ch(b"IEND", b""))
def shot(name):
    for _ in range(3):
        pump(0.05); mark = len(log); send("s"); e = time.time() + 6; need = 360*360*2
        while time.time() < e:
            log.extend(s.read(16384)); i = log.find(b"<<SHOT>>", mark)
            if i >= 0 and len(log) >= i + 8 + need:
                raw = bytes(log[i+8:i+8+need]); del log[i:i+8+need]
                return png(name, raw)
        print("retry", name)
for c in script.split(";"):
    p = c.split()
    if not p: continue
    a = [float(v) if re.match(r"-?[\d.]+$", v) else v for v in p[1:]]
    if p[0] == "tap": send(f"t {a[0]} {a[1]} 1"); pump(0.06); send(f"t {a[0]} {a[1]} 0"); pump(0.05)
    elif p[0] == "down": send(f"t {a[0]} {a[1]} 1")
    elif p[0] == "up": send(f"t {a[0]} {a[1]} 0")
    elif p[0] == "hold": send(f"t {a[0]} {a[1]} 1"); pump(a[2]); send(f"t {a[0]} {a[1]} 0")
    elif p[0] == "swipe":
        for i in range(11): send(f"t {a[0]+(a[2]-a[0])*i/10} {a[1]+(a[3]-a[1])*i/10} 1"); pump(0.016)
        send(f"t {a[2]} {a[3]} 0")
    elif p[0] == "knob":
        for _ in range(abs(int(a[0]))): send(f"k {1 if a[0] > 0 else -1}"); pump(a[1] if len(a) > 1 else 0.03)
    elif p[0] == "fake": send("m " + c.split(None, 1)[1].strip()); pump(0.05)
    elif p[0] == "raw": send(c.split(None, 1)[1].strip()); pump(0.05)
    elif p[0] == "wait": pump(a[0])
    elif p[0] == "shot": shot(p[1])
    elif p[0] == "reset": s.setRTS(True); time.sleep(.1); s.setRTS(False)
pump(0.2)
for l in log.decode("utf8", "replace").splitlines():
    if re.search(r"the_knob|PANIC|FATAL|Guru|Backtrace|wifi|disconnect|abort|rst:", l): print(l[:400])
