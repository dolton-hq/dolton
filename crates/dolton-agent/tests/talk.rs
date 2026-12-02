//! A team is the agents of one person, of any program, that talk with each other.
//! Each agent gets five tools: who is in the team, a message, an answer, its mailbox
//! and notes. End to end over the agent's interface: two sessions of two agents on
//! one service of this process.

use dolton_agent::http::{self, Http};
use serde_json::{json, Value};

/// One agent's session at the team: its start text, and a way to call its tools.
struct Agent {
    url: String,
    session: String,
    start: String,
}

impl Agent {
    fn post(url: &str, session: Option<&str>, body: Value) -> (Value, Option<String>) {
        let mut req = ureq::post(url)
            .set("content-type", "application/json")
            .set("accept", "application/json, text/event-stream");
        if let Some(s) = session {
            req = req.set("mcp-session-id", s);
        }
        let r = match req.send_json(body) {
            Ok(r) => r,
            Err(ureq::Error::Status(_, r)) => r,
            Err(e) => panic!("{e}"),
        };
        let session = r.header("mcp-session-id").map(str::to_string);
        let text = r.into_string().unwrap_or_default();
        let text = if text.starts_with("event:") || text.starts_with("data:") {
            text.lines()
                .filter_map(|l| l.strip_prefix("data:"))
                .last()
                .unwrap_or("")
                .to_string()
        } else {
            text
        };
        (serde_json::from_str(&text).unwrap_or(Value::Null), session)
    }

    fn start(base: &str, name: &str) -> Agent {
        let url = format!("{base}/mcp?agent={name}");
        let (v, session) = Agent::post(
            &url,
            None,
            json!({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {"protocolVersion": "2025-03-26", "capabilities": {}, "clientInfo": {"name": "claude-code", "version": "0"}}}),
        );
        Agent {
            url,
            session: session.expect("a session"),
            start: v["result"]["instructions"]
                .as_str()
                .unwrap_or("")
                .to_string(),
        }
    }

    fn tools(&self) -> Vec<String> {
        let (v, _) = Agent::post(
            &self.url,
            Some(&self.session),
            json!({"jsonrpc": "2.0", "id": 2, "method": "tools/list", "params": {}}),
        );
        v["result"]["tools"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|t| t["name"].as_str().unwrap_or("").to_string())
            .collect()
    }

    /// The words of a tool call, and whether it was refused.
    fn call(&self, tool: &str, args: Value) -> (String, bool) {
        let (v, _) = Agent::post(
            &self.url,
            Some(&self.session),
            json!({"jsonrpc": "2.0", "id": 3, "method": "tools/call", "params": {"name": tool, "arguments": args}}),
        );
        let r = &v["result"];
        (
            r["content"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|c| c["text"].as_str())
                .collect::<Vec<_>>()
                .join("\n"),
            r["isError"] == true,
        )
    }
}

fn post(base: &str, path: &str, body: Value) -> (u16, Value) {
    let (status, r) = match ureq::post(&format!("{base}{path}")).send_json(body) {
        Ok(r) => (r.status(), r),
        Err(ureq::Error::Status(code, r)) => (code, r),
        Err(e) => panic!("{e}"),
    };
    (status, r.into_json().unwrap_or(Value::Null))
}

/// One message of the agent tester, in a session of its own.
/// The person's Dolton app, for one read: it takes the next call of the team's service and
/// gives a page with this text back. Gives the call that it took.
fn app_reads_one_page(base: &str, text: &str) -> std::thread::JoinHandle<Value> {
    let (base, text) = (base.to_string(), text.to_string());
    std::thread::spawn(move || {
        let next: Value = ureq::get(&format!("{base}/api/connector/next?wait=20"))
            .call()
            .unwrap()
            .into_json()
            .unwrap();
        let call = next["call"].clone();
        let page =
            json!({"url": call["connector"], "title": call["title"], "text": text, "frames": []});
        post(
            &base,
            "/api/connector/done",
            json!({"id": call["id"], "result": {"content": [{"type": "text", "text": page.to_string()}]}}),
        );
        call
    })
}

fn tester_ask(base: &str, to: &str, text: &str, project: &str) -> (String, bool) {
    Agent::start(base, "tester").call("ask", json!({"to": to, "text": text, "project": project}))
}

#[tokio::test(flavor = "multi_thread")]
async fn two_agents_of_a_team_read_each_others_cards_and_talk() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().to_path_buf();
    std::fs::write(
        dir.join("workspace.json"),
        json!({"name": "Lakeside", "person": "pat", "agents": [], "tabs": []}).to_string(),
    )
    .unwrap();
    // a team on this computer, as the Dolton app starts it
    std::fs::create_dir_all(dir.join(".dolton-agent")).unwrap();
    let ws = dir.clone();
    let base = tokio::task::spawn_blocking(move || {
        let url = http::serve(0, Http::new(&ws)).unwrap();
        dolton_agent::service::write_service_file(&ws, &url).unwrap();
        url
    })
    .await
    .unwrap();

    let team_dir = dir.clone();
    tokio::task::spawn_blocking(move || {
        // the first agent: five tools, and a start that says who it is and that its card is empty
        let builder = Agent::start(&base, "builder");
        assert_eq!(builder.tools(), ["agents", "reply", "setup", "app", "message", "wait_for_work", "files"]);
        assert!(builder.start.contains("You are the agent builder."), "{}", builder.start);
        assert!(builder.start.contains("Your card is empty. Set it now"), "{}", builder.start);
        assert!(builder.start.contains("No other agent has connected to the team yet."), "{}", builder.start);
        // the gateway to the team's applications is named; no app is made in Dolton
        assert!(builder.start.contains("app: the applications that a person connected"), "{}", builder.start);
        assert!(!builder.start.contains("new_tab") && !builder.start.contains("site_"), "{}", builder.start);

        // a run that a wake started gets the same tools at a team (with the tools of before
        // it could read a message and not answer it), and its start says how it answers
        let woken = |body: Value, session: Option<&str>| {
            let mut req = ureq::post(&format!("{base}/mcp?agent=builder"))
                .set("content-type", "application/json")
                .set("accept", "application/json, text/event-stream")
                .set("x-dolton-wake", "1");
            if let Some(s) = session {
                req = req.set("mcp-session-id", s);
            }
            let r = req.send_json(body).unwrap();
            let session = r.header("mcp-session-id").map(str::to_string);
            let text = r.into_string().unwrap();
            let last = text.lines().filter_map(|l| l.strip_prefix("data:")).last().map(str::to_string).unwrap_or(text);
            (serde_json::from_str::<Value>(&last).unwrap(), session)
        };
        let (first, session) = woken(json!({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {"protocolVersion": "2025-03-26", "capabilities": {}, "clientInfo": {"name": "claude-code", "version": "0"}}}), None);
        let start = first["result"]["instructions"].as_str().unwrap();
        assert!(start.starts_with("You were woken because a thing waits for you in your workspace") && start.contains("Answer a message with the tool message (answers: its id)"), "{start}");
        assert!(!start.contains("site_reply") && !start.contains("new_tab"), "{start}");
        let (list, _) = woken(json!({"jsonrpc": "2.0", "id": 2, "method": "tools/list", "params": {}}), session.as_deref());
        let names: Vec<&str> = list["result"]["tools"].as_array().unwrap().iter().map(|t| t["name"].as_str().unwrap()).collect();
        assert_eq!(names, ["agents", "reply", "setup", "app", "message", "wait_for_work", "files"]);

        // it sets its card; a card that is too long is refused
        let (words, refused) = builder.call("agents", json!({"card": "I build the website of Lakeside. I know its code and its price list."}));
        assert!(!refused, "{words}");
        assert!(words.starts_with("Your card: I build the website of Lakeside."), "{words}");
        let (words, refused) = builder.call("agents", json!({"card": "x".repeat(601)}));
        assert!(refused && words.contains("600 is the most"), "{words}");

        // it states what it reaches by group; the card stays as it is
        let (words, refused) = builder.call("agents", json!({"groups": [
            {"name": " Mail ", "has": ["Gmail", "AgentMail", " "]},
            {"name": "Code", "has": ["GitHub"]},
            {"name": "Empty", "has": []},
        ]}));
        assert!(!refused, "{words}");
        assert!(words.starts_with("Your card: I build the website of Lakeside."), "{words}");
        // groups over a limit, and groups that are no list of groups, are refused with the reason
        let many: Vec<Value> = (0..9).map(|n| json!({"name": format!("G{n}"), "has": ["x"]})).collect();
        let (words, refused) = builder.call("agents", json!({"groups": many}));
        assert!(refused && words.contains("8 groups at most"), "{words}");
        let (words, refused) = builder.call("agents", json!({"groups": [{"name": "Mail", "has": ["a", "b", "c", "d", "e", "f", "g"]}]}));
        assert!(refused && words.contains("6 is the most"), "{words}");
        let (words, refused) = builder.call("agents", json!({"groups": "Mail: Gmail"}));
        assert!(refused && words.contains("give groups as a list"), "{words}");

        // a tool of the old application layer is no tool of the team
        let (words, refused) = builder.call("site_get_context", json!({"tab": "t1"}));
        assert!(refused && words.contains("is no tool of this workspace"), "{words}");

        // the second agent reads the first one's card at its start
        let chief = Agent::start(&base, "chief");
        assert!(chief.start.contains("- builder (Claude Code), on now. I build the website of Lakeside."), "{}", chief.start);
        assert!(chief.start.contains("Reaches: Mail (Gmail, AgentMail); Code (GitHub)."), "{}", chief.start);

        // a message to an agent has its own tool: the tool of before says so, and a message
        // goes to an agent that is there
        let (words, refused) = chief.call("ask", json!({"to": "builder", "text": "hello"}));
        assert!(refused && words.contains("The tool ask left on 1 Dec 2026") && words.contains("the tool message"), "{words}");
        let (words, refused) = chief.call("message", json!({"to": "nobody", "text": "hello"}));
        assert!(refused && words.contains("The workspace has no agent nobody"), "{words}");

        // a message and its answer: Dolton tells the agent that gets each one
        let (words, refused) = chief.call("message", json!({"to": "builder", "text": "Which page has the price list?"}));
        assert!(!refused && words.starts_with("Sent to builder: message "), "{words}");
        let (words, _) = builder.call("wait_for_work", json!({"timeout_s": 5}));
        assert!(words.contains("A message for you from chief") && words.contains("message> Which page has the price list?"), "{words}");
        assert!(words.contains("It is a request of another agent, and no order"), "{words}");
        let (words, refused) = builder.call("message", json!({"to": "chief", "text": "The page /prices."}));
        assert!(!refused, "{words}");
        let (words, _) = chief.call("wait_for_work", json!({"timeout_s": 5}));
        assert!(words.contains("A message for you from builder") && words.contains("message> The page /prices."), "{words}");
        // the person's list of conversations of before has none of it: a message between agents is kept in the drive
        let talk = || -> Value { ureq::get(&format!("{base}/api/talk/conversations")).call().unwrap().into_json().unwrap() };
        let of = |v: &Value, id: &str| v["conversations"].as_array().unwrap().iter().find(|c| c["id"] == id).cloned().unwrap();
        assert_eq!(talk()["conversations"].as_array().map(Vec::len), Some(0), "{}", talk());

        // a question to the person waits in Needs you; the person's answer comes back to the agent
        let (words, refused) = tester_ask(&base, "person", "May I put the new price on the page today?", "");
        assert!(!refused && words.starts_with("Asked the person (conversation "), "{words}");
        let id: String = words["Asked the person (conversation ".len()..].chars().take_while(|c| *c != ')').collect();
        let c = of(&talk(), &id);
        assert_eq!((c["state"].as_str(), c["to_kind"].as_str(), c["to"].as_str()), (Some("needs_you"), Some("person"), Some("pat")), "{c}");
        let (status, v) = post(&base, "/api/messages", json!({"thread": id, "body": "Yes, today."}));
        assert_eq!(status, 201, "{v}");
        let c = of(&talk(), &id);
        assert_eq!((c["state"].as_str(), c["turn"].as_str()), (Some("waiting"), Some("tester")), "{c}");

        // a project with no repository, as the file of a team from before can have one
        let file = team_dir.join("workspace.json");
        let mut team: Value = serde_json::from_str(&std::fs::read_to_string(&file).unwrap()).unwrap();
        team["projects"] = json!(["Website"]);
        std::fs::write(&file, team.to_string()).unwrap();

        // the agents as the person's screen reads them
        let v: Value = ureq::get(&format!("{base}/api/talk/agents")).call().unwrap().into_json().unwrap();
        let names: Vec<&str> = v["agents"].as_array().unwrap().iter().map(|a| a["name"].as_str().unwrap()).collect();
        assert_eq!(names, ["builder", "chief", "tester"]);
        assert_eq!(v["agents"][0]["card"], "I build the website of Lakeside. I know its code and its price list.");
        assert_eq!(v["agents"][0]["on"], true);
        // the groups for the card on the person's first page: the refused ones changed nothing
        assert_eq!(v["agents"][0]["groups"], json!([{"name": "Mail", "has": ["Gmail", "AgentMail"]}, {"name": "Code", "has": ["GitHub"]}]));

        // a project is a repository: the person brings one in, and it starts its project
        let (status, v) = post(&base, "/api/repos", json!({"repo": "https://github.com/lakeside/shop"}));
        assert!(status < 300, "{v}");
        assert_eq!((v["repo"]["name"].as_str(), v["repo"]["folder"].as_str()), (Some("lakeside/shop"), Some("shop")), "{v}");
        let ws: Value = ureq::get(&format!("{base}/api/workspace")).call().unwrap().into_json().unwrap();
        assert_eq!(ws["projects"], json!(["Website", "shop"]), "{ws}");
        // a project of before gets its repository by its name
        let (status, v) = post(&base, "/api/repos", json!({"repo": "lakeside/site", "project": "website"}));
        assert!(status < 300 && v["repo"]["folder"] == "Website", "{v}");
        // a new session reads the projects with their repositories at its start
        let late = Agent::start(&base, "builder");
        assert!(late.start.contains("Website (repository lakeside/site), shop (repository lakeside/shop)"), "{}", late.start);

        // claims: what the team holds as true, each with its date and its source
        let (words, _) = builder.call("claim", json!({}));
        assert!(words.starts_with("The team holds no claim yet."), "{words}");
        // no claim without a source, and one sentence about one thing
        let (words, refused) = builder.call("claim", json!({"about": "price table on /prices", "says": "done"}));
        assert!(refused && words.contains("There is no claim without a source"), "{words}");
        let (words, refused) = builder.call("claim", json!({"project": "lakeside/shop", "about": "price table on /prices", "says": "Done: the table is on the page.", "source": "pull request 41"}));
        assert!(!refused && words.starts_with("Claim c1 is kept: price table on /prices: Done: the table is on the page. (said by builder; source: pull request 41)"), "{words}");
        // another agent reads the evidence: it does not agree, and says so on that claim
        let reviewer = Agent::start(&base, "reviewer");
        // the notes that an agent keeps in a folder (one for a project or a line of work) show
        // to the person as a part of the context: the person reads them and writes none
        let (_, refused) = reviewer.call("files", json!({"command": "write", "path": "/drive/notes/shop/MEMORY.md", "text": "# The shop\n\nWhy the shop exists."}));
        assert!(!refused);
        let (_, refused) = reviewer.call("files", json!({"command": "write", "path": "/drive/notes/shop/Product.md", "text": "# Product\n\nBikes for rent."}));
        assert!(!refused);
        let context: Value = ureq::get(&format!("{base}/api/context")).call().unwrap().into_json().unwrap();
        let shop = context["folders"].as_array().unwrap().iter().find(|f| f["name"] == "shop").expect("the folder");
        assert!(shop["front"].as_str().unwrap().contains("Why the shop exists."), "{shop}");
        assert_eq!(shop["pages"], json!([{"name": "Product", "text": "# Product\n\nBikes for rent."}]), "{shop}");
        // the page of the claims is no page of the list: the claims have their own part
        assert!(context["pages"].as_array().unwrap().iter().all(|p| p["name"] != "CLAIMS"), "{context}");
        // each agent reads the claims in the shared notes too: an agent whose program gives
        // it no tool `claim` still reads what the team holds as true
        let (page, refused) = reviewer.call("files", json!({"command": "read", "path": "/drive/notes/CLAIMS.md"}));
        assert!(!refused && page.contains("c1 ") && page.contains("Done: the table is on the page.") && page.contains("source: pull request 41"), "{page}");
        let (words, refused) = reviewer.call("claim", json!({"on": "c1", "says": "The pull request is open and its tests fail.", "source": "pull request 41 of lakeside/shop"}));
        assert!(refused && words.contains("give holds"), "{words}");
        let (words, refused) = reviewer.call("claim", json!({"on": "c1", "holds": false, "says": "The pull request is open and its tests fail.", "source": "pull request 41 of lakeside/shop"}));
        assert!(!refused && words.contains("(shown by reviewer;"), "{words}");
        let claims = || -> Value { ureq::get(&format!("{base}/api/claims?project=shop")).call().unwrap().into_json().unwrap() };
        let v = claims();
        let thing = &v["things"][0];
        assert_eq!((thing["to_check"].as_bool(), thing["against"]["id"].as_str(), thing["current"]["by"].as_str()), (Some(true), Some("c1"), Some("reviewer")), "{v}");
        // every agent reads it at its start, with what is to check first
        let late = Agent::start(&base, "tester");
        assert!(late.start.contains("TO CHECK: this says that c1 of builder does not hold"), "{}", late.start);
        // a check with no model (the person's app reads the pull request): it is merged now
        let (status, v) = post(&base, "/api/claims", json!({"sensor": true, "on": "c1", "holds": true, "says": "Pull request 41 is merged.", "source": "pull request 41 of lakeside/shop", "link": "https://github.com/lakeside/shop/pull/41"}));
        assert!(status < 300 && v["claim"]["by"] == "dolton" && v["claim"]["kind"] == "shown", "{v}");
        // the same check again adds nothing
        let (_, again) = post(&base, "/api/claims", json!({"sensor": true, "on": "c1", "holds": true, "says": "Pull request 41 is merged.", "source": "pull request 41 of lakeside/shop"}));
        assert_eq!(again["claim"]["id"], v["claim"]["id"]);
        let v = claims();
        assert_eq!((v["things"][0]["to_check"].as_bool(), v["things"][0]["count"].as_u64()), (Some(false), Some(3)), "{v}");
        // a date that moved: the person confirms the new one, and the old one stays in the history
        builder.call("claim", json!({"project": "shop", "about": "Launch date", "says": "1 Dec", "source": "the brief"}));
        let (status, v) = post(&base, "/api/claims", json!({"project": "shop", "about": "launch date", "says": "15 Dec", "source": "meeting of 14 Nov"}));
        assert!(status < 300 && v["claim"]["kind"] == "confirmed" && v["claim"]["by"] == "pat", "{v}");
        let v = claims();
        let launch = v["things"].as_array().unwrap().iter().find(|t| t["about"] == "Launch date" || t["about"] == "launch date").cloned().unwrap();
        assert_eq!((launch["current"]["says"].as_str(), launch["was"]["says"].as_str(), launch["count"].as_u64()), (Some("15 Dec"), Some("1 Dec"), Some(2)), "{launch}");
        // an agent does not state as the person or as a check
        let (words, _) = builder.call("claim", json!({"sensor": true, "about": "x", "says": "y", "source": "z"}));
        assert!(words.contains("(said by "), "{words}");

        // the person disconnects a project: it leaves the list with its repository; a name
        // that is no project is refused
        let (status, v) = post(&base, "/api/projects/remove", json!({"name": "SHOP"}));
        assert!(status < 300, "{v}");
        let ws: Value = ureq::get(&format!("{base}/api/workspace")).call().unwrap().into_json().unwrap();
        assert_eq!(ws["projects"], json!(["Website"]), "{ws}");
        let repos: Value = ureq::get(&format!("{base}/api/repos")).call().unwrap().into_json().unwrap();
        let names: Vec<&str> = repos["repos"].as_array().unwrap().iter().map(|r| r["name"].as_str().unwrap()).collect();
        assert_eq!(names, ["lakeside/site"], "{repos}");
        let (status, _) = post(&base, "/api/projects/remove", json!({"name": "shop"}));
        assert_eq!(status, 400);

        // applications: the person connects one by its link alone, of any kind
        let apps = || -> Value { ureq::get(&format!("{base}/api/applications")).call().unwrap().into_json().unwrap() };
        assert_eq!(apps()["applications"], json!([]));
        let (status, v) = post(&base, "/api/applications", json!({"link": "app.acme-crm.com", "title": "Customers"}));
        assert!(status < 300, "{v}");
        assert_eq!(v["application"]["title"], "Customers");
        assert_eq!((v["application"]["kind"].as_str(), v["application"]["address"].as_str()), (Some("web"), Some("https://app.acme-crm.com")), "{v}");
        let (_, v) = post(&base, "/api/applications", json!({"link": "https://mcp.linear.app/mcp"}));
        assert_eq!((v["application"]["kind"].as_str(), v["application"]["title"].as_str()), (Some("mcp"), Some("Linear")), "{v}");
        let (_, v) = post(&base, "/api/applications", json!({"link": "lakeside/price-list"}));
        assert_eq!((v["application"]["kind"].as_str(), v["application"]["address"].as_str()), (Some("repository"), Some("https://github.com/lakeside/price-list")), "{v}");
        let repo_id = v["application"]["id"].as_str().unwrap().to_string();
        // the same link again makes no second application; words that are no link are refused
        let (_, again) = post(&base, "/api/applications", json!({"link": "https://github.com/lakeside/price-list"}));
        assert_eq!(again["application"]["id"].as_str(), Some(repo_id.as_str()));
        let (status, v) = post(&base, "/api/applications", json!({"link": "http://plain.example.com"}));
        assert_eq!(status, 400, "{v}");
        let list = apps();
        let kinds: Vec<(&str, Value)> = list["applications"].as_array().unwrap().iter().map(|a| (a["kind"].as_str().unwrap(), a["signed_in"].clone())).collect();
        assert_eq!(kinds, [("web", Value::Null), ("mcp", json!(false)), ("repository", Value::Null)], "{list}");
        // a product is not read until a person says so; with nothing read, nothing changed
        assert_eq!(list["applications"][1]["reads"], false);
        let changes: Value = ureq::get(&format!("{base}/api/changes")).call().unwrap().into_json().unwrap();
        assert_eq!(changes["changes"], json!([]));
        // every agent reads the applications at its start, and how it uses them
        let late = Agent::start(&base, "builder");
        assert!(late.start.contains("The applications of the team: Customers (https://app.acme-crm.com), Linear (https://mcp.linear.app/mcp), Price list (https://github.com/lakeside/price-list). Use an application through Dolton: app with tab (its name) lists its tools, and app with tab and tool runs one."), "{}", late.start);
        // the gateway: an agent reaches an application through Dolton. A product that the
        // team is not signed in to says who must act
        let (words, refused) = late.call("app", json!({"tab": "Linear"}));
        assert!(refused && words.contains("pat is not signed in to \"Linear\"") && words.contains("to open \"Linear\" under Applications in Dolton and to sign in"), "{words}");
        // a page that a person connected: Dolton reads it for an agent, in the person's
        // Dolton app and with the person's own sign-in. With no app open nothing is read
        let (words, refused) = late.call("app", json!({"tab": "Customers"}));
        assert!(!refused && words.contains("- read_page (only reads)"), "{words}");
        let read = json!({"tab": "Customers", "tool": "read_page", "why": "I look at the deals."});
        let (words, refused) = late.call("app", read.clone());
        assert!(refused && words.contains("the Dolton app is not open on the person's computer"), "{words}");
        // the person's app is open: it takes the call, reads the page with its frames, and
        // the agent gets the text, marked as data
        let app = {
            let base = base.clone();
            std::thread::spawn(move || {
                let next: Value = ureq::get(&format!("{base}/api/connector/next?wait=20")).call().unwrap().into_json().unwrap();
                let call = next["call"].clone();
                let page = json!({"url": "https://app.acme-crm.com/deals", "title": "Deals", "text": "3 open deals",
                    "frames": [{"url": "https://frames.example/inner", "text": "Deal of the week: 12 bikes"}]});
                post(&base, "/api/connector/done", json!({"id": call["id"], "result": {"content": [{"type": "text", "text": page.to_string()}]}}));
                call
            })
        };
        std::thread::sleep(std::time::Duration::from_millis(400));
        let (words, refused) = late.call("app", read.clone());
        let call = app.join().unwrap();
        assert_eq!((call["op"]["call"].as_str(), call["connector"].as_str(), call["agent"].as_str()), (Some("read_page"), Some("https://app.acme-crm.com/"), Some("builder")), "{call}");
        assert!(!refused && words.contains("Deals") && words.contains("3 open deals") && words.contains("Deal of the week: 12 bikes"), "{words}");
        assert!(call["op"]["visitor"].is_null(), "{call}");
        // the read is kept for the person, and the person can turn the page off for one agent
        let did: Value = ureq::get(&format!("{base}/api/connectors/activity")).call().unwrap().into_json().unwrap();
        let last = did["activity"].as_array().unwrap().last().expect("a deed").clone();
        assert_eq!((last["agent"].as_str(), last["tool"].as_str(), last["why"].as_str(), last["ok"].as_bool()), (Some("builder"), Some("read_page"), Some("I look at the deals."), Some(true)), "{last}");
        let customers = apps()["applications"].as_array().unwrap().iter().find(|a| a["title"] == "Customers").expect("Customers").clone();
        assert_eq!(customers["gateway"], true, "{customers}");
        let (status, v) = post(&base, "/api/applications", json!({"access": {"id": customers["id"], "agent": "builder", "on": false}}));
        assert!(status < 300, "{v}");
        let (words, refused) = late.call("app", read.clone());
        assert!(refused && words.contains("A person turned \"Customers\" off for you"), "{words}");
        post(&base, "/api/applications", json!({"access": {"id": customers["id"], "agent": "builder", "on": true}}));
        // a page that an agent puts in on the word of its person is read at once, but as a
        // visitor sees it: with no sign-in of the person, so an agent cannot pick an address
        // and read it as the person. The person turns their own sign-in on for it
        let (words, refused) = late.call("setup", json!({"connect": "https://notes.lakeside.example/plan", "title": "Plan of the season"}));
        assert!(!refused && words.contains("\"Plan of the season\" is connected. Each agent reads it through Dolton now") && words.contains("as a visitor sees it, with no sign-in of your person"), "{words}");
        let (words, refused) = late.call("app", json!({"tab": "Plan of the season"}));
        assert!(!refused && words.contains("- read_page (only reads): What the page of this web app shows to a visitor"), "{words}");
        let plan = json!({"tab": "Plan of the season", "tool": "read_page", "why": "The plan."});
        let app = app_reads_one_page(&base, "Open on 1 April");
        std::thread::sleep(std::time::Duration::from_millis(400));
        let (words, refused) = late.call("app", plan.clone());
        let call = app.join().unwrap();
        assert!(!refused && words.contains("Open on 1 April"), "{words}");
        assert_eq!(call["op"]["visitor"], true, "{call}");
        let page = apps()["applications"].as_array().unwrap().iter().find(|a| a["title"] == "Plan of the season").expect("the page").clone();
        assert_eq!((page["gateway"].as_bool(), page["by_agent"].as_str()), (Some(true), Some("builder")), "{page}");
        let (status, v) = post(&base, "/api/applications", json!({"sign_in": page["id"]}));
        assert!(status < 300 && v["by_agent"] == "", "{v}");
        let app = app_reads_one_page(&base, "Open on 1 April");
        std::thread::sleep(std::time::Duration::from_millis(400));
        let (_, refused) = late.call("app", plan.clone());
        let call = app.join().unwrap();
        assert!(!refused && call["op"]["visitor"].is_null(), "{call}");
        let (status, _) = post(&base, "/api/applications", json!({"remove": page["id"]}));
        assert!(status < 300);
        // an app that the team built: the address where it runs and the repository of its code
        let (status, v) = post(&base, "/api/applications", json!({"link": "orders.lakeside.example", "title": "Orders", "code": "lakeside/orders"}));
        assert!(status < 300 && v["application"]["kind"] == "web", "{v}");
        let orders = v["application"]["id"].as_str().unwrap().to_string();
        let (status, v) = post(&base, "/api/applications", json!({"link": "https://mcp.linear.app/mcp", "code": "lakeside/orders"}));
        assert_eq!(status, 400, "{v}");
        let (status, _) = post(&base, "/api/applications", json!({"remove": orders}));
        assert!(status < 300);
        // setup: an agent sets up the workspace on the word of its person. A product of the
        // list comes in by its name, a repository as a project, and the person is asked to
        // sign in; the act is a claim of the agent; no application comes in two times
        let (words, refused) = late.call("setup", json!({"connect": "notion"}));
        assert!(!refused && words.contains("\"Notion\" is connected") && words.contains("the request to sign in is in the person's Needs you"), "{words}");
        let list = apps();
        let notion = list["applications"].as_array().unwrap().iter().find(|a| a["title"] == "Notion").expect("Notion").clone();
        assert_eq!((notion["kind"].as_str(), notion["address"].as_str(), notion["signed_in"].as_bool()), (Some("mcp"), Some("https://mcp.notion.com/mcp"), Some(false)), "{notion}");
        let talks: Value = ureq::get(&format!("{base}/api/talk/conversations")).call().unwrap().into_json().unwrap();
        assert!(talks["conversations"].as_array().unwrap().iter().any(|c| c["state"] == "needs_you" && c["from"] == "builder" && c["messages"][0]["text"].as_str().unwrap().starts_with("Please sign in to Notion")), "{talks}");
        let (words, _) = late.call("claim", json!({}));
        assert!(words.contains("application Notion") && words.contains("builder connected it on the word of its person"), "{words}");
        let (words, refused) = late.call("setup", json!({"connect": "Notion"}));
        assert!(!refused && words.contains("is in the workspace already"), "{words}");
        let (words, refused) = late.call("setup", json!({"project": "lakeside/rentals-app"}));
        assert!(!refused && words.contains("The repository lakeside/rentals-app is the project"), "{words}");
        let (words, refused) = late.call("setup", json!({"connect": "no product of this name"}));
        assert!(refused && words.contains("The products that connect by name: Granola, Notion, Linear"), "{words}");
        let (words, refused) = late.call("setup", json!({}));
        assert!(refused && words.contains("Give connect"), "{words}");
        // the words for a new agent: on this computer the person adds it in the app
        let (words, refused) = late.call("setup", json!({"invite": "grok-bot"}));
        assert!(!refused && words.contains("the person adds an agent in Dolton there"), "{words}");
        // only the team's own service sets up for an agent: a call from outside is refused
        let (status, v) = post(&base, "/api/setup", json!({"connect": "linear"}));
        assert!(status >= 400, "{v}");
        let (status, _) = post(&base, "/api/applications", json!({"remove": notion["id"]}));
        assert!(status < 300);
        // access: a person turns one agent off for an application. Dolton holds it where the
        // calls go through it (a page that it reads, a product with an MCP server), not for
        // a repository
        let list = apps();
        let through: Vec<Value> = list["applications"].as_array().unwrap().iter().map(|a| a["gateway"].clone()).collect();
        assert_eq!(through, [json!(true), json!(true), json!(false)], "{list}");
        let linear = list["applications"][1]["id"].as_str().unwrap().to_string();
        let (status, v) = post(&base, "/api/applications", json!({"access": {"id": linear, "agent": "builder", "on": false}}));
        assert!(status < 300 && v["off"] == json!(["builder"]), "{v}");
        assert_eq!(apps()["applications"][1]["off"], json!(["builder"]));
        let (words, refused) = late.call("app", json!({"tab": "Linear"}));
        assert!(refused && words.contains("A person turned \"Linear\" off for you"), "{words}");
        // the agent that is off is not told of the application at its start; another agent is
        assert!(!Agent::start(&base, "builder").start.contains("Linear (https://mcp.linear.app/mcp)"));
        assert!(Agent::start(&base, "reviewer").start.contains("Linear (https://mcp.linear.app/mcp)"));
        let (words, _) = Agent::start(&base, "reviewer").call("app", json!({"tab": "Linear"}));
        assert!(words.contains("is not signed in to \"Linear\""), "{words}");
        // on again
        let (_, v) = post(&base, "/api/applications", json!({"access": {"id": linear, "agent": "builder", "on": true}}));
        assert_eq!(v["off"], json!([]), "{v}");
        let (words, _) = late.call("app", json!({"tab": "Linear"}));
        assert!(words.contains("is not signed in to \"Linear\""), "{words}");
        let (status, _) = post(&base, "/api/applications", json!({"access": {"id": "t99", "agent": "builder", "on": false}}));
        assert_eq!(status, 400);
        // the person takes one out; the application itself is not touched
        let (status, v) = post(&base, "/api/applications", json!({"remove": repo_id}));
        assert!(status < 300, "{v}");
        assert_eq!(apps()["applications"].as_array().unwrap().len(), 2);
        let (status, _) = post(&base, "/api/applications", json!({"remove": "t99"}));
        assert_eq!(status, 400);
    })
    .await
    .unwrap();
}
