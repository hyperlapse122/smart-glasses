"""The remote host program against the server, with a small stand-in for the firmware host."""

import asyncio
import json
import os
import signal
import socket
import sys
import tempfile
import unittest
from pathlib import Path

TOOLS = Path(__file__).resolve().parent
sys.path.insert(0, str(TOOLS))
import host_server  # noqa: E402

KEY = "k" * 32
HOST = f'''#!{sys.executable}
import json, os, signal, sys
from http.server import BaseHTTPRequestHandler
from socketserver import TCPServer
class Handler(BaseHTTPRequestHandler):
    def log_message(self, *args): pass
    def do_POST(self):
        method = json.loads(self.rfile.read(int(self.headers["Content-Length"])))["method"]
        body = json.dumps({{"method": method, "auth": self.headers["Authorization"] == "Bearer control-secret",
                           "args": sys.argv[1:], "ota": os.environ.get("EVEN_G2_OTA_REBOOT")}}).encode()
        self.send_response(200); self.send_header("Content-Length", str(len(body))); self.end_headers(); self.wfile.write(body)
# HTTPServer would look up the name of its address first, which can take longer than a test on macOS.
server = TCPServer(("127.0.0.1", 0), Handler)
port = server.server_address[1]
address = "127.0.0.1:%d" % port
print(json.dumps({{"url": "ws://" + address + "/", "port": port, "token": "bridge-secret",
                  "controlUrl": "http://" + address, "controlToken": "control-secret"}}), flush=True)
open(os.environ["PIDS"], "a").write("%d\\n" % os.getpid())
server.serve_forever()
'''


def free_port():
    with socket.socket() as probe:
        probe.bind(("127.0.0.1", 0))
        return probe.getsockname()[1]


async def gone(pid):
    async with asyncio.timeout(10):
        while Path(f"/proc/{pid}").exists() if sys.platform == "linux" else alive(pid):
            await asyncio.sleep(0.02)


def alive(pid):
    try:
        os.kill(pid, 0)
    except ProcessLookupError:
        return False
    return True


class RemoteHostTest(unittest.IsolatedAsyncioTestCase):
    async def asyncSetUp(self):
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.folder = Path(folder.name)
        binary = self.folder / "host"
        binary.write_text(HOST)
        binary.chmod(0o700)
        os.environ["PIDS"] = str(self.folder / "pids")
        self.addCleanup(os.environ.pop, "PIDS")
        self.port = free_port()
        self.server = host_server.HostServer(binary, KEY, 1)
        self.listener = await asyncio.start_server(self.server.client, "127.0.0.1", self.port, limit=host_server.LINE)
        self.addCleanup(self.listener.close)

    async def remote(self, *args, key=KEY, **env):
        child = await asyncio.create_subprocess_exec(
            TOOLS / "remote-test-host", *args, stdout=asyncio.subprocess.PIPE, stderr=asyncio.subprocess.PIPE,
            env={**os.environ, "EVEN_HOST_SERVER": f"127.0.0.1:{self.port}", "EVEN_HOST_KEY": key, **env})
        async with asyncio.timeout(15):
            return child, await child.stdout.readline()

    def pid(self):
        return int((self.folder / "pids").read_text().split()[-1])

    async def test_a_remote_host_looks_like_a_local_one_and_stops_with_its_program(self):
        evidence = self.folder / "evidence.json"
        child, line = await self.remote("--seed", "7", "--evidence-file", str(evidence), EVEN_G2_OTA_REBOOT="1")
        startup = json.loads(line)
        reader, writer = await asyncio.open_connection("127.0.0.1", startup["port"])
        body = b'{"method": "status"}'
        writer.write(b"POST /command HTTP/1.0\r\nAuthorization: Bearer control-secret\r\nContent-Length: %d\r\n\r\n%s"
                     % (len(body), body))
        answer = json.loads((await reader.read()).split(b"\r\n\r\n")[1])
        writer.close()
        self.assertEqual(answer, {"method": "status", "auth": True, "args": ["--seed", "7"], "ota": "1"})
        evidence.unlink()
        pid = self.pid()
        child.send_signal(signal.SIGTERM)
        self.assertEqual(await asyncio.wait_for(child.wait(), 15), 0)
        self.assertEqual(json.loads(evidence.read_text())["snapshot"]["method"], "snapshot")
        await gone(pid)

    async def test_a_killed_program_leaves_no_host_and_frees_its_place(self):
        first, _ = await self.remote()
        second, line = await self.remote()
        self.assertEqual(line, b"")
        self.assertIn(b"in use", (await second.communicate())[1])
        pid = self.pid()
        first.kill()
        await first.communicate()
        await gone(pid)
        async with asyncio.timeout(10):
            while self.server.running:
                await asyncio.sleep(0.02)
        third, line = await self.remote()
        self.assertTrue(json.loads(line)["url"].startswith("ws://127.0.0.1:"))
        third.terminate()
        await third.communicate()

    async def test_a_wrong_key_starts_nothing(self):
        child, line = await self.remote(key="x" * 32)
        self.assertEqual(line, b"")
        self.assertIn(b"wrong key", (await child.communicate())[1])
        self.assertFalse((self.folder / "pids").exists())


if __name__ == "__main__":
    unittest.main()
