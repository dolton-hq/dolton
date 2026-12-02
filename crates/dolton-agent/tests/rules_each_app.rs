//! Rules that hold in each application, whatever it is: a CRM, a mailbox (no rows and
//! no columns), an application of the workspace, and the objects. A person sets what a
//! call must be like; Dolton checks each call of each agent before it runs; no second
//! "Acme" is made beside "Acme Ltd"; and each refusal is in the record.

mod common;
mod product;

use common::{get, Mcp};
use dolton_agent::http::Http;
use dolton_agent::signin::Signins;
use product::{product, sign_in};
use serde_json::{json, Value};

fn tool(name: &str, reads: bool) -> Value {
    json!({"name": name, "description": name.replace('_', " "), "inputSchema": {"type": "object"}, "annotations": {"readOnlyHint": reads}})
}

fn post(base: &str, path: &str, body: Value) -> Value {
    match ureq::post(&format!("{base}{path}")).send_json(body) {
        Ok(r) | Err(ureq::Error::Status(_, r)) => r.into_json().unwrap_or(Value::Null),
        Err(e) => panic!("{e}"),
    }
}

#[test]
fn a_person_sets_the_rules_of_each_application_and_dolton_checks_each_call() {
    let (crm, mail) = (product(), product());
    crm.lock().unwrap().tools = Some(vec![
        tool("search_companies", true),
        tool("create_company", false),
        tool("update_company", false),
        tool("log_note", false),
    ]);
    crm.lock().unwrap().answers.insert("search_companies".into(), json!({"companies": [{"id": "co_17", "name": "Acme Ltd.", "domain": "acme.example"}, {"id": "co_22", "name": "Northwind Pay"}]}));
    mail.lock().unwrap().tools = Some(vec![tool("list_mail", true), tool("send_mail", false)]);
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().to_path_buf();
    std::fs::write(
        dir.join("workspace.json"),
        json!({"name": "Dolton", "person": "yara", "agents": [{"name": "gtm", "role": ""}, {"name": "claude-code", "role": ""}],
            "tabs": [
                {"id": "t1", "title": "CRM", "connector": format!("{}/mcp", crm.lock().unwrap().base)},
                {"id": "t2", "title": "Mail", "connector": format!("{}/mcp", mail.lock().unwrap().base)},
            ]})
        .to_string(),
    )
    .unwrap();
    std::fs::create_dir_all(dir.join(".dolton-agent")).unwrap();
    let signins = Signins::with(&dir, Some("k"), true).unwrap();
    sign_in(&signins, &crm, "t1", "yara", "");
    sign_in(&signins, &mail, "t2", "yara", "");
    let mut h = Http::new(&dir);
    h.signins = Some(signins);
    let base = dolton_agent::http::serve(0, h.clone()).unwrap();
    dolton_agent::service::write_service_file(&dir, &base).unwrap();
    for agent in ["gtm", "claude-code"] {
        post(
            &base,
            &format!("/api/agents/{agent}/access"),
            json!({"levels": {"t1": "write", "t2": "write"}}),
        );
    }
    let gtm = Mcp::open(&base, "gtm", "grok-bot");
    let code = Mcp::open(&base, "claude-code", "claude-code");
    let (made, refused) = gtm.call("setup", json!({"make": "Playbook"}));
    assert!(!refused, "{made}");

    // no agent sets a rule; a rule that says nothing is no rule
    let v = post(
        &base,
        "/api/applications/CRM/rules",
        json!({"agent": "gtm", "rules": []}),
    );
    assert!(
        v["error"].as_str().unwrap().contains("Only a person"),
        "{v}"
    );
    let v = post(
        &base,
        "/api/applications/CRM/rules",
        json!({"rules": [{"tool": "create_company"}]}),
    );
    assert!(v["error"].as_str().unwrap().contains("says nothing"), "{v}");
    // the person sets the rules of the CRM: what a company is like, and no duplicate
    let v = post(
        &base,
        "/api/applications/CRM/rules",
        json!({"rules": [
            {"tool": "create_company", "needs": ["name", "domain"], "formats": {"domain": "domain"}, "max": {"name": 80},
             "values": {"stage": ["Found", "Pursuing", "In talks", "Pilot"]}, "never": {"stage": ["Pilot"]},
             "unless_found": {"tool": "search_companies", "arguments": {"query": "{name}"}, "field": "name", "same": "name"},
             "why": "one company for one firm"},
            {"tool": "update_company", "needs": ["id"], "never": {"stage": ["Pilot"]}, "why": "only Yara moves a firm to Pilot"},
        ]}),
    );
    assert_eq!(v["rules"].as_array().unwrap().len(), 2, "{v}");
    // a mailbox has no rows: its rule is on the call that sends
    let v = post(
        &base,
        "/api/applications/Mail/rules",
        json!({"rules": [
            {"tool": "send_mail", "agents": ["gtm"], "needs": ["to", "subject", "approved_by"], "formats": {"to": "email"}, "values": {"approved_by": ["yara"]}, "why": "a mail goes out after the yes of Yara"},
        ]}),
    );
    assert!(v["rules"].is_array(), "{v}");
    // an application of the workspace: only its builder changes its page
    let v = post(
        &base,
        "/api/applications/Playbook/rules",
        json!({"rules": [
            {"tool": "write_file", "agents": ["gtm"], "why": "one agent keeps the page"},
            {"tool": "put_record", "needs": ["value.title", "value.owner"], "max": {"value.title": 60}},
        ]}),
    );
    assert!(v["rules"].is_array(), "{v}");

    // an agent reads the rules of an application with its tools, before its first call
    let (tools, _) = code.call("app", json!({"tab": "CRM"}));
    assert!(tools.contains("The rules of \"CRM\", set by a person") && tools.contains("- create_company: it needs name, domain") && tools.contains("no duplicate: Dolton looks with search_companies first, and refuses when the thing is there (Acme is Acme Ltd)"), "{tools}");
    let (tools, _) = code.call("app", json!({"tab": "Mail"}));
    assert!(
        tools.contains("- send_mail: only gtm call it") && !tools.contains("create_company"),
        "{tools}"
    );

    // each call against a rule does not run, for each agent, and says why
    let cases: Vec<(&Mcp, &str, &str, Value, &str)> = vec![
        // the duplicate: Acme beside Acme Ltd.
        (
            &gtm,
            "CRM",
            "create_company",
            json!({"name": "Acme", "domain": "acme.example"}),
            "the thing is there already (Acme Ltd., co_17), found with search_companies",
        ),
        (
            &code,
            "CRM",
            "create_company",
            json!({"name": "ACME, Inc.", "domain": "acme-inc.example"}),
            "the thing is there already (Acme Ltd., co_17)",
        ),
        (
            &gtm,
            "CRM",
            "create_company",
            json!({"name": "The Northwind Pay Company", "domain": "northwind.example"}),
            "the thing is there already (Northwind Pay, co_22)",
        ),
        // what a company must be like
        (
            &gtm,
            "CRM",
            "create_company",
            json!({"name": "Harbor Ledger"}),
            "the call must give domain",
        ),
        (
            &gtm,
            "CRM",
            "create_company",
            json!({"name": "Harbor Ledger", "domain": "https://harbor.example/about"}),
            "domain is a domain, as northwind.example",
        ),
        (
            &gtm,
            "CRM",
            "create_company",
            json!({"name": "Harbor Ledger", "domain": "harbor.example", "stage": "Won"}),
            "stage is one of Found, Pursuing, In talks, Pilot",
        ),
        (
            &gtm,
            "CRM",
            "create_company",
            json!({"name": "H".repeat(81), "domain": "harbor.example"}),
            "name has 80 characters at most",
        ),
        (
            &code,
            "CRM",
            "update_company",
            json!({"id": "co_22", "stage": "Pilot"}),
            "no agent sets stage to Pilot. The reason: only Yara moves a firm to Pilot",
        ),
        // the mailbox
        (
            &code,
            "Mail",
            "send_mail",
            json!({"to": "dana@northwind.example", "subject": "Hello", "approved_by": "yara"}),
            "only gtm call it",
        ),
        (
            &gtm,
            "Mail",
            "send_mail",
            json!({"to": "dana@northwind.example", "subject": "Hello"}),
            "the call must give approved_by",
        ),
        (
            &gtm,
            "Mail",
            "send_mail",
            json!({"to": "Dana", "subject": "Hello", "approved_by": "yara"}),
            "to is a mail address",
        ),
        (
            &gtm,
            "Mail",
            "send_mail",
            json!({"to": "dana@northwind.example", "subject": "Hello", "approved_by": "gtm"}),
            "approved_by is one of yara",
        ),
        // the application of the workspace
        (
            &code,
            "Playbook",
            "write_file",
            json!({"part": "page", "path": "index.html", "text": "<p>mine</p>"}),
            "only gtm call it",
        ),
        (
            &gtm,
            "Playbook",
            "put_record",
            json!({"collection": "plays", "key": "p1", "value": {"title": "First call"}}),
            "the call must give value.owner",
        ),
    ];
    for (who, app, tool, args, want) in &cases {
        let (no, refused) = who.call(
            "app",
            json!({"tab": app, "tool": tool, "arguments": args, "why": "a test of the rule"}),
        );
        assert!(
            refused && no.starts_with("Nothing ran: a rule of") && no.contains(want),
            "{tool} {args}: {no}"
        );
    }
    // nothing of these reached a product: only the looks for a duplicate did
    let ran = |p: &product::Shared| -> Vec<String> {
        p.lock()
            .unwrap()
            .calls
            .iter()
            .filter(|c| c.0 == "tools/call")
            .map(|c| c.1.clone())
            .collect()
    };
    assert!(
        ran(&crm).iter().all(|t| t == "search_companies"),
        "{:?}",
        ran(&crm)
    );
    assert!(ran(&mail).is_empty(), "{:?}", ran(&mail));
    // each refusal is in the record, under its application
    let record = get(&base, "/api/record");
    let refusals: Vec<&Value> = record["entries"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|e| e["act"] == "refused")
        .collect();
    assert_eq!(refusals.len(), cases.len(), "{record}");
    assert!(
        refusals.iter().any(|e| e["system"] == "CRM"
            && e["who"] == "gtm"
            && e["words"]
                .as_str()
                .unwrap()
                .contains("create_company: Acme Ltd. is there already")),
        "{record}"
    );
    assert!(
        refusals
            .iter()
            .any(|e| e["system"] == "Mail" && e["who"] == "claude-code"),
        "{record}"
    );

    // a call that keeps the rules runs
    for (who, app, tool, args) in [
        (
            &gtm,
            "CRM",
            "create_company",
            json!({"name": "Harbor Ledger", "domain": "harbor.example", "stage": "Found"}),
        ),
        (
            &code,
            "CRM",
            "update_company",
            json!({"id": "co_22", "stage": "Pursuing"}),
        ),
        (
            &code,
            "CRM",
            "log_note",
            json!({"id": "co_22", "text": "a tool with no rule"}),
        ),
        (
            &gtm,
            "Mail",
            "send_mail",
            json!({"to": "dana@northwind.example", "subject": "Hello", "approved_by": "yara"}),
        ),
        (
            &gtm,
            "Playbook",
            "put_record",
            json!({"collection": "plays", "key": "p1", "value": {"title": "First call", "owner": "gtm"}}),
        ),
    ] {
        let (ok, refused) = who.call(
            "app",
            json!({"tab": app, "tool": tool, "arguments": args, "why": "within the rules"}),
        );
        assert!(!refused, "{tool}: {ok}");
    }
    assert!(ran(&crm).contains(&"create_company".to_string()) && ran(&mail) == ["send_mail"]);
    // when the look for a duplicate cannot be made, the call does not run: no guess
    crm.lock().unwrap().tools = Some(vec![tool("create_company", false)]);
    let (no, refused) = gtm.call("app", json!({"tab": "CRM", "tool": "create_company", "arguments": {"name": "Quay Finance", "domain": "quay.example"}, "why": "x"}));
    assert!(
        refused && no.contains("that look failed") && no.contains("Nothing was changed"),
        "{no}"
    );
    // the person takes the rules away: the call runs
    post(&base, "/api/applications/Mail/rules", json!({"rules": []}));
    let (ok, refused) = code.call(
        "app",
        json!({"tab": "Mail", "tool": "send_mail", "arguments": {"to": "x"}, "why": "no rule now"}),
    );
    assert!(!refused, "{ok}");
}
