"""Opt-in Linux recording smoke test, from the workspace root:

    cargo build --locked -p glint
    python3 apps/glint/tests/linux_recording.py

Requires dbus-python, PyGObject, dbus-run-session, xvfb-run, xauth, xdotool,
software OpenGL, PipeWire (including pw-dump), WirePlumber 0.5+, GStreamer
(gst-launch-1.0, videotestsrc, pipewiresink), ffprobe and FFmpeg with libx264.
Only the ScreenCast portal and tray host are simulated. No desktop required.
"""

import json
import os
import signal
import socket
import subprocess as sp
import sys
import tempfile
import threading
import time
from contextlib import contextmanager, suppress
from pathlib import Path
from queue import Queue

import dbus
import dbus.mainloop.glib
import dbus.service
from gi.repository import GLib


SCRIPT = Path(__file__).resolve()
GLINT = SCRIPT.parents[3] / "target/debug/glint"
DESKTOP = "/org/freedesktop/portal/desktop"
CAST = "org.freedesktop.portal.ScreenCast"
WATCHER = "org.kde.StatusNotifierWatcher"


def isolated():
    if not GLINT.is_file():
        sys.exit("build target/debug/glint first")
    with tempfile.TemporaryDirectory(prefix="glint-test-", dir="/tmp") as home:
        env = dict(PATH=os.environ["PATH"], HOME=home, TMPDIR=home,
                   GIO_USE_VFS="local", LIBGL_ALWAYS_SOFTWARE="1", XDG_SESSION_TYPE="x11",
                   DBUS_SYSTEM_BUS_ADDRESS=f"unix:path={home}/no-system-bus")
        for key in ("RUNTIME_DIR", "CONFIG_HOME", "DATA_HOME", "CACHE_HOME", "STATE_HOME"):
            path = Path(home) / key.lower()
            path.mkdir(mode=0o700)
            env["XDG_" + key] = str(path)

        # A separate group also bounds wrappers, the encoder and grandchildren
        # if the driver hangs or is interrupted during startup.
        args = ["xvfb-run", "-a", "-s", "-screen 0 640x480x24 -nolisten tcp",
                "dbus-run-session", "--", sys.executable, SCRIPT, "--inside", home]
        child = sp.Popen(args, cwd=home, env=env, start_new_session=True)
        try:
            return child.wait(timeout=100)
        finally:
            with suppress(ProcessLookupError):
                os.killpg(child.pid, signal.SIGTERM)
            try:
                child.wait(timeout=3)
            finally:
                with suppress(ProcessLookupError):
                    os.killpg(child.pid, signal.SIGKILL)
                child.wait(timeout=2)


@contextmanager
def running(*args):
    child = sp.Popen(args)
    try:
        yield child
    finally:
        child.terminate()
        try:
            child.wait(timeout=2)
        except sp.TimeoutExpired:
            child.kill()
            child.wait(timeout=2)


def command(*args):
    return sp.check_output(args, timeout=10)


def eventually(description, check):
    deadline = time.monotonic() + 10
    while time.monotonic() < deadline:
        if result := check():
            return result
        time.sleep(0.05)
    raise TimeoutError(description)


class Session(dbus.service.Object):
    @dbus.service.method("org.freedesktop.portal.Session")
    def Close(self):
        self.remove_from_connection()


class Request(dbus.service.Object):
    @dbus.service.signal("org.freedesktop.portal.Request", signature="ua{sv}")
    def Response(self, status, results):
        pass


def respond(bus, sender, options, results):
    path = f"{DESKTOP}/request/{sender}/{options['handle_token']}"
    request = Request(bus, path)

    def send():
        request.Response(0, results)
        request.remove_from_connection()

    GLib.idle_add(send)
    return path


class Portal(dbus.service.Object):
    def __init__(self, bus, node, remote):
        self.node = node
        self.remote = remote
        self.source_type = None
        super().__init__(dbus.service.BusName("org.freedesktop.portal.Desktop", bus), DESKTOP)

    @dbus.service.method(dbus.PROPERTIES_IFACE, in_signature="ss", out_signature="v")
    def Get(self, interface, key):
        return self.GetAll(interface)[key]

    @dbus.service.method(dbus.PROPERTIES_IFACE, in_signature="s", out_signature="a{sv}")
    def GetAll(self, interface):
        return {"version": dbus.UInt32(4), "AvailableSourceTypes": dbus.UInt32(3),
                "AvailableCursorModes": dbus.UInt32(3)}

    @dbus.service.method(CAST, in_signature="a{sv}", out_signature="o", sender_keyword="sender")
    def CreateSession(self, options, sender):
        self.sender = sender[1:].replace(".", "_")
        path = f"{DESKTOP}/session/{self.sender}/{options['session_handle_token']}"
        self.session = Session(self.connection, path)
        return respond(self.connection, self.sender, options, {"session_handle": path})

    @dbus.service.method(CAST, in_signature="oa{sv}", out_signature="o")
    def SelectSources(self, session, options):
        assert not options["multiple"] and options["types"] == 3 and options["cursor_mode"] == 2
        return respond(self.connection, self.sender, options, {})

    @dbus.service.method(CAST, in_signature="osa{sv}", out_signature="o")
    def Start(self, session, parent, options):
        stream = (self.node, {"source_type": dbus.UInt32(self.source_type)})
        streams = dbus.Array([stream], signature="(ua{sv})")
        return respond(self.connection, self.sender, options, {"streams": streams})

    @dbus.service.method(CAST, in_signature="oa{sv}", out_signature="h")
    def OpenPipeWireRemote(self, session, options):
        with socket.socket(socket.AF_UNIX) as sock:
            sock.settimeout(2)
            sock.connect(str(self.remote))
            return dbus.types.UnixFd(sock.fileno())


class Watcher(dbus.service.Object):
    def __init__(self, bus):
        self.items = Queue()
        super().__init__(dbus.service.BusName(WATCHER, bus), "/StatusNotifierWatcher")

    @dbus.service.method(WATCHER, in_signature="s")
    def RegisterStatusNotifierItem(self, name):
        self.items.put(str(name))

    @dbus.service.method(dbus.PROPERTIES_IFACE, in_signature="ss", out_signature="v")
    def Get(self, interface, key):
        assert interface == WATCHER and key == "IsStatusNotifierHostRegistered"
        return True

    def check_menu(self):
        name = self.items.get(timeout=5)
        menu = self.connection.get_object(name, "/MenuBar", introspect=False)

        def has_stop():
            _, root = menu.GetLayout(0, 1, ["label"], dbus_interface="com.canonical.dbusmenu",
                                     signature="iias", timeout=2)
            return any(item[1].get("label") == "stop recording" for item in root[2])

        eventually(f"{name} missing stop recording", has_stop)


def pick(pid, mode):
    window = command("xdotool", "search", "--onlyvisible", "--sync", "--all",
                     "--pid", str(pid), "--name", "^glint$").splitlines()[0]
    # Xvfb has no window manager to honor the fullscreen request.
    command("xdotool", "windowmove", window, "0", "0", "windowsize", window, "640", "480",
            "windowfocus", window, "sleep", "0.5")
    if mode == "monitor":
        command("xdotool", "key", "Return")
    else:
        command("xdotool", "mousemove", "160", "120", "sleep", "0.15", "mousedown", "1",
                "sleep", "0.15", "mousemove", "480", "360", "sleep", "0.2", "mouseup", "1")


def recording(runtime):
    with socket.socket(socket.AF_UNIX) as sock:
        sock.settimeout(1)
        try:
            sock.connect(str(runtime / "glint-record.sock"))
        except FileNotFoundError:
            return None
        sock.sendall(b"?")
        sock.shutdown(socket.SHUT_WR)
        with sock.makefile("rb") as reply:
            status = reply.read(64)
        return status[:32] if status[32:] == b"Recording" else None


def verify(home, mode, previous):
    files = set(home.rglob("*.mp4"))
    path, = files - previous
    history = home / "config_home/glint/history.jsonl"
    entries = [json.loads(line) for line in history.read_text().splitlines()]
    assert len(entries) == len(files) == len(previous) + 1, entries
    assert {e["path"] for e in entries} == set(map(str, files)), entries
    entry, = [e for e in entries if e["path"] == str(path)]
    assert entry["kind"] == "recording" and entry["size"] == path.stat().st_size > 0, entry
    assert path.stat().st_mode & 0o777 == 0o600

    probe = json.loads(command("ffprobe", "-v", "error", "-show_streams", "-show_entries",
                               "packet=pts_time", "-of", "json", path))
    video, = probe["streams"]
    w, h = video["width"], video["height"]
    assert (w, h) == ((160, 120) if mode == "region" else (320, 240)), video
    assert video["codec_name"] == "h264" and video["pix_fmt"] == "yuv420p", video
    assert video["avg_frame_rate"] == "30/1", video
    pts = [float(p["pts_time"]) for p in probe["packets"]]
    assert all(abs(t - i / 30) < 0.001 for i, t in enumerate(pts)), pts
    ms = float(video["duration"]) * 1000
    assert ms >= 4900 and abs(ms - entry["duration_ms"]) < 35, (ms, entry)

    rgb = command("ffmpeg", "-v", "error", "-xerror", "-i", path, "-f", "rawvideo",
                  "-pix_fmt", "rgb24", "-")
    assert len(rgb) == w * h * 3 * len(pts) > 0
    # SMPTE75: white, yellow, cyan, green, magenta, red, blue. Check inside
    # each stripe, including the two partial stripes at the crop boundaries.
    bars = [0b111, 0b110, 0b011, 0b010, 0b101, 0b100, 0b001]
    for i in range(len(pts)):
        for x in range(4, w, 8):
            source_x = x + (80 if mode == "region" else 0)
            if min(abs(source_x - k * 320 / 7) for k in range(1, 7)) < 5:
                continue  # chroma subsampling near transitions
            offset = 3 * ((i * h + h // 2) * w + x)
            r, g, b = rgb[offset:offset + 3]
            color = 4 * (r > 100) + 2 * (g > 100) + (b > 100)
            assert color == bars[source_x * 7 // 320], (mode, i, x, r, g, b)
    print(f"{mode}: {w}x{h}, {len(pts)} frames, history {entry['duration_ms']} ms", flush=True)


def exercise(home, runtime, portal, watcher):
    for mode in ("window", "monitor", "region"):
        portal.source_type = 2 if mode == "window" else 1
        previous = set(home.rglob("*.mp4"))
        with running(GLINT, "--record") as owner:
            if mode != "window":
                pick(owner.pid, mode)
            session = eventually(f"{mode} did not start", lambda: recording(runtime))
            start = time.monotonic()
            if mode == "window":
                for _ in range(2):
                    with running(GLINT):
                        watcher.check_menu()
                    assert recording(runtime) == session
                print("tray restart: both menus found the live recording", flush=True)
            time.sleep(max(0, start + 5 - time.monotonic()))
            assert recording(runtime) == session
            sp.run([GLINT, "--stop-recording"], check=True, timeout=12)
            assert owner.wait(timeout=5) == 0
        verify(home, mode, previous)


def generated_node():
    for item in json.loads(command("pw-dump")):
        props = item.get("info", {}).get("props", {})
        if props.get("node.name") == "glint-test-bars":
            return item["id"]


def inside(home):
    runtime = home / "runtime_dir"
    assert Path.home() == home == Path.cwd() and Path(os.environ["XDG_RUNTIME_DIR"]) == runtime
    assert Path(os.environ["XAUTHORITY"]).is_relative_to(home) and "WAYLAND_DISPLAY" not in os.environ
    assert command("xdotool", "getdisplaygeometry").strip() == b"640 480"
    dbus.mainloop.glib.DBusGMainLoop(set_as_default=True)
    bus = dbus.SessionBus()
    loop = GLib.MainLoop()
    thread = threading.Thread(target=loop.run, daemon=True)
    thread.start()
    remote = runtime / "pipewire-0"
    try:
        with running("pipewire"):
            eventually("private PipeWire socket", remote.is_socket)
            with running("wireplumber", "-p", "policy"), running(
                "gst-launch-1.0", "-q", "videotestsrc", "is-live=true", "pattern=smpte75", "!",
                "video/x-raw,format=BGRx,width=320,height=240,framerate=30/1", "!",
                "pipewiresink", "mode=provide",
                "stream-properties=props,node.name=glint-test-bars,media.class=Video/Source",
            ):
                node = eventually("generated video source", generated_node)
                exercise(home, runtime, Portal(bus, node, remote), Watcher(bus))
    finally:
        loop.quit()
        thread.join(timeout=2)


if __name__ == "__main__":
    if not __debug__:
        sys.exit("assertions must be enabled")
    signal.signal(signal.SIGTERM, lambda *_: sys.exit(1))
    if len(sys.argv) == 1:
        sys.exit(isolated())
    if len(sys.argv) != 3 or sys.argv[1] != "--inside":
        sys.exit(__doc__)
    inside(Path(sys.argv[2]))
