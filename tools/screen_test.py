#!/usr/bin/env python3
"""Screen sharing between two headless users (test picture, no display).

Alice and Bob join the same voice room; Alice shows her screen; Bob sees the
announcement, watches, and his app decodes the pictures. Then the same inside
a user-made server (encrypted with the server key), where Carol, not invited,
listens on the screen topic and must decode nothing.

usage: tools/screen_test.py [--nat] [--bin target/release/cybercord]
"""
import argparse, os, re, shutil, sys, time
sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from sim import Node, ip_of  # noqa: E402

def mk(i, name, root, binary, boot, nat):
    extra = {"CYBERCORD_TEST_SCREEN": "1"}
    if nat and i in (1, 2):
        extra["CYBERCORD_TEST_NO_DIRECT"] = ip_of(3 - i)
    n = Node(i, name, root, binary, boot, extra)
    n.id = n.wait_for(r"you are (\S+)", 20)[0].group(1)
    return n

def decoded(node, after):
    found = re.findall(r"pictures decoded \((\d+)x(\d+), \+(\d+)\)", node.text()[after:])
    return found

def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--bin", default="target/release/cybercord")
    ap.add_argument("--root", default="/tmp/ccscr")
    ap.add_argument("--nat", action="store_true")
    a = ap.parse_args()
    shutil.rmtree(a.root, ignore_errors=True); os.makedirs(a.root)
    binary = os.path.abspath(a.bin)
    res = []
    nodes = []
    try:
        C = mk(0, "Carol", a.root, binary, None, a.nat); nodes.append(C)
        A = mk(1, "Alice", a.root, binary, C.addr(), a.nat); nodes.append(A)
        B = mk(2, "Bob", a.root, binary, C.addr(), a.nat); nodes.append(B)
        time.sleep(8)
        # 1. a public voice room
        for n in (A, B, C):
            n.send("/voice sce/lounge")
        time.sleep(4)
        mB = len(B.text())
        A.send("/screen")
        got, t = B.wait_for(r"screens in this room: Alice", 20, after=mB)
        res.append(("1a Bob sees that Alice shares", bool(got), t))
        B.send("/watch Alice")
        time.sleep(8)
        d = decoded(B, mB)
        frames = sum(int(x[2]) for x in d)
        res.append((f"1b Bob decodes Alice's screen ({frames} pictures in ~8 s, {d[-1][0]}x{d[-1][1]})" if d else "1b Bob decodes Alice's screen", frames >= 40 and d[-1][:2] == ("1280", "720"), 0))
        mB = len(B.text())
        A.send("/unscreen")
        got, t = B.wait_for(r"screens in this room: none", 15, after=mB)
        res.append(("1c Bob sees the share end", bool(got), t))
        # 2. inside a user server: encrypted
        mA = len(A.text())
        A.send("/server new Squad")
        gid = A.wait_for(r"server created: (u\.\S+)", 10, after=mA)[0].group(1)
        A.send(f"/server invite {gid} {B.id}")
        B.wait_for(r"added you to server", 30)
        for n in (A, B):
            n.send(f"/voice {gid}/voice")
        C.send(f"/voice {gid}/voice")  # not a member: hears nothing
        time.sleep(5)
        mB = len(B.text()); mC = len(C.text())
        A.send("/screen")
        got, t = B.wait_for(r"screens in this room: Alice", 20, after=mB)
        res.append(("2a in the server: Bob sees the share", bool(got), t))
        B.send("/watch Alice")
        C.send(f"/watch {A.id}")
        time.sleep(8)
        d = decoded(B, mB)
        frames = sum(int(x[2]) for x in d)
        res.append((f"2b Bob decodes it ({frames} pictures)", frames >= 40, 0))
        cd = decoded(C, mC)
        cframes = sum(int(x[2]) for x in cd)
        res.append(("2c Carol (not invited) gets nothing", cframes == 0 and "screens in this room: Alice" not in C.text()[mC:], 0))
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
