#!/usr/bin/env python3
"""Show the J-MOUNT pages in a normal browser, without the app.

Serves ../ui and puts dev/stub.js (a stand-in for the app's backend, window.__TAURI__) into every .html page.
    python3 app/j-mount/dev/preview.py [port]        then open http://localhost:8765/index.html
Stand-in switches: ?__idle=1 (nothing moving), ?__many=40 (many drives). It records calls in window.__calls,
page errors in window.__errs and the size a window asks for in window.__setSize.
Templates, name parts and file information come from the real code: the debug build (cargo build in src-tauri) run with
--engine and a throwaway home folder, so nothing of the user's is read or changed.
Nothing here is part of the built app.
"""
import http.server, json, os, shutil, subprocess, sys, tempfile

HERE = os.path.dirname(os.path.abspath(__file__))
ROOT, STUB = os.path.join(HERE, "..", "ui"), os.path.join(HERE, "stub.js")
PORT = int(sys.argv[1]) if len(sys.argv) > 1 else 8765

APP = os.path.join(HERE, "..", "src-tauri", "target", "debug", "j-mount")
HOME = os.path.join(tempfile.gettempdir(), "jmount-preview")


def sandbox():
    """A home folder with three drives (which are local folders), one template of the old kind and a folder to try."""
    shutil.rmtree(HOME, ignore_errors=True)
    d = os.path.join(HOME, "Library/Application Support/j-mount")
    for x in ("config", "bin", "run"):
        os.makedirs(os.path.join(d, x))
    real = os.path.expanduser("~/Library/Application Support/j-mount/bin/rclone")
    os.symlink(real, os.path.join(d, "bin/rclone"))
    open(os.path.join(d, "config/rclone.conf"), "w").write(f"[jmtest]\ntype = alias\nremote = {HOME}/drive\n")
    put = lambda n, v: json.dump(v, open(os.path.join(d, "config", n), "w"))
    put("mounts.json", [{"id": i, "name": n, "dir": f"{HOME}/Mounts/{n}", "remote": "jmtest"} for i, n in (("m2", "Photo Archive"), ("m3", "Weddings <b>2024</b>"), ("m4", "Backups"))])
    put("templates.json", [{"id": "customer-photos", "name": "Customer Photos", "mountId": "m2", "nameMode": "cosessiondb", "pathPattern": "{year}/{session}", "exclude": ["CaptureOne", "Capture One", "*.tmp", "*.tif", "*.psd", "*.psb"], "createAlias": True}])
    for shoot in ("Suzuki+2025-11-02 Nara", "Yamada+2026-04-05 Osaka", "鈴木様_お宮参り_2025年11月2日"):
        f = os.path.join(HOME, "Pictures", shoot, "Selects")
        os.makedirs(f)
        for n in ("a.ARW", "a.jpg", "b.jpg", "Cover.psd", "sub.pdf"):
            open(os.path.join(f, n), "w").write(n)
    os.makedirs(os.path.join(HOME, "drive"))


class Handler(http.server.SimpleHTTPRequestHandler):
    def __init__(self, *a, **k):
        super().__init__(*a, directory=ROOT, **k)

    def send(self, body, kind):
        self.send_response(200)
        self.send_header("Content-Type", kind)
        self.send_header("Cache-Control", "no-store")
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)

    def do_POST(self):
        a = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
        o = subprocess.run([APP, "--engine", self.path.rsplit("/", 1)[1]], input=json.dumps(a), text=True, capture_output=True, env={**os.environ, "HOME": HOME})
        self.send((o.stdout.strip().splitlines() or [json.dumps({"err": o.stderr or "no answer"})])[-1].encode(), "application/json")

    def do_GET(self):
        path = self.path.split("?")[0]
        if path == "/":
            path = "/index.html"
        if path == "/__stub.js":
            return self.send(b"window.__HOME=" + json.dumps(HOME).encode() + b";" + open(STUB, "rb").read(), "text/javascript")
        if path.endswith(".html"):
            page = open(os.path.join(ROOT, path.lstrip("/")), "rb").read()
            return self.send(page.replace(b"<head>", b'<head><meta name="viewport" content="width=device-width"><script src="/__stub.js"></script>', 1), "text/html; charset=utf-8")
        super().do_GET()

    def log_message(self, *a):
        pass


sandbox()
http.server.ThreadingHTTPServer(("127.0.0.1", PORT), Handler).serve_forever()
