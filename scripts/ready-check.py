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
  python3 scripts/ready-check.py one store any team    # some parts only

The parts:
  one    one person on this computer, with an application that the store of Dolton
         holds (OpenSEO): steps 1, 3, 5 and 6
  store  each other application that the store holds (the folder recipes): it installs
         with no study, its door answers, and the agents have the tools that its recipe names
  any    repositories that the store does not hold, each studied by the coding agent of
         this computer: step 2. The list is scripts/ready-repos.txt. It uses the plan of
         the person's coding agent.
  team   a team on a server (Docker Compose, with this code): steps 4, 5 and 6 for two
         people and their agents

It goes on after a finding and prints each one, so one run gives the whole list. The
last lines are the score for each step and the bars. It needs Docker; `any` needs Claude
Code or Codex, signed in; `team` needs Docker with compose.

The bars (14 Dec 2026):
  for an application of the store, Dolton adds at most 10 seconds to the application's own
    first start, with its image on the disk (the first start itself is the application's)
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
BAR_KNOWN_S = 10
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
        _, text, _ = http("GET", ws.base + "/api/installs/open-seo")
        parts = as_json(text).get("seconds") or {}
        own, app = parts.get("dolton"), parts.get("application")
        numbers["known_dolton_seconds"], numbers["known_application_seconds"] = own, app
        check(1, f"for an application of the store, Dolton adds at most {BAR_KNOWN_S} seconds to the application's own first start "
                 f"(Dolton: {own if own is None else round(own)} s{'' if had_image else ', with the download of its image'}; the first start of the application: {app if app is None else round(app)} s; the whole command: {round(secs)} s)",
              own is not None and (own <= BAR_KNOWN_S or not had_image))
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


def part_store():
    print("== store: each application that the store of Dolton holds ==", flush=True)
    ws = Workspace()
    if not check(1, "a workspace starts on this computer", ws.up, ws.why):
        return
    try:
        agent = Agent(ws.base, "claude-code", "claude-code")
        for file in sorted((HERE / "recipes").glob("*/*.json")):
            recipe = as_json(file.read_text())
            source = recipe.get("source", "")
            if source.endswith("/open-seo"):
                continue  # the part `one` tries it, with more steps
            title = recipe.get("title", source)
            images = [recipe.get("image")] + [w.get("image") for w in recipe.get("with", [])]
            on_disk = all(docker("image", "inspect", "-f", "{{.Id}}", i) for i in images if i) and not recipe.get("build")
            code, out, secs = ws.dolton("install", "https://" + source, "--yes", most=1500)
            _, text, _ = http("GET", ws.base + "/api/installs")
            mine = [i for i in as_json(text).get("installs", []) if i.get("source") == source]
            name = mine[0]["name"] if mine else source.split("/")[-1]
            parts = (mine[0].get("seconds") or {}) if mine else {}
            own, app = parts.get("dolton"), parts.get("application")
            check(1, f"{title}: `dolton install` from the store ends well, with no study by an agent ({round(secs)} s: Dolton {own if own is None else round(own)}, its own start {app if app is None else round(app)})",
                  code == 0 and "studies the repository" not in out, out[-400:])
            if on_disk:
                check(1, f"{title}: Dolton adds at most {BAR_KNOWN_S} seconds", own is not None and own <= BAR_KNOWN_S, own)
            status, _, _ = http("GET", ws.base + recipe.get("health", "/"), headers={"Host": host_of(ws.base, name)})
            check(3, f"{title}: its door for people answers", 0 < status < 400, status)
            if recipe.get("tools") or recipe.get("api"):
                said, refused = agent.call("app", {"tab": mine[0].get("title", title) if mine else title, "why": "the readiness check reads the tools"})
                good = not refused and (recipe.get("tools") or "get" in said)
                why = (mine[0].get("tools_why") if mine else "") or ""
                # an API with a token of the application's own page: the tools come when an owner sets it
                if not good and "when an owner sets the key" in why:
                    ok(5, f"{title}: the agents get its tools after an owner sets one token ({why[:120]})")
                    ws.dolton("remove", name, "--data", most=180)
                    continue
                check(5, f"{title}: the agents have its tools", good, why or said[:300])
                if recipe.get("api") and good:
                    said, refused = agent.call("app", {"tab": mine[0].get("title", title), "tool": "get", "arguments": {"path": recipe["api"]["try"]}, "why": "the readiness check reads through the API"})
                    check(5, f"{title}: an agent reads through its API", not refused and said.startswith("HTTP 2"), said[:200])
            ws.dolton("remove", name, "--data", most=180)
    finally:
        ws.end()


def repos():
    out = []
    # another list (one link a line): DOLTON_READY_LIST names its file
    listed = pathlib.Path(os.environ.get("DOLTON_READY_LIST") or HERE / "scripts" / "ready-repos.txt")
    for line in listed.read_text().splitlines():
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
                   "installed": code == 0, "door": False, "tools": 0, "people": "", "why": "", "after_a_key": False}
            _, text, _ = http("GET", ws.base + "/api/installs")
            mine = [i for i in as_json(text).get("installs", []) if i.get("source", "").lower() == source.lower()]
            if mine:
                name = mine[0]["name"]
                row["people"] = mine[0].get("people", "")
                # the API waits for a token that a person makes in the page of the application
                row["after_a_key"] = "when an owner sets the key" in (mine[0].get("tools_why") or "")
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
                row["why"] = " ".join(out.strip().splitlines()[-14:])[-1500:]
            rows.append(row)
            print(f"     {link}: {'in the workspace' if row['installed'] else 'NOT installed'} after {row['seconds']} s"
                  f"{' (study ' + str(row['study_seconds']) + ' s)' if row['study_seconds'] is not None else ''}, door {'yes' if row['door'] else 'no'}, "
                  f"tools {row['tools']}{' (its API waits for a token that an owner sets)' if row['after_a_key'] else ''}, people {row['people'] or '?'}{'. ' + row['why'] if row['why'] else ''}", flush=True)
            keep = os.environ.get("DOLTON_READY_RECIPES")
            made = ws.folder / ".dolton-agent" / "installed" / name / "recipe.json"
            if keep and row["door"] and made.exists():
                to = pathlib.Path(keep) / source.replace("github.com/", "")
                to.parent.mkdir(parents=True, exist_ok=True)
                shutil.copy(made, to.with_suffix(".json"))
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
    later = sum(r["after_a_key"] for r in rows)
    check(5, f"of {n} repositories, {tools} give tools to the agents at the install (the bar: {round(BAR_TOOLS * 100)} in 100); {later} more give them after an owner sets one token of the application", tools >= BAR_TOOLS * n,
          ", ".join(r["link"].split("/")[-1] for r in rows if not r["tools"]))


def cookie_of(head):
    """The cookie that an answer sets, as a request sends it back."""
    value = head.get("Set-Cookie") or head.get("set-cookie") or ""
    return value.split(";")[0]


class Team:
    """A team on a server of this computer: the Compose project of scripts/self-host.sh,
    with this code, in folders and at a port of its own."""

    def __init__(self, port):
        self.tmp = pathlib.Path(tempfile.mkdtemp(prefix="dolton-ready-team-"))
        self.port = port
        self.base = f"http://127.0.0.1:{port}"
        self.env = dict(os.environ, COMPOSE_PROJECT_NAME="dolton-ready-check", DOLTON_SELFHOST_DIR=str(self.tmp / "settings"), DOLTON_BUILD="1")

    def host(self, *args, most=3000):
        return run(["sh", str(HERE / "scripts" / "self-host.sh"), *args], self.env, most)

    def sign_in(self, out):
        """The session of the person whose one-time link `out` holds."""
        links = re.findall(r"http[^ \n]*enter\?code=[^ \n]*", out)
        if not links:
            return ""
        _, _, head = http("GET", links[-1])
        return cookie_of(head)

    def person(self, cookie):
        return {"Cookie": cookie, "Origin": self.base}

    def agent(self, cookie, name, program):
        _, text, _ = http("POST", self.base + "/_frame/agents", {"name": name, "role": "the readiness check", "vendor": "other"}, self.person(cookie))
        token = as_json(text).get("token", "")
        return Agent(self.base, name, program, token) if token else None

    def open_app(self, name, cookie):
        """A person opens the host of an application in a browser: the status and the
        body of the last answer, and how many answers it took."""
        host = {"Host": f"{name}.localhost:{self.port}", "Accept": "text/html"}
        status, body, head = http("GET", self.base + "/", headers=host)
        steps = 1
        app_cookie = ""
        while status in (302, 303, 307) and steps < 6:
            to = head.get("Location") or head.get("location") or ""
            path = "/" + to.split("://", 1)[-1].split("/", 1)[-1] if "://" in to else to
            at_app = f"{name}.localhost" in to or not "://" in to
            headers = dict(host) if at_app else {}
            if at_app and app_cookie:
                headers["Cookie"] = app_cookie
            if not at_app and cookie:
                headers["Cookie"] = cookie
            status, body, head = http("GET", self.base + path, headers=headers)
            app_cookie = cookie_of(head) or app_cookie
            steps += 1
        return status, body, steps

    def end(self):
        compose = ["docker", "compose", "-f", str(HERE / "docker-compose.team.yml"), "--env-file", str(self.tmp / "settings" / "env"), "--profile", "https"]
        if (self.tmp / "settings" / "env").exists():
            run([*compose, "down", "-v"], self.env, 300)
        shutil.rmtree(self.tmp, ignore_errors=True)


def part_team():
    print("== team: a team on a server, two people and their agents ==", flush=True)
    team = Team(int(os.environ.get("DOLTON_READY_PORT", "8098")))
    name = "open-seo"
    try:
        code, out, secs = team.host("up", "--owner", "ana", "--owner-name", "Ana Reyes", "--name", "Northwind Studio", "--port", str(team.port))
        numbers["team_start_seconds"] = round(secs)
        if not check(4, "a team starts on a server with scripts/self-host.sh", code == 0, out[-500:]):
            return
        runner = docker("ps", "--filter", "label=com.docker.compose.project=dolton-ready-check", "--filter", "label=com.docker.compose.service=runner", "--format", "{{.Status}}")
        check(4, "the server has a runner", runner.startswith("Up"), runner or "no container of the runner")
        mounts = docker("inspect", "-f", "{{range .Mounts}}{{.Source}} {{end}}", "dolton-ready-check-team-1")
        check(4, "the service of the team holds no socket of Docker", "docker.sock" not in mounts, mounts)
        ana = team.sign_in(out)
        _, out, _ = team.host("person", "ben", "Ben Okafor")
        ben = team.sign_in(out)
        if not check(4, "the owner and a second person sign in", bool(ana) and bool(ben)):
            return
        ana_agent = team.agent(ana, "claude-code", "claude-code")
        ben_agent = team.agent(ben, "codex", "codex")
        if not check(5, "each person connects an agent", bool(ana_agent) and bool(ben_agent)):
            return

        # step 1 on a team: the owner tells their agent, and the agent asks
        said, refused = ana_agent.call("setup", {"install": KNOWN})
        check(1, "an agent asks for the application of a repository with one call, and the install waits for an owner", not refused and "waits for the yes of an owner" in said, said[:300])
        # the same command as on one computer, typed on a laptop for the workspace of the server
        token = ana_agent.headers.get("authorization", "").replace("Bearer ", "")
        code, out, _ = run([str(BIN), "install", KNOWN, "--url", team.base + "/mcp"], dict(os.environ, DOLTON_AGENT=token, DOLTON_HOME=str(team.tmp / "home")), 120)
        check(1, "`dolton install <link> --url <the team>` on a laptop asks the server for the install, and it waits for an owner", code == 0 and "waits for the yes of an owner" in out, out[-300:])
        status, text, _ = http("GET", team.base + "/api/installs", headers=team.person(ben))
        check(4, "each person of the team reads what waits and what will run", status == 200 and KNOWN.replace("https://", "") in text and "waits" in text, text[:200])
        status, text, _ = http("POST", f"{team.base}/api/installs/{name}", {"yes": True}, team.person(ben))
        check(6, "a member cannot say yes to an install", status >= 400 and "owner" in text, f"{status} {text[:200]}")
        status, text, _ = http("POST", f"{team.base}/api/installs/{name}", {"yes": True}, {"Authorization": ana_agent.headers.get("authorization", ""), "Origin": team.base})
        state, _ = wait_state(team.base, name, ("waits",), 3, team.person(ana))
        check(6, "an agent cannot say yes to an install", status >= 400 and state.get("state") == "waits", f"{status} {text[:200]}")
        status, text, _ = http("POST", f"{team.base}/api/installs/{name}", {"yes": True}, team.person(ana))
        check(6, "the owner says yes with one request of the page", status == 200, f"{status} {text[:300]}")
        start = time.time()
        state, _ = wait_state(team.base, name, ("on", "failed"), 1500, team.person(ana))
        secs = time.time() - start
        numbers["team_install_seconds"] = round(secs)
        if not check(3, f"the runner of the server starts the application ({round(secs)} seconds after the yes)", state.get("state") == "on", state.get("why", state)):
            print(docker("logs", "--tail", "30", "dolton-ready-check-runner-1"))
            return

        # step 4: each person has it, with no step
        status, body, steps = team.open_app(name, ben)
        check(4, "the second person opens the application at its host name, with the sign-in of Dolton and no other step", status == 200 and "html" in body.lower(), f"{status} after {steps} answers: {body[:200]}")
        status, body, steps = team.open_app(name, "")
        check(4, "a visitor with no sign-in gets no page of the application", not (status == 200 and "openseo" in body.lower().replace(" ", "")) or "one-time link" in body, f"{status}: {body[:200]}")
        status, body, _ = http("GET", team.base + "/", headers={"Host": f"{name}.localhost:{team.port}", "Authorization": ben_agent.headers.get("authorization", "")})
        check(4, "the token of an agent opens no page of the application", status != 200, f"{status}: {body[:120]}")

        # step 5: the agent of each person uses it
        _, text, _ = http("GET", team.base + "/api/applications", headers=team.person(ana))
        apps = [a for a in as_json(text).get("applications", []) if (a.get("installed") or {}).get("name") == name]
        app = apps[0] if apps else {}
        title = app.get("title", "OpenSEO")
        said, refused = ben_agent.call("app", {"tab": title, "why": "the readiness check reads the tools"})
        check(5, "the agent of the second person has the tools of the application, with no new connection", not refused and "project" in said.lower(), said[:300])
        said, refused = ben_agent.call("app", {"tab": title, "tool": "list_projects", "arguments": {}, "why": "the readiness check reads the projects"})
        check(5, "that agent calls a tool of the application", not refused and "is Read" not in said, said[:300])

        # step 6: permissions and keys
        status, text, _ = http("POST", team.base + "/api/applications", {"access": {"id": app.get("id"), "agent": "codex", "level": "read"}}, team.person(ana))
        said, _ = ben_agent.call("app", {"tab": title, "tool": "create_project", "arguments": {"name": "ready-check", "domain": "example.com"}, "why": "the readiness check tries a change"})
        check(6, "the owner sets an agent to Read, and from the next call it changes nothing", status == 200 and "Read" in said, f"{status} {said[:300]}")
        secret = "sk-ready-check-" + os.urandom(6).hex()
        status, text, _ = http("POST", f"{team.base}/api/installs/{name}", {"keys": {"OPENROUTER_API_KEY": secret}}, team.person(ben))
        check(6, "a member cannot set a key", status >= 400, f"{status} {text[:200]}")
        status, text, _ = http("POST", f"{team.base}/api/installs/{name}", {"keys": {"OPENROUTER_API_KEY": secret}}, team.person(ana))
        state, secs = wait_state(team.base, name, ("on", "failed"), 900, team.person(ana))
        check(6, f"the owner sets a key, and the application runs again with it (after {round(secs)} seconds)", status == 200 and state.get("state") == "on" and docker("exec", "dolton-" + name, "printenv", "OPENROUTER_API_KEY") == secret, state.get("why", text[:200]))
        _, text, _ = http("GET", team.base + "/api/installs", headers=team.person(ben))
        said, _ = ben_agent.call("app", {"tab": title, "why": "the readiness check reads the tools"})
        check(6, "no person and no agent reads the value of the key", secret not in text and secret not in said)

        # the server stops and starts: the application is there again for each person
        team.host("down", most=300)
        code, out, _ = team.host("up", "--port", str(team.port))
        good = False
        for _ in range(90):
            status, body, _ = team.open_app(name, ben)
            if status == 200 and "html" in body.lower():
                good = True
                break
            time.sleep(2)
        check(4, "after a stop and a start of the server, the second person opens the application again", code == 0 and good, f"{status}: {body[:200]}")

        # with a domain: HTTPS for the team and for the host of each application
        tls = team.port + 2
        team.env.update(DOLTON_HTTPS_BIND="127.0.0.1", DOLTON_HTTP_PORT=str(team.port + 1), DOLTON_HTTPS_PORT=str(tls))
        code, out, _ = team.host("up", "--port", str(team.port), "--domain", "localhost")
        _, link, _ = team.host("link", "ben")
        links = re.findall(r"https://localhost/enter\?code=[^ \n]*", link)
        jar = str(team.tmp / "ben.jar")
        curl = ["curl", "-sk", "--connect-to", f"::127.0.0.1:{tls}", "-b", jar, "-c", jar, "-H", "Accept: text/html", "-m", "30"]
        good, last = False, ""
        if code == 0 and links:
            for _ in range(60):
                c, _, _ = run([*curl, "-o", "/dev/null", "-w", "%{http_code}", links[-1]], most=40)
                if c == 0:
                    break
                time.sleep(2)
            for _ in range(90):
                _, last, _ = run([*curl, "-L", "-w", "\n%{http_code} %{url_effective}", f"https://{name}.localhost/"], most=60)
                if last.strip().endswith(f"200 https://{name}.localhost/") and "<html" in last.lower():
                    good = True
                    break
                time.sleep(2)
        check(4, "with a domain, the second person opens the application over HTTPS at its own host name", good, f"{out[-200:]} {last[-300:]}")
        _, last, _ = run(["curl", "-sk", "--connect-to", f"::127.0.0.1:{tls}", "-o", "/dev/null", "-w", "%{http_code}", "-m", "20", "https://not-ours.example.com/"], most=30)
        check(4, "the HTTPS server asks for no certificate for a name that is not the team's", last.strip() != "200", last[-100:])
        team.base = "https://localhost"

        status, text, _ = (lambda r: (200 if r[0] == 0 and "leaves" in r[1] else 500, r[1], None))(run(
            ["curl", "-sk", "--connect-to", f"::127.0.0.1:{tls}", "-X", "DELETE", "-H", "Origin: https://localhost", "-H", f"Cookie: {ana}", "-m", "30", f"https://localhost/api/installs/{name}?data=1"], most=40))
        gone = False
        for _ in range(60):
            if not docker("ps", "-aq", "--filter", f"label=dolton.app={name}"):
                gone = True
                break
            time.sleep(1)
        check(3, "the owner takes the application out, and the runner removes its containers", status == 200 and gone, f"{status} {text[:200]}")
    finally:
        for cid in docker("ps", "-aq", "--filter", f"label=dolton.app={name}").split():
            docker("rm", "-f", cid)
        for vol in docker("volume", "ls", "-q", "--filter", f"label=dolton.app={name}").split():
            docker("volume", "rm", vol)
        team.end()
        docker("network", "rm", "dolton-" + name)


STEPS = {1: "the person types the line", 2: "the coding agent studies the repository", 3: "the application is in Dolton",
         4: "each person of the team has it", 5: "each agent uses it", 6: "permissions and keys are easy"}


def main():
    parts = [a for a in sys.argv[1:] if a in ("one", "store", "any", "team")] or ["one", "store", "any", "team"]
    if not BIN.exists():
        print(f"ready-check: no program at {BIN}: cargo build -p dolton-agent", file=sys.stderr)
        return 2
    if not docker("version", "--format", "{{.Server.Version}}"):
        print("ready-check: Docker does not answer", file=sys.stderr)
        return 2
    for part in parts:
        {"one": part_one, "store": part_store, "any": part_any, "team": part_team}[part]()
    print()
    print(f"The score, by step ({' '.join(parts)}):")
    for step, what in STEPS.items():
        good = sum(1 for s, _ in passed if s == step)
        bad = sum(1 for s, _ in found if s == step)
        state = "not tried" if good + bad == 0 else ("ready" if bad == 0 else "NOT ready")
        print(f"  {step}. {what:<42} {good:>2} of {good + bad:<2} {state}")
    out = HERE / "target" / "ready"
    out.mkdir(parents=True, exist_ok=True)
    (out / (os.environ.get("DOLTON_READY_OUT") or "last.json")).write_text(json.dumps({"parts": parts, "passed": passed, "found": found, "numbers": numbers}, indent=1))
    print(f"ready-check: {len(passed)} ok, {len(found)} not ok")
    return 1 if found else 0


if __name__ == "__main__":
    sys.exit(main())
