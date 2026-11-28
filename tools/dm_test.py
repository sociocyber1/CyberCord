#!/usr/bin/env python3
"""Direct messages between people who are NOT directly connected.

Three headless users on one machine: C is an ordinary user both others know;
A and B only know C. With --nat, A and B cannot reach each other directly
(like two home routers without port forwarding): only C connects them.

Scenarios (each prints PASS/FAIL):
  1. A knows only B's handle and writes; B never added A → B must get it,
     and B's answer must reach A.
  2. A and B both added each other → messages go both ways.
  3. B is offline when A writes; B comes back → B gets the message.

usage: tools/dm_test.py [--nat] [--bin target/release/cybercord]
"""
import argparse, os, shutil, sys, time
sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from sim import Node, ip_of  # noqa: E402

def mk(i, name, root, binary, boot, nat):
    """With nat, A (1) and B (2) cannot connect to each other directly."""
    extra = {}
    if nat and i in (1, 2):
        extra["CYBERCORD_TEST_NO_DIRECT"] = ip_of(3 - i)
    n = Node(i, name, root, binary, boot, extra)
    n.id = n.wait_for(r"you are (\S+)", 20)[0].group(1)
    return n

def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--bin", default="target/release/cybercord")
    ap.add_argument("--root", default="/tmp/ccdm")
    ap.add_argument("--nat", action="store_true")
    ap.add_argument("--no-keeper", action="store_true", help="Carol keeps no offline mail: only re-sending helps")
    a = ap.parse_args()
    shutil.rmtree(a.root, ignore_errors=True); os.makedirs(a.root)
    binary = os.path.abspath(a.bin)
    results = []
    nodes = []
    try:
        if a.no_keeper:
            os.makedirs(os.path.join(a.root, "n000"), exist_ok=True)
            with open(os.path.join(a.root, "n000", "settings.json"), "w") as f:
                f.write('{"relay_mail": false}')
        c = mk(0, "Carol", a.root, binary, None, a.nat); nodes.append(c)
        A = mk(1, "Alice", a.root, binary, c.addr(), a.nat); nodes.append(A)
        B = mk(2, "Bob", a.root, binary, c.addr(), a.nat); nodes.append(B)
        time.sleep(12)
        # 1. a stranger writes by handle
        mark = len(B.text())
        B.send("/handle")
        h = B.wait_for(r"your handle: (@\S+)", 10, after=mark)[0].group(1)
        markA = len(A.text())
        A.send(f"/find {h}")
        m, dt = A.wait_for(r"Bob\s+(12D3\w+)", 40, after=markA)
        print(f"handle {h} found by A: {bool(m)} in {dt:.1f}s", flush=True)
        A.send(f"/addfriend Bob {B.id}")
        time.sleep(2)
        A.send("/dm Bob hello-from-a-stranger")
        got, t1 = B.wait_for(r"hello-from-a-stranger", 60, after=mark)
        results.append(("1a stranger's DM reaches B", bool(got), t1))
        markA = len(A.text())
        B.send("/dm Alice reply-to-stranger")
        got, t2 = A.wait_for(r"reply-to-stranger", 60, after=markA)
        results.append(("1b B's reply reaches A", bool(got), t2))
        # 2. both added each other
        B.send(f"/addfriend Alice {A.id}")
        time.sleep(3)
        mark = len(B.text())
        A.send("/dm Bob mutual-one")
        got, t3 = B.wait_for(r"mutual-one", 60, after=mark)
        results.append(("2a mutual A→B", bool(got), t3))
        markA = len(A.text())
        B.send("/dm Alice mutual-two")
        got, t4 = A.wait_for(r"mutual-two", 60, after=markA)
        results.append(("2b mutual B→A", bool(got), t4))
        # 3. B offline, A writes, B returns
        B.send("/quit"); B.proc.wait(timeout=15)
        time.sleep(2)
        A.send("/dm Bob while-you-were-away")
        time.sleep(8)
        os.remove(B.fifo)  # same folder, same identity
        B2 = mk(2, "Bob", a.root, binary, c.addr(), a.nat); nodes.append(B2)
        got, t5 = B2.wait_for(r"while-you-were-away", 150)
        results.append(("3 offline letter delivered after return", bool(got), t5))
    finally:
        for nd in nodes:
            try:
                nd.send("/quit")
            except Exception:
                pass
        time.sleep(2)
        for nd in nodes:
            if nd.proc.poll() is None:
                nd.proc.kill()
    ok = True
    for name, r, t in results:
        print(f"{'PASS' if r else 'FAIL'}  {name}  ({t:.1f}s)")
        ok &= r
    sys.exit(0 if ok else 1)

if __name__ == "__main__":
    main()
