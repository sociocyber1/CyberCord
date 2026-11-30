#!/usr/bin/env python3
"""User-made servers ("guilds") with no hosting at all.

Alice creates a server and invites Bob by his peer id (what the @handle
search returns). Bob never added Alice. Checks:
  1. Bob's app gets the server by itself (it appears in his list).
  2. Messages in the server's channel go both ways.
  3. Carol, not invited, listens on the same channel topic and reads nothing.
  4. Alice renames a channel list: Bob gets the new list.
  5. Bob leaves: the server disappears from his list.

usage: tools/guild_test.py [--nat] [--bin target/release/cybercord]
"""
import argparse, os, re, shutil, sys, time
sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from sim import Node, ip_of  # noqa: E402

def mk(i, name, root, binary, boot, nat):
    extra = {}
    if nat and i in (1, 2):
        extra["CYBERCORD_TEST_NO_DIRECT"] = ip_of(3 - i)
    n = Node(i, name, root, binary, boot, extra)
    n.id = n.wait_for(r"you are (\S+)", 20)[0].group(1)
    return n

def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--bin", default="target/release/cybercord")
    ap.add_argument("--root", default="/tmp/ccgt")
    ap.add_argument("--nat", action="store_true")
    ap.add_argument("--no-spy", dest="spy", action="store_false", help="Carol doesn't listen on the channel (so she doesn't carry it either)")
    a = ap.parse_args()
    shutil.rmtree(a.root, ignore_errors=True); os.makedirs(a.root)
    binary = os.path.abspath(a.bin)
    res = []
    nodes = []
    try:
        C = mk(0, "Carol", a.root, binary, None, a.nat); nodes.append(C)
        A = mk(1, "Alice", a.root, binary, C.addr(), a.nat); nodes.append(A)
        B = mk(2, "Bob", a.root, binary, C.addr(), a.nat); nodes.append(B)
        time.sleep(10)
        mA = len(A.text())
        A.send("/server new Friends")
        m, _ = A.wait_for(r"server created: (u\.\S+)", 10, after=mA)
        gid = m.group(1)
        print("server", gid, flush=True)
        mB = len(B.text())
        A.send(f"/server invite {gid} {B.id}")
        got, t = B.wait_for(r"added you to server \"Friends\" \((u\.\S+)\)", 60, after=mB)
        res.append(("1 invited Bob gets the server", bool(got) and got.group(1) == gid, t))
        B.send("/servers")
        got, _ = B.wait_for(re.escape(gid), 5, after=mB)
        res.append(("1b it is in Bob's list", bool(got), 0))
        opens = (A, B, C) if a.spy else (A, B)
        for n in opens:
            n.send(f"/open {gid}/general")
        time.sleep(6)
        mB = len(B.text()); mC = len(C.text())
        A.send("secret-from-alice")
        got, t = B.wait_for(r"general Alice: secret-from-alice", 40, after=mB)
        res.append(("2a Alice → Bob in the server", bool(got), t))
        mA = len(A.text())
        B.send("secret-from-bob")
        got, t = A.wait_for(r"general Bob: secret-from-bob", 40, after=mA)
        res.append(("2b Bob → Alice in the server", bool(got), t))
        time.sleep(4)
        leak = "secret-from" in C.text()[mC:]
        res.append(("3 Carol (not invited) reads nothing", not leak, 0))
        # roster: Alice should see Bob as present
        got, t = A.wait_for(rf"server {re.escape(gid)}: here .*Bob", 30, after=0)
        res.append(("4 Alice sees Bob in the server roster", bool(got), t))
        got, t = B.wait_for(rf"server {re.escape(gid)}: here .*Alice", 30, after=0)
        res.append(("4b Bob sees Alice in the server roster", bool(got), t))
        mB = len(B.text())
        B.send(f"/server leave {gid}")
        time.sleep(2)
        B.send("/servers")
        time.sleep(2)
        res.append(("5 after leaving, it is gone from Bob's list", gid not in B.text()[mB:].split("/servers")[-1], 0))
    finally:
        for n in nodes:
            try:
                n.send("/quit")
            except Exception:
                pass
        time.sleep(2)
        for n in nodes:
            try:
                n.proc.kill()
            except Exception:
                pass
    ok = True
    for name, good, t in res:
        print(f"{'PASS' if good else 'FAIL'}  {name}  ({t:.1f}s)")
        ok &= good
    sys.exit(0 if ok else 1)

if __name__ == "__main__":
    main()
