#!/usr/bin/env python3
"""Exercise the standalone capture and MCP binaries against local test servers."""

import argparse
import base64
import contextlib
import datetime
import hashlib
import http.client
import http.server
import json
import os
from pathlib import Path
import queue
import signal
import socket
import ssl
import subprocess
import sys
import tempfile
import threading
import time


TOKEN = "aiproxy-test-secret-never-return"
BODY = json.dumps({"access_token": TOKEN, "result": "capture-ok"}).encode()


class Upstream(http.server.BaseHTTPRequestHandler):
    protocol_version = "HTTP/1.1"

    def log_message(self, *_):
        pass

    def do_GET(self):
        if self.path.startswith("/socket"):
            self.websocket()
            return
        body = BODY if self.path != "/large" else b"x" * (1024 * 1024)
        self.send_response(200)
        self.send_header("Content-Type", "application/json" if body == BODY else "text/plain")
        self.send_header("Connection", "close")
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)

    def websocket(self):
        key = self.headers["Sec-WebSocket-Key"]
        accept = hashlib.sha1((key + "258EAFA5-E914-47DA-95CA-C5AB0DC85B11").encode()).digest()
        self.send_response(101)
        self.send_header("Upgrade", "websocket")
        self.send_header("Connection", "Upgrade")
        self.send_header("Sec-WebSocket-Accept", base64.b64encode(accept).decode())
        self.end_headers()
        self.wfile.write(b"\x81" + bytes([len(BODY)]) + BODY)
        self.wfile.write(b"\x88\x02\x03\xe8")
        self.close_connection = True


@contextlib.contextmanager
def upstream(context=None):
    server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Upstream)
    if context:
        server.socket = context.wrap_socket(server.socket, server_side=True)
    with server:
        thread = threading.Thread(target=server.serve_forever, daemon=True)
        thread.start()
        try:
            yield server.server_port
        finally:
            server.shutdown()
            thread.join()


def local_certificate(directory, openssl, name):
    key, cert = directory / f"{name}.key", directory / f"{name}.pem"
    config = directory / "openssl.cnf"
    config.write_text("[req]\ndistinguished_name=dn\nx509_extensions=ext\nprompt=no\n[dn]\nCN=localhost\n"
                      "[ext]\nsubjectAltName=DNS:localhost,IP:127.0.0.1\nbasicConstraints=critical,CA:TRUE\nkeyUsage=critical,keyCertSign,cRLSign\nsubjectKeyIdentifier=hash\n")
    subprocess.run([openssl, "req", "-x509", "-newkey", "rsa:2048", "-nodes", "-days", "1",
                    "-config", str(config), "-keyout", str(key), "-out", str(cert)],
                   capture_output=True, check=True, timeout=30)
    leaf = directory / f"{name}-leaf.pem"
    leaf_key = directory / f"{name}-leaf.key"
    csr = directory / f"{name}.csr"
    extensions = directory / "leaf.cnf"
    # OpenSSL 4 stopped adding key identifiers implicitly (the CA and leaf share a subject here).
    extensions.write_text("subjectAltName=DNS:localhost,IP:127.0.0.1\nbasicConstraints=critical,CA:FALSE\nsubjectKeyIdentifier=hash\nauthorityKeyIdentifier=keyid,issuer\nextendedKeyUsage=serverAuth\n")
    subprocess.run([openssl, "req", "-new", "-newkey", "rsa:2048", "-nodes", "-config", str(config),
                    "-keyout", str(leaf_key), "-out", str(csr)], capture_output=True, check=True, timeout=30)
    subprocess.run([openssl, "x509", "-req", "-in", str(csr), "-CA", str(cert), "-CAkey", str(key),
                    "-CAcreateserial", "-days", "1", "-out", str(leaf), "-extfile", str(extensions)],
                   capture_output=True, check=True, timeout=30)
    context = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
    context.load_cert_chain(leaf, leaf_key)
    return cert, context


def output_lines(stream):
    lines = queue.Queue()

    def read():
        for line in stream:
            lines.put(line)
        lines.put(None)

    threading.Thread(target=read, daemon=True).start()
    return lines


class Mcp:
    def __init__(self, command, stack):
        self.process = stack.enter_context(subprocess.Popen(command, stdin=subprocess.PIPE,
                                                           stdout=subprocess.PIPE, text=True, encoding="utf-8"))
        stack.callback(cleanup, self.process)
        self.lines = output_lines(self.process.stdout)
        self.request_id = 0
        self.response(self.send("initialize", {"protocolVersion": "2024-11-05", "capabilities": {},
                                               "clientInfo": {"name": "headless-smoke", "version": "1"}}))
        self.write({"method": "notifications/initialized"})

    def write(self, message):
        print(json.dumps({"jsonrpc": "2.0", **message}), file=self.process.stdin, flush=True)

    def send(self, method, params=None):
        self.request_id += 1
        self.write({"id": self.request_id, "method": method, "params": params or {}})
        return self.request_id

    def response(self, request):
        while True:
            line = self.lines.get(timeout=20)
            assert line is not None, "MCP exited before sending a response"
            message = json.loads(line)
            if message.get("id") == request:
                assert "result" in message, message
                return message["result"]

    def tool(self, name, **arguments):
        return self.response(self.send("tools/call", {"name": name, "arguments": arguments}))["structuredContent"]

    def data(self, name, **arguments):
        result = self.tool(name, **arguments)
        assert result["ok"], result
        return result["data"]


def cleanup(process):
    if process.poll() is None:
        process.kill()
        process.wait(timeout=10)


def plain_request(proxy_port, origin_port, path):
    connection = http.client.HTTPConnection("127.0.0.1", proxy_port, timeout=6)
    try:
        connection.request("GET", f"http://127.0.0.1:{origin_port}{path}",
                           headers={"Authorization": f"Bearer {TOKEN}"})
        response = connection.getresponse()
        assert response.status == 200
        return response.read()
    finally:
        connection.close()


def tls_request(proxy_port, host, origin_port, path, cert):
    connection = http.client.HTTPSConnection("127.0.0.1", proxy_port, timeout=6,
                                             context=ssl.create_default_context(cafile=str(cert)))
    try:
        connection.set_tunnel(host, origin_port)
        connection.request("GET", path)
        response = connection.getresponse()
        return response.status, response.read()
    finally:
        connection.close()


def websocket_request(proxy_port, origin_port):
    with socket.create_connection(("127.0.0.1", proxy_port), timeout=6) as connection:
        address = f"127.0.0.1:{origin_port}"
        key = base64.b64encode(os.urandom(16)).decode()
        connection.sendall((f"GET ws://{address}/socket HTTP/1.1\r\nHost: {address}\r\n"
                            f"Connection: Upgrade\r\nUpgrade: websocket\r\nSec-WebSocket-Version: 13\r\n"
                            f"Sec-WebSocket-Key: {key}\r\n\r\n").encode())
        with connection.makefile("rb") as response:
            assert b"101" in response.readline()
            while response.readline() not in (b"\r\n", b""):
                pass
            assert response.read(2) == b"\x81" + bytes([len(BODY)])
            assert response.read(len(BODY)) == BODY


def find_session(mcp, path):
    deadline = time.monotonic() + 8
    while time.monotonic() < deadline:
        # Pending sessions are persisted with statusCode 0 before the response
        # body is finalized; wait for a completed session before querying bodies.
        rows = mcp.data("search_sessions", pathContains=path, statusMin=1)["items"]
        if rows:
            return rows[0]["sessionId"]
        time.sleep(0.1)
    raise AssertionError(f"Session {path} was not persisted")


def check_output_path(value, expected):
    path = Path(value)
    assert path.is_absolute() and path.samefile(expected), (value, expected)
    # The temporary test directory uses an ordinary drive path on Windows.
    if os.name == "nt" and len(expected.drive) == 2 and len(str(expected)) < 260:
        assert not value.startswith("\\\\?\\"), value


def open_capture(command, stack, trust):
    environment = dict(os.environ, RUST_LOG="warn", SSL_CERT_FILE=str(trust))
    for key in ("DISPLAY", "WAYLAND_DISPLAY", "SSL_CERT_DIR"):
        environment.pop(key, None)
    process = stack.enter_context(subprocess.Popen(command, stdout=subprocess.PIPE, text=True, encoding="utf-8",
                                                   env=environment, creationflags=(subprocess.CREATE_NEW_PROCESS_GROUP
                                                   if os.name == "nt" else 0)))
    stack.callback(cleanup, process)
    line = output_lines(process.stdout).get(timeout=20)
    assert line, "Capture exited before sending readiness"
    ready = json.loads(line)
    assert ready["event"] == "ready" and ready["proxyUrl"].startswith("http://127.0.0.1:")
    check_output_path(ready["dataDir"], Path(command[command.index("--data-dir") + 1]))
    return process, ready["proxyUrl"], int(ready["proxyUrl"].rsplit(":", 1)[1])


def stop_capture(process):
    if os.name == "nt":
        # CI services can run without an attached console. The stopped heartbeat
        # is then covered by the status unit test and Unix end-to-end jobs.
        import ctypes
        if not ctypes.windll.kernel32.GetConsoleCP():
            print("SKIP: no Windows console for Ctrl+Break; graceful shutdown not exercised", file=sys.stderr)
            cleanup(process)
            return False
        process.send_signal(signal.CTRL_BREAK_EVENT)
    else:
        process.send_signal(signal.SIGTERM)
    assert process.wait(timeout=15) == 0
    return True


def smoke(binary_dir, openssl):
    suffix = ".exe" if os.name == "nt" else ""
    with contextlib.ExitStack() as stack:
        directory = Path(stack.enter_context(tempfile.TemporaryDirectory(prefix="aiproxy-headless-")))
        base = directory / "capture data"
        cli = [str(binary_dir / f"aiproxy-capture{suffix}"), "--data-dir", str(base)]
        mcp_args = [str(binary_dir / f"aiproxy-mcp{suffix}"), "--data-dir", str(base)]

        def run(*args, succeeds=True, error=None, command=None):
            result = subprocess.run([*(command or cli), *args], capture_output=True, text=True,
                                    encoding="utf-8", timeout=15)
            assert (result.returncode == 0) == succeeds, (args, result.stdout, result.stderr)
            if error:
                assert error in result.stderr, result.stderr
            return json.loads(result.stdout) if succeeds else None

        dirty = directory / "existing"
        dirty.mkdir()
        (dirty / "untouched").touch()
        run("init", command=[cli[0], "--data-dir", str(dirty)], succeeds=False, error="new data directory")
        check_output_path(run("init")["dataDir"], base)
        mcp = Mcp(mcp_args, stack)
        assert mcp.tool("search_sessions")["error"]["code"] == "AGENT_ACCESS_DISABLED"
        names = {tool["name"] for tool in mcp.response(mcp.send("tools/list"))["tools"]}
        assert names == {"get_app_status", "search_sessions", "wait_for_sessions", "get_session",
                         "get_session_body", "search_session_fields", "get_session_fields",
                         "get_websocket_messages", "get_insights", "compare_sessions"}, names
        run("agent-access", "enable")
        assert mcp.tool("start_capture")["error"]["code"] == "FEATURE_NOT_AVAILABLE"
        run("run", "--port", "0", "--intercept-host", "localhost", succeeds=False, error="ca init")
        cert_path = run("ca", "init")["certPath"]
        check_output_path(cert_path, base / "certs" / "aiproxy-root-ca.pem")
        ca = Path(cert_path)
        before = ca.read_bytes()
        assert run("ca", "init")["certPath"] == str(ca) and ca.read_bytes() == before
        trusted, tls_context = local_certificate(directory, openssl, "trusted")
        _, untrusted_context = local_certificate(directory, openssl, "untrusted")
        origin = stack.enter_context(upstream())
        tls_origin = stack.enter_context(upstream(tls_context))
        untrusted_origin = stack.enter_context(upstream(untrusted_context))
        process, url, port = open_capture([*cli, "run", "--port", "0", "--intercept-host", "localhost"], stack, trusted)
        status = mcp.data("get_app_status")
        assert status["runtimeKind"] == "headless" and not status["appRunning"] and not status["controlAvailable"]
        assert status["capture"]["status"] == "running" and status["capture"]["proxyUrl"] == url
        run("run", "--port", "0", succeeds=False, error="already in use")
        other = [cli[0], "--data-dir", str(directory / "other")]
        run("init", command=other)
        run("run", "--port", str(port), command=other, succeeds=False, error="127.0.0.1")

        assert plain_request(port, origin, "/baseline") == BODY
        session = find_session(mcp, "/baseline")
        watermark = mcp.tool("search_sessions")["meta"]["watermark"]
        wait = mcp.send("tools/call", {"name": "wait_for_sessions", "arguments": {
            "pathContains": "/next", "afterWatermark": watermark, "timeoutMs": 8000}})
        assert plain_request(port, origin, "/next") == BODY
        result = mcp.response(wait)["structuredContent"]
        assert result["ok"] and len(result["data"]["items"]) == 1, result
        detail = mcp.data("get_session", sessionId=session)
        body = mcp.data("get_session_body", sessionId=session, part="response")
        assert TOKEN not in json.dumps(detail) and TOKEN not in json.dumps(body) and "capture-ok" in json.dumps(body)
        assert not mcp.tool("get_session_body", sessionId=session, part="response", redactionMode="raw")["ok"]
        assert len(plain_request(port, origin, "/large")) == 1024 * 1024
        large = find_session(mcp, "/large")
        assert "xxxxxxxx" in json.dumps(mcp.data("get_session_body", sessionId=large, part="response"))
        assert (base / "bodies").is_dir() and any((base / "bodies").rglob("*.body"))
        assert tls_request(port, "localhost", tls_origin, "/tls-intercept", ca) == (200, BODY)
        find_session(mcp, "/tls-intercept")
        assert tls_request(port, "127.0.0.1", tls_origin, "/tls-blind", trusted) == (200, BODY)
        assert not mcp.data("search_sessions", pathContains="/tls-blind")["items"]
        try:
            assert tls_request(port, "localhost", untrusted_origin, "/tls-untrusted", ca)[0] >= 500
        except (OSError, http.client.HTTPException):
            pass
        websocket_request(port, origin)
        websocket = find_session(mcp, "/socket")
        deadline = time.monotonic() + 8
        while True:
            ws = json.dumps(mcp.data("get_websocket_messages", sessionId=websocket))
            if "capture-ok" in ws:
                assert TOKEN not in ws
                break
            assert time.monotonic() < deadline, ws
            time.sleep(0.1)

        run("agent-access", "disable")
        assert mcp.tool("get_session", sessionId=session)["error"]["code"] == "AGENT_ACCESS_DISABLED"
        run("agent-access", "enable")
        if stop_capture(process):
            assert mcp.data("get_app_status")["capture"]["status"] == "stopped"
        stamp = (datetime.datetime.now(datetime.timezone.utc) - datetime.timedelta(minutes=5)).isoformat()
        (base / "agent-status.json").write_text(json.dumps({
            "runtimeKind": "headless", "appRunning": False, "capturing": True, "updatedAt": stamp,
        }))
        assert mcp.data("get_app_status")["capture"]["status"] == "unknown"
        run("init")
        restarted, _, _ = open_capture([*cli, "run", "--port", "0"], stack, trusted)
        assert find_session(mcp, "/baseline") == session
        stop_capture(restarted)
    print("Headless HTTP, HTTPS, WebSocket and MCP smoke test passed")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("binary_directory", type=Path)
    parser.add_argument("--openssl", default=os.environ.get("AIPROXY_TEST_OPENSSL", "openssl"))
    arguments = parser.parse_args()
    smoke(arguments.binary_directory.resolve(), arguments.openssl)


