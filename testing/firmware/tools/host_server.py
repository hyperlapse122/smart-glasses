#!/usr/bin/env python3
"""Run firmware test hosts on this computer for clients on other computers.

A client uses tools/remote-test-host in place of target/debug/even-test-host. Each host listens on this
computer's loopback only, and this server relays its bridge and control connections. A host stops when its
client's connection ends.

Clients must send the key. Traffic is not encrypted, so listen on a private address, such as a VPN's.

    EVEN_HOST_KEY=... python3 tools/host_server.py --listen 100.64.0.1
"""

import argparse
import asyncio
import hmac
import json
import os
from pathlib import Path
from urllib.parse import urlsplit

ROOT = Path(__file__).resolve().parents[1]
PORT = 47820
LINE = 1 << 20
FORWARDED_ENV = ("EVEN_G2_OTA_REBOOT",)


async def splice(reader, writer, other_reader, other_writer):
    """Copy both ways until either side closes."""
    async def copy(source, target):
        while data := await source.read(1 << 16):
            target.write(data)
            await target.drain()

    copies = [asyncio.create_task(copy(reader, other_writer)), asyncio.create_task(copy(other_reader, writer))]
    try:
        await asyncio.wait(copies, return_when=asyncio.FIRST_COMPLETED)
    finally:
        for task in copies:
            task.cancel()
        await asyncio.gather(*copies, return_exceptions=True)
        other_writer.close()


class HostServer:
    def __init__(self, binary, key, limit):
        self.binary, self.key, self.limit = binary, key, limit
        self.hosts = {}
        self.running = 0
        self.serial = 0

    async def client(self, reader, writer):
        try:
            request = json.loads(await asyncio.wait_for(reader.readline(), 10))
            if not hmac.compare_digest(str(request.get("key", "")).encode(), self.key.encode()):
                await self.reply(writer, {"error": "wrong key"})
            elif request["open"] == "host":
                await self.host(request, reader, writer)
            else:
                await self.relay(request, reader, writer)
        except (ValueError, KeyError, TypeError, AttributeError, OSError, TimeoutError, asyncio.IncompleteReadError):
            pass
        finally:
            writer.close()

    @staticmethod
    async def reply(writer, message):
        writer.write(json.dumps(message).encode() + b"\n")
        await writer.drain()

    async def host(self, request, reader, writer):
        if self.running >= self.limit:
            return await self.reply(writer, {"error": f"all {self.limit} hosts are in use"})
        self.running += 1
        env = {**os.environ, **{k: str(v) for k, v in request.get("env", {}).items() if k in FORWARDED_ENV}}
        self.serial += 1
        name, child = str(self.serial), None
        try:
            child = await asyncio.create_subprocess_exec(
                self.binary, *map(str, request.get("args", [])), env=env, limit=LINE,
                stdout=asyncio.subprocess.PIPE, stdin=asyncio.subprocess.DEVNULL)
            line = asyncio.create_task(child.stdout.readline())
            gone = asyncio.create_task(reader.read(1))
            await asyncio.wait({line, gone}, return_when=asyncio.FIRST_COMPLETED)
            if not line.done():
                return
            if not line.result():
                return await self.reply(writer, {"error": "the host did not start"})
            startup = json.loads(line.result())
            self.hosts[name] = {"bridge": urlsplit(startup["url"]).port, "control": urlsplit(startup["controlUrl"]).port}
            print(f"host {name} started, {self.running} running", flush=True)
            await self.reply(writer, {"id": name, "startup": startup})
            ended = asyncio.create_task(child.wait())
            await asyncio.wait({gone, ended}, return_when=asyncio.FIRST_COMPLETED)
        finally:
            self.hosts.pop(name, None)
            if child is not None and child.returncode is None:
                child.terminate()
                try:
                    await asyncio.wait_for(child.wait(), 30)
                except TimeoutError:
                    child.kill()
            self.running -= 1
            print(f"host {name} stopped, {self.running} running", flush=True)

    async def relay(self, request, reader, writer):
        ports = self.hosts.get(request["id"])
        if ports is None:
            return await self.reply(writer, {"error": "no such host"})
        inner = await asyncio.open_connection("127.0.0.1", ports[request["open"]])
        await self.reply(writer, {})
        await splice(reader, writer, *inner)


async def serve(options, key):
    server = HostServer(options.host.resolve(), key, options.limit)
    listener = await asyncio.start_server(server.client, options.listen, options.port, limit=LINE)
    print(f"listening on {', '.join(options.listen)} port {options.port}", flush=True)
    async with listener:
        await listener.serve_forever()


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--listen", required=True, action="append",
                        help="address of this computer that clients can reach; repeat it for more networks")
    parser.add_argument("--port", type=int, default=PORT)
    target = Path(os.environ.get("CARGO_TARGET_DIR", ROOT / "target"))
    parser.add_argument("--host", type=Path, default=target / "debug/even-test-host")
    parser.add_argument("--limit", type=int, default=1, help="hosts that can run at the same time (default: 1)")
    options = parser.parse_args()
    key = os.environ.get("EVEN_HOST_KEY", "")
    if len(key) < 32:
        parser.error("set EVEN_HOST_KEY to a random key of at least 32 characters")
    if not options.host.is_file():
        parser.error(f"no firmware host at {options.host}")
    try:
        asyncio.run(serve(options, key))
    except KeyboardInterrupt:
        pass


if __name__ == "__main__":
    main()
