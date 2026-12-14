#!/usr/bin/env python3
"""The check of readiness for install by link: the six steps of one person who gives
Dolton the link of a repository on GitHub, each one tried with real containers.

  1. the person types `dolton install <link>`
  2. the coding agent studies the repository
  3. the application is in Dolton
  4. each person of the team has it
  5. each agent that is connected to Dolton uses it
  6. the person sets the permissions and the keys with ease

  python3 scripts/ready-check.py                 # all parts
  python3 scripts/ready-check.py one any team    # some parts only

The parts:
  one    one person on this computer, with an application that the store of Dolton
         holds (OpenSEO): steps 1, 3, 5 and 6
  any    repositories that the store does not hold, each studied by the coding agent of
         this computer: step 2. The list is scripts/ready-repos.txt. It uses the plan of
         the person's coding agent.
  team   a team on a server (Docker Compose, with this code): steps 4, 5 and 6 for two
         people and their agents

It goes on after a finding and prints each one, so one run gives the whole list. The
last lines are the score for each step and the bars. It needs Docker; `any` needs Claude
Code or Codex, signed in; `team` needs Docker with compose.

The bars (14 Dec 2026):
  an application of the store is in the workspace in 60 seconds, with its image on the disk
  a repository that the store does not hold is in the workspace in 300 seconds (the aim: 120)
  of the repositories of the list, 80 in 100 run behind the door, and 50 in 100 give tools
"""
import json
import os
import pathlib
import re
import shutil
import subprocess
import sys
import tempfile
import time
import urllib.error
import urllib.request

HERE = pathlib.Path(__file__).resolve().parent.parent
BIN = pathlib.Path(os.environ.get("CARGO_TARGET_DIR", HERE / "target")) / "debug" / "dolton"
KNOWN = "https://github.com/every-app/open-seo"
BAR_KNOWN_S = 60
BAR_ANY_S = 300
AIM_ANY_S = 120
BAR_DOOR = 0.8
BAR_TOOLS = 0.5

found = []          # (step, text)
passed = []         # (step, text)
numbers = {}        # what was measured, for the last lines


def ok(step, text):
    passed.append((step, text))
    print(f"ok   [{step}] {text}", flush=True)


def no(step, text):
    found.append((step, text))
    print(f"NOT  [{step}] {text}", flush=True)


def check(step, text, good, why=""):
    if good:
        ok(step, text)
    else:
        no(step, f"{text}{' (' + str(why)[:400] + ')' if why else ''}")
    return bool(good)


def run(args, env=None, most=900, stdin=None):
    """One command: its exit code, its output and its seconds."""
    start = time.time()
    try:
        p = subprocess.run(args, env=env, capture_output=True, text=True, timeout=most, stdin=stdin or subprocess.DEVNULL)
        return p.returncode, p.stdout + p.stderr, time.time() - start
    except subprocess.TimeoutExpired as e:
        return 124, f"no end in {most} seconds: {(e.stdout or b'')[-400:]}", time.time() - start


def http(method, url, body=None, headers=None, most=30):
    """One request: its status and its body as text."""
    req = urllib.request.Request(url, method=method, headers=headers or {})
    data = None
    if body is not None:
        data = json.dumps(body).encode()
        req.add_header("content-type", "application/json")

    class NoRedirect(urllib.request.HTTPRedirectHandler):
        def redirect_request(self, *a, **k):
            return None

    opener = urllib.request.build_opener(NoRedirect)
    try:
        with opener.open(req, data=data, timeout=most) as r:
            return r.status, r.read().decode(errors="replace"), dict(r.headers)
    except urllib.error.HTTPError as e:
        return e.code, e.read().decode(errors="replace"), dict(e.headers)
    except Exception as e:  # the server is not there
        return 0, str(e), {}


def as_json(text):
    try:
        return json.loads(text)
    except Exception:
        return {}


class Agent:
    """A session of an agent at the MCP server of a workspace."""

    def __init__(self, base, name, program, token=None):
        self.url = f"{base}/mcp" + ("" if token else f"?agent={name}")
        self.headers = {"accept": "application/json, text/event-stream"}
        if token:
            self.headers["authorization"] = f"Bearer {token}"
        status, text, head = http("POST", self.url, {
            "jsonrpc": "2.0", "id": 1, "method": "initialize",
            "params": {"protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": {"name": program, "version": "1"}}}, self.headers)
        self.session = head.get("mcp-session-id") or head.get("Mcp-Session-Id") or ""
        self.start = self._result(text).get("instructions", "")
        self.headers["mcp-session-id"] = self.session

    @staticmethod
    def _result(text):
        last = [l[5:] for l in text.splitlines() if l.startswith("data:")]
        return as_json(last[-1] if last else text).get("result", {})

    def call(self, tool, args, most=120):
        _, text, _ = http("POST", self.url, {"jsonrpc": "2.0", "id": 3, "method": "tools/call", "params": {"name": tool, "arguments": args}}, self.headers, most)
        r = self._result(text)
        return "\n".join(c.get("text", "") for c in r.get("content", []) if isinstance(c, dict)), r.get("isError") is True


def docker(*args):
    code, out, _ = run(["docker", *args], most=120)
    return out.strip() if code == 0 else ""


def wait_state(base, name, want, most, cookie=None):
    """The state of an install after at most `most` seconds, and the seconds."""
    start = time.time()
    state = {}
    while time.time() - start < most:
        _, text, _ = http("GET", f"{base}/api/installs/{name}", headers=cookie or {})
        state = as_json(text)
        if state.get("state") in want:
            break
        time.sleep(1)
    return state, time.time() - start


class Workspace:
    """A workspace of one person on this computer, in folders of its own."""

    def __init__(self):
        self.tmp = pathlib.Path(tempfile.mkdtemp(prefix="dolton-ready-"))
        self.folder = self.tmp / "team"
        self.env = dict(os.environ, DOLTON_HOME=str(self.tmp / "home"), DOLTON_UPDATE_CHECK="off")
        code, out, _ = run([str(BIN), "open", str(self.folder)], self.env, 60)
        m = re.search(r"(http://127\.0\.0\.1:\d+)", out)
        self.base = m.group(1) if m else ""
        self.up = code == 0 and bool(self.base)
        self.why = out[-300:]

    def dolton(self, *args, most=900):
        return run([str(BIN), *args, "--workspace", str(self.folder)], self.env, most)

    def end(self):
        run([str(BIN), "stop", str(self.folder)], self.env, 30)
        shutil.rmtree(self.tmp, ignore_errors=True)


def host_of(base, name):
    return f"{name}.localhost:{base.rsplit(':', 1)[1]}"


def part_one():
    print("== one: one person on this computer, an application of the store ==", flush=True)
    ws = Workspace()
    if not check(1, "a workspace starts on this computer", ws.up, ws.why):
        return
    try:
        early = Agent(ws.base, "claude-code", "claude-code")
        other = Agent(ws.base, "codex", "codex")
        had_image = bool(docker("image", "inspect", "-f", "{{.Id}}", "ghcr.io/every-app/open-seo:latest"))
        code, out, secs = ws.dolton("install", KNOWN, "--yes", most=1500)
        numbers["known_seconds"] = round(secs)
        numbers["known_image_on_disk"] = had_image
        check(1, f"`dolton install {KNOWN} --yes` ends well", code == 0, out[-500:])
        check(1, f"an application of the store is in the workspace in {BAR_KNOWN_S} seconds (it took {round(secs)}{'' if had_image else ', with the download of its image'})",
              secs <= BAR_KNOWN_S or not had_image and code == 0)
        check(2, "an application of the store needs no study by an agent", "studies the repository" not in out, out[:300])
        status, body, _ = http("GET", ws.base + "/", headers={"Host": host_of(ws.base, "open-seo")})
        check(3, "its door for people answers at its own host name", status == 200 and "html" in body.lower(), f"{status} {body[:120]}")
        status, _, _ = http("GET", ws.base + "/", headers={"Host": host_of(ws.base, "no-such-app")})
        check(3, "a host name that is no application answers with no page", status == 404, status)
        _, listed, _ = ws.dolton("installed", most=30)
        check(3, "`dolton installed` says that it runs", "runs" in listed and "open-seo" in listed, listed[:300])
        _, text, _ = http("GET", ws.base + "/api/applications")
        apps = [a for a in as_json(text).get("applications", []) if (a.get("installed") or {}).get("name") == "open-seo"]
        app = apps[0] if apps else {}
        check(3, "the workspace holds it as an application", bool(app), text[:200])
        title = app.get("title", "OpenSEO")

        tools, refused = early.call("app", {"tab": title, "why": "the readiness check reads the tools"})
        count = len(re.findall(r"^\s*[-*•]?\s*`?[a-z][a-z0-9_]{2,}`?\b", tools, re.M))
        check(5, "an agent that was connected before the install has its tools, with no new connection", not refused and "project" in tools.lower(), tools[:300])
        numbers["known_tools_text_lines"] = count
        said, refused = other.call("app", {"tab": title, "tool": "list_projects", "arguments": {}, "why": "the readiness check reads the projects"})
        check(5, "an agent of another program calls a tool of it", not refused and "is Read" not in said and "error" not in said.lower()[:40], said[:300])

        status, text, _ = http("POST", ws.base + "/api/applications", {"access": {"id": app.get("id"), "agent": "codex", "level": "read"}})
        check(6, "a person sets an agent to Read with one request of the page", status == 200, text[:200])
        said, _ = other.call("app", {"tab": title, "tool": "create_project", "arguments": {"name": "ready-check", "domain": "example.com"}, "why": "the readiness check tries a change"})
        check(6, "from the next call that agent changes nothing in the application", "Read" in said, said[:300])
        said, refused = early.call("app", {"tab": title, "tool": "list_projects", "arguments": {}, "why": "the readiness check reads the projects"})
        check(6, "the other agent keeps its level", not refused and "is Read" not in said, said[:200])

        secret = "sk-ready-check-" + os.urandom(6).hex()
        status, text, _ = http("POST", ws.base + "/api/installs/open-seo", {"keys": {"OPENROUTER_API_KEY": secret}})
        check(6, "a person sets a key of the application with one request of the page", status == 200 and as_json(text).get("state") in ("wanted", "starting"), text[:200])
        state, secs = wait_state(ws.base, "open-seo", ("on", "failed"), 600)
        numbers["key_restart_seconds"] = round(secs)
        check(6, f"the application runs again with the key (after {round(secs)} seconds)", state.get("state") == "on", state.get("why", state))
        check(6, "the key is in the container of the application", docker("exec", "dolton-open-seo", "printenv", "OPENROUTER_API_KEY") == secret)
        _, text, _ = http("GET", ws.base + "/api/installs")
        said, _ = other.call("app", {"tab": title, "why": "the readiness check reads the tools"})
        late = Agent(ws.base, "newcomer", "cursor")
        check(6, "no page and no agent reads the value of the key", secret not in text and secret not in said and secret not in late.start and secret not in early.start)
        said, refused = late.call("app", {"tab": title, "tool": "list_projects", "arguments": {}, "why": "the readiness check reads the projects"})
        check(5, "an agent that joins after the install reads at once", not refused, said[:200])

        code, out, _ = ws.dolton("remove", "open-seo", "--data", most=180)
        gone = not docker("ps", "-aq", "--filter", "label=dolton.app=open-seo")
        check(3, "`dolton remove` takes it out, and its containers go", code == 0 and gone, out[-300:])
    finally:
        ws.dolton("remove", "open-seo", "--data", most=120)
        ws.end()


def repos():
    out = []
    for line in (HERE / "scripts" / "ready-repos.txt").read_text().splitlines():
        line = line.split("#")[0].strip()
        if line:
            out.append(line)
    only = os.environ.get("DOLTON_READY_REPOS")
    return [r for r in out if not only or any(o in r for o in only.split(","))]


def part_any():
    print("== any: repositories that the store does not hold, studied by the coding agent ==", flush=True)
    ws = Workspace()
    if not check(1, "a workspace starts on this computer", ws.up, ws.why):
        return
    rows = []
    # an image that this check brings to the computer goes again at its end
    images = lambda: set(docker("images", "--format", "{{.Repository}}:{{.Tag}}").split())
    before = images()
    try:
        watcher = Agent(ws.base, "claude-code", "claude-code")
        for link in repos():
            source = link.replace("https://", "")
            name = re.sub(r"[^a-z0-9-]", "-", source.split("/")[-1].lower()).strip("-")
            code, out, secs = ws.dolton("install", link, "--yes", most=1800)
            study = re.search(r"wrote it from the repository in (\d+) seconds", out)
            row = {"link": link, "seconds": round(secs), "study_seconds": int(study.group(1)) if study else None,
                   "installed": code == 0, "door": False, "tools": 0, "people": "", "why": ""}
            _, text, _ = http("GET", ws.base + "/api/installs")
            mine = [i for i in as_json(text).get("installs", []) if i.get("source") == source]
            if mine:
                name = mine[0]["name"]
                row["people"] = mine[0].get("people", "")
            if code == 0:
                status, _, _ = http("GET", ws.base + "/", headers={"Host": host_of(ws.base, name)})
                row["door"] = 0 < status < 500 and status not in (403, 404)
                m = re.search(r"For agents:\s+(\d+) tools", out)
                row["tools"] = int(m.group(1)) if m else 0
                if row["tools"]:
                    title = mine[0].get("title", name) if mine else name
                    said, refused = watcher.call("app", {"tab": title, "why": "the readiness check reads the tools"})
                    if refused:
                        row["tools"] = 0
                        row["why"] = said[:200]
            else:
                row["why"] = " ".join(out.strip().splitlines()[-3:])[:400]
            rows.append(row)
            print(f"     {link}: {'in the workspace' if row['installed'] else 'NOT installed'} after {row['seconds']} s"
                  f"{' (study ' + str(row['study_seconds']) + ' s)' if row['study_seconds'] is not None else ''}, door {'yes' if row['door'] else 'no'}, "
                  f"tools {row['tools']}, people {row['people'] or '?'}{'. ' + row['why'] if row['why'] else ''}", flush=True)
            ws.dolton("remove", name, "--data", most=180)
            if os.environ.get("DOLTON_READY_KEEP_IMAGES") != "1":
                for image in images() - before:
                    docker("rmi", "-f", image)
    finally:
        ws.end()
    numbers["any"] = rows
    n = len(rows)
    if not n:
        no(2, "scripts/ready-repos.txt names no repository")
        return
    door = sum(r["door"] for r in rows)
    tools = sum(r["tools"] > 0 for r in rows)
    slow = [r for r in rows if r["installed"] and r["seconds"] > BAR_ANY_S]
    aim = sum(r["installed"] and r["seconds"] <= AIM_ANY_S for r in rows)
    check(2, f"of {n} repositories that the store does not hold, {door} run behind the door (the bar: {round(BAR_DOOR * 100)} in 100)", door >= BAR_DOOR * n,
          "; ".join(f"{r['link'].split('/')[-1]}: {r['why'] or 'no answer at the door'}" for r in rows if not r["door"]))
    check(2, f"each one that runs is in the workspace in {BAR_ANY_S} seconds ({aim} of {n} in {AIM_ANY_S} seconds, the aim)", not slow,
          ", ".join(f"{r['link'].split('/')[-1]} {r['seconds']} s" for r in slow))
    check(5, f"of {n} repositories, {tools} give tools to the agents (the bar: {round(BAR_TOOLS * 100)} in 100)", tools >= BAR_TOOLS * n,
          ", ".join(r["link"].split("/")[-1] for r in rows if not r["tools"]))


def part_team():
    print("== team: a team on a server, two people and their agents ==", flush=True)
    script = HERE / "scripts" / "ready-team.sh"
    if not script.exists():
        no(4, "the check of a team on a server is not written (scripts/ready-team.sh)")
        return
    code, out, secs = run(["sh", str(script)], most=3600)
    for line in out.splitlines():
        m = re.match(r"(ok|NOT)\s+\[(\d)\] (.*)", line)
        if m:
            (ok if m.group(1) == "ok" else no)(int(m.group(2)), m.group(3))
    if code != 0 and not any(s == 4 for s, _ in found):
        no(4, f"the check of a team ended early: {' '.join(out.strip().splitlines()[-3:])[:400]}")
    numbers["team_seconds"] = round(secs)


STEPS = {1: "the person types the line", 2: "the coding agent studies the repository", 3: "the application is in Dolton",
         4: "each person of the team has it", 5: "each agent uses it", 6: "permissions and keys are easy"}


def main():
    parts = [a for a in sys.argv[1:] if a in ("one", "any", "team")] or ["one", "any", "team"]
    if not BIN.exists():
        print(f"ready-check: no program at {BIN}: cargo build -p dolton-agent", file=sys.stderr)
        return 2
    if not docker("version", "--format", "{{.Server.Version}}"):
        print("ready-check: Docker does not answer", file=sys.stderr)
        return 2
    for part in parts:
        {"one": part_one, "any": part_any, "team": part_team}[part]()
    print()
    print(f"The score, by step ({' '.join(parts)}):")
    for step, what in STEPS.items():
        good = sum(1 for s, _ in passed if s == step)
        bad = sum(1 for s, _ in found if s == step)
        state = "not tried" if good + bad == 0 else ("ready" if bad == 0 else "NOT ready")
        print(f"  {step}. {what:<42} {good:>2} of {good + bad:<2} {state}")
    out = HERE / "target" / "ready"
    out.mkdir(parents=True, exist_ok=True)
    (out / "last.json").write_text(json.dumps({"parts": parts, "passed": passed, "found": found, "numbers": numbers}, indent=1))
    print(f"ready-check: {len(passed)} ok, {len(found)} not ok")
    return 1 if found else 0


if __name__ == "__main__":
    sys.exit(main())
