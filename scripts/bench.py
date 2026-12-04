#!/usr/bin/env python3
"""A measure of one workspace on this computer. It starts a workspace in a temporary
folder, calls it through the command `dolton` as agents do, prints the numbers, and
stops it. Each number includes the start of the command (a few milliseconds).

  python3 scripts/bench.py [path of dolton]     the default is ~/.local/bin/dolton
"""
import os, subprocess, sys, tempfile, time
from concurrent.futures import ThreadPoolExecutor

B = sys.argv[1] if len(sys.argv) > 1 else os.path.expanduser("~/.local/bin/dolton")
D = os.path.join(tempfile.mkdtemp(prefix="dolton-bench-"), "team")


def call(agent, *a):
    t = time.perf_counter()
    r = subprocess.run([B, *a, "--workspace", D, "--agent", agent], capture_output=True, text=True)
    return (time.perf_counter() - t) * 1000, r.returncode


def line(name, got, wall=None):
    ts = sorted(ms for ms, _ in got)
    p = lambda q: ts[min(len(ts) - 1, int(len(ts) * q))]
    failed = sum(1 for _, rc in got if rc)
    rate = f", {len(ts) / wall:.0f} calls a second" if wall else ""
    print(f"{name}: median {p(.5):.1f} ms, p95 {p(.95):.1f} ms{rate}, {failed} failed of {len(ts)}")


def memory():
    pid = subprocess.run(["pgrep", "-f", "dolton run --workspace " + D], capture_output=True, text=True).stdout.split()
    if not pid:
        return 0.0
    return int(subprocess.run(["ps", "-o", "rss=", "-p", pid[0]], capture_output=True, text=True).stdout) / 1024


t = time.perf_counter()
subprocess.run([B, "open", D], capture_output=True, check=True)
print(f"start of a new workspace: {time.perf_counter() - t:.2f} s, {memory():.0f} MB of memory")
try:
    text = "a line of a note about a customer and a price\n" * 40
    line("write a file of 2 KB", [call("bench", "files", "write", f"/drive/team/n/{i}.md", "text=" + text) for i in range(200)])
    line("read a file", [call("bench", "files", "read", f"/drive/team/n/{i}.md") for i in range(200)])
    line("find in 200 files", [call("bench", "files", "find", "query=customer price") for _ in range(30)])

    def work(k):
        out = []
        for i in range(25):
            out.append(call(f"a{k}", "files", "write", f"/drive/team/c/{k}-{i}.md", "text=" + text))
            out.append(call(f"a{k}", "files", "read", f"/drive/team/n/{i}.md"))
        return out

    t = time.perf_counter()
    with ThreadPoolExecutor(20) as ex:
        got = [x for r in ex.map(work, range(20)) for x in r]
    line("20 agents at the same time, write and read", got, time.perf_counter() - t)

    line("send a message", [call("a1", "send", "a2", f"text=ping {i}") for i in range(30)])

    def add(k):
        return [call(f"a{k}", "files", "append", "/drive/team/shared.md", f"text=agent {k} line {i}") for i in range(20)]

    with ThreadPoolExecutor(10) as ex:
        got = [x for r in ex.map(add, range(10)) for x in r]
    shared = None
    for root, _, files in os.walk(D):
        if "shared.md" in files and ".dolton-agent" not in root:
            shared = os.path.join(root, "shared.md")
    kept = sum(1 for l in open(shared) if l.startswith("agent ")) if shared else 0
    line("10 agents add lines to one file", got)
    print(f"lines kept in that file: {kept} of 200")
    print(f"memory at the end: {memory():.0f} MB")
finally:
    subprocess.run([B, "stop", D], capture_output=True)
