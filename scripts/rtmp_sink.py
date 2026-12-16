"""Servidores RTMP locales de prueba: hacen de «plataformas» y comparan lo recibido.

Uso: python scripts/rtmp_sink.py PUERTO... [--secs N]
Sólo escucha en 127.0.0.1. Al terminar dice si todos los destinos recibieron
exactamente los mismos paquetes de vídeo (= una sola codificación).
"""
import hashlib, json, os, socket, struct, sys, threading, time


def amf(v):
    if v is None: return b"\x05"
    if isinstance(v, (int, float)): return b"\0" + struct.pack(">d", v)
    if isinstance(v, str): return b"\x02" + struct.pack(">H", len(v)) + v.encode()
    return b"\x03" + b"".join(struct.pack(">H", len(k)) + k.encode() + amf(x) for k, x in v.items()) + b"\0\0\x09"


def command(payload):
    n = struct.unpack(">H", payload[1:3])[0]
    name = payload[3:3 + n].decode()
    return name, struct.unpack(">d", payload[4 + n:12 + n])[0]


class Sink(threading.Thread):
    def __init__(self, port):
        super().__init__(daemon=True)
        self.port, self.video, self.audio, self.bytes = port, [], 0, 0
        self.keyframes, self.headers, self.error = 0, [], None
        self.first = self.last = None
        self.srv = socket.create_server(("127.0.0.1", port))

    def read(self, n):
        out = bytearray()
        while len(out) < n:
            part = self.sock.recv(n - len(out))
            if not part: raise EOFError
            out += part
        return bytes(out)

    def send(self, type_id, body, sid=0, csid=3):
        head = bytes([csid]) + b"\0\0\0" + len(body).to_bytes(3, "big") + bytes([type_id]) + struct.pack("<I", sid)
        chunks = [body[i:i + 128] for i in range(0, len(body), 128)]
        self.sock.sendall(head + bytes([0xC0 | csid]).join(chunks))

    def run(self):
        try:
            self.sock, _ = self.srv.accept()
            self.serve()
        except (EOFError, ConnectionError, OSError):
            pass
        except Exception as e:
            self.error = repr(e)

    def serve(self):
        c = self.read(1537)
        self.sock.sendall(b"\x03" + bytes(8) + os.urandom(1528) + c[1:])
        self.read(1536)
        size, st = 128, {}
        while True:
            b = self.read(1)[0]
            fmt, cs = b >> 6, b & 63
            s = st.setdefault(cs, {"buf": bytearray(), "ts": 0, "len": 0, "type": 0, "ext": False})
            if fmt == 0:
                h = self.read(11)
                s.update(ts=int.from_bytes(h[:3], "big"), len=int.from_bytes(h[3:6], "big"), type=h[6], buf=bytearray())
                s["ext"] = s["ts"] == 0xFFFFFF
            elif fmt != 3:
                raise ValueError(f"chunk fmt {fmt} no esperado")
            if s["ext"]: s["ts"] = int.from_bytes(self.read(4), "big")
            s["buf"] += self.read(min(size, s["len"] - len(s["buf"])))
            if len(s["buf"]) < s["len"]: continue
            p, s["buf"] = bytes(s["buf"]), bytearray()
            if s["type"] == 1: size = int.from_bytes(p[:4], "big")
            elif s["type"] == 20: self.reply(*command(p))
            elif s["type"] == 8: self.audio += 1; self.bytes += len(p)
            elif s["type"] == 9: self.on_video(p)

    def reply(self, name, txn):
        if name == "connect":
            self.send(20, amf("_result") + amf(txn) + amf({"fmsVer": "FMS/3,0,1,123"}) +
                      amf({"level": "status", "code": "NetConnection.Connect.Success"}))
        elif name == "createStream":
            self.send(20, amf("_result") + amf(txn) + amf(None) + amf(1))
        elif name == "publish":
            self.send(20, amf("onStatus") + amf(0) + amf(None) +
                      amf({"level": "status", "code": "NetStream.Publish.Start"}), 1)

    def on_video(self, p):
        self.bytes += len(p)
        if len(p) > 1 and not p[0] & 0x80 and p[1] == 0:  # cabecera de códec
            self.headers.append(hashlib.sha256(p).hexdigest()[:12])
            return
        now = time.monotonic()
        self.first = self.first or now
        self.last = now
        self.keyframes += (p[0] >> 4 & 7) == 1
        self.video.append(hashlib.sha256(p).digest())


def main():
    secs, args = 40, sys.argv[1:]
    if "--secs" in args:
        i = args.index("--secs")
        secs = int(args[i + 1]); del args[i:i + 2]
    sinks = [Sink(int(p)) for p in args]
    for s in sinks: s.start()
    print("escuchando", [s.port for s in sinks], flush=True)
    end = time.monotonic() + secs
    while time.monotonic() < end and any(s.is_alive() for s in sinks): time.sleep(0.2)
    for s in sinks:
        t = (s.last - s.first) if s.first and s.last > s.first else 0
        print(json.dumps({"puerto": s.port, "video": len(s.video), "audio": s.audio, "keyframes": s.keyframes,
                          "fps": round((len(s.video) - 1) / t, 2) if t else None,
                          "kbps": round(s.bytes * 8 / t / 1000) if t else None,
                          "cabeceras": s.headers, "error": s.error}))
    a = sinks[0].video
    for s in sinks[1:]:
        common = set(a) & set(s.video)
        # Se comparan en orden desde el primer paquete común (cada uno entra en un keyframe).
        x, y = [h for h in a if h in common], [h for h in s.video if h in common]
        print(f"{sinks[0].port} vs {s.port}: {len(x)} paquetes identicos ({len(common)} contenidos unicos), "
              f"distintos {len(a) - len(x)}/{len(s.video) - len(y)}, mismo orden: {x == y and bool(x)}")


main()
