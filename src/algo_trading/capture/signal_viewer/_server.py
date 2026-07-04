from __future__ import annotations

from dataclasses import dataclass
from datetime import datetime, timezone
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
import tempfile
import threading
from urllib.parse import urlparse

from ._html import _viewer_html

@dataclass
class SignalViewerServer:
    temp_dir: tempfile.TemporaryDirectory[str]
    trace_path: Path
    host: str
    port: int
    title: str
    _httpd: ThreadingHTTPServer | None = None
    _thread: threading.Thread | None = None

    @property
    def url(self) -> str:
        if self._httpd is None:
            return f"http://{self.host}:{self.port}/"
        host, port = self._httpd.server_address[:2]
        return f"http://{host}:{port}/"

    def start(self, *, background: bool = True) -> None:
        if self._httpd is not None:
            if background and self._thread is None:
                self._start_background_thread()
            return
        handler = _viewer_handler(self.trace_path, self.title)
        self._httpd = ThreadingHTTPServer((self.host, self.port), handler)
        self._httpd.daemon_threads = True
        if background:
            self._start_background_thread()

    def serve_forever(self) -> None:
        if self._httpd is None:
            self.start(background=False)
        assert self._httpd is not None
        self._httpd.serve_forever()

    def shutdown(self) -> None:
        if self._httpd is not None:
            if self._thread is not None:
                self._httpd.shutdown()
            self._httpd.server_close()
            self._httpd = None
        if self._thread is not None:
            self._thread.join(timeout=1)
            self._thread = None
        self.temp_dir.cleanup()

    def _start_background_thread(self) -> None:
        assert self._httpd is not None
        self._thread = threading.Thread(
            target=self._httpd.serve_forever,
            name="algo-trading-signal-viewer",
            daemon=True,
        )
        self._thread.start()

def _viewer_timestamp(value: int | str | datetime) -> int | str:
    if isinstance(value, int):
        return value
    if isinstance(value, datetime):
        timestamp = value
        if timestamp.tzinfo is None:
            timestamp = timestamp.replace(tzinfo=timezone.utc)
        return timestamp.astimezone(timezone.utc).isoformat().replace("+00:00", "Z")

    raw = str(value).strip()
    if "T" not in raw and " " in raw:
        head, tail = raw.split(" ", 1)
        raw = f"{head}T{tail}"
    if raw.endswith("Z"):
        raw = f"{raw[:-1]}+00:00"
    parsed = datetime.fromisoformat(raw)
    if parsed.tzinfo is None:
        parsed = parsed.replace(tzinfo=timezone.utc)
    return parsed.astimezone(timezone.utc).isoformat().replace("+00:00", "Z")


def _viewer_handler(trace_path: Path, title: str) -> type[BaseHTTPRequestHandler]:
    page = _viewer_html(title)

    class Handler(BaseHTTPRequestHandler):
        def do_GET(self) -> None:  # noqa: N802
            route = urlparse(self.path).path
            if route in {"", "/"}:
                self._send(200, "text/html; charset=utf-8", page.encode("utf-8"))
                return
            if route == "/trace.json":
                self._send(
                    200,
                    "application/json; charset=utf-8",
                    trace_path.read_bytes(),
                )
                return
            self._send(404, "text/plain; charset=utf-8", b"not found\n")

        def log_message(self, format: str, *args: object) -> None:
            return

        def _send(self, status: int, content_type: str, body: bytes) -> None:
            self.send_response(status)
            self.send_header("Content-Type", content_type)
            self.send_header("Content-Length", str(len(body)))
            self.end_headers()
            self.wfile.write(body)

    return Handler
