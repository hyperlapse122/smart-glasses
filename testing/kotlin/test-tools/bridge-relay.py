#!/usr/bin/env python3
"""Relay one local emulator bridge connection for the Android reconnect test.

The input file is the host fixture's private startup JSON. Send SIGUSR1 to the
relay process to drop the current connection once. The relay keeps accepting new
connections. It never logs credentials or application traffic.
"""
import argparse
import json
import selectors
import signal
import socket
import urllib.parse

parser = argparse.ArgumentParser()
parser.add_argument("startup", help="Private startup JSON emitted by even-test-host")
args = parser.parse_args()
with open(args.startup, encoding="utf-8") as source:
    bridge_port = urllib.parse.urlparse(json.load(source)["url"]).port
listener = socket.socket()
listener.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
listener.bind(("127.0.0.1", 0))
listener.listen()
listener.setblocking(False)
selector = selectors.DefaultSelector()
selector.register(listener, selectors.EVENT_READ)
peers = {}
drop = False
running = True

def request_drop(_sig, _frame):
    global drop
    drop = True

def stop(_sig, _frame):
    global running
    running = False

def close_pair(sock):
    other = peers.pop(sock, None)
    if other is None:
        return
    peers.pop(other, None)
    for item in (sock, other):
        try:
            selector.unregister(item)
        except (KeyError, ValueError):
            pass
        item.close()

signal.signal(signal.SIGUSR1, request_drop)
signal.signal(signal.SIGTERM, stop)
signal.signal(signal.SIGINT, stop)
print(json.dumps({"port": listener.getsockname()[1]}), flush=True)
while running:
    if drop:
        for sock in list(peers):
            close_pair(sock)
        drop = False
    for key, _ in selector.select(0.2):
        sock = key.fileobj
        if sock is listener:
            client, _ = listener.accept()
            try:
                host = socket.create_connection(("127.0.0.1", bridge_port), timeout=5)
            except OSError:
                client.close()
                continue
            peers[client] = host
            peers[host] = client
            selector.register(client, selectors.EVENT_READ)
            selector.register(host, selectors.EVENT_READ)
        elif sock in peers:
            try:
                data = sock.recv(65536)
                if data:
                    peers[sock].sendall(data)
                else:
                    close_pair(sock)
            except OSError:
                close_pair(sock)
for sock in list(peers):
    close_pair(sock)
listener.close()
selector.close()
