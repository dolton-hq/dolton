//! Another device of a person, for a hosted team: the person's Dolton app gets a link
//! through the public port with the person's pass, and a browser with no pass of the
//! door changes the code of the link for a pass of one application. The hosted team is a
//! setting of the whole process, so this test has a test binary of its own.

use dolton_agent::http::{self, Http};
use dolton_agent::{hosted, pass};
use serde_json::{json, Value};

/// The answer to a request: its status, two of its headers and its body.
struct Got {
    status: u16,
    location: Option<String>,
    cookie: Option<String>,
    body: Value,
}

fn call(req: ureq::Request, body: Option<Value>) -> Got {
    let resp = match body {
        Some(Value::String(text)) => req.send_string(&text),
        Some(b) => req.send_json(b),
        None => req.call(),
    };
    let r = match resp {
        Ok(r) | Err(ureq::Error::Status(_, r)) => r,
        Err(e) => panic!("{e}"),
    };
    let header = |name: &str| r.header(name).map(str::to_string);
    let (status, location, cookie) = (r.status(), header("location"), header("set-cookie"));
    let text = r.into_string().unwrap_or_default();
    Got {
        status,
        location,
        cookie,
        body: serde_json::from_str(&text).unwrap_or(Value::String(text)),
    }
}

#[test]
fn a_teammate_of_a_hosted_team_opens_an_application_on_a_phone_as_themself() {
    hosted::set(hosted::Hosted {
        team: "acme".into(),
        url: "https://acme.dolton.test".into(),
        work: None,
    });
    let tmp = tempfile::tempdir().unwrap();
    std::fs::write(
        tmp.path().join("workspace.json"),
        json!({"name": "Acme", "person": "yara", "agents": [{"name": "builder", "role": ""}], "tabs": []}).to_string(),
    )
    .unwrap();
    let keys = tempfile::tempdir().unwrap();
    let door = pass::keygen(keys.path()).unwrap();
    let key = keys.path().join("door.pk8");
    let gate = pass::Gate::new(&door, "acme").unwrap();
    let h = Http::new(tmp.path());
    let open = http::serve_public("127.0.0.1:0", h.clone(), gate).unwrap();
    let a = ureq::AgentBuilder::new().redirects(0).build();
    let mk = |kind: &str, name: &str| pass::make(&key, "acme", kind, name, "", "", 2).unwrap();
    let (pat, builder) = (mk("person", "pat"), mk("agent", "builder"));

    let made = call(
        a.post(&format!("{open}/api/applications"))
            .set(pass::HEADER, &pat),
        Some(json!({"make": "Board"})),
    );
    let id = made.body["id"].as_str().unwrap().to_string();
    let devices = format!("{open}/api/applications/{id}/devices");
    // only a person of the team gets a link: no pass and the pass of an agent get none
    assert_eq!(
        call(a.post(&devices), Some(json!({"link": true}))).body["code"],
        "no_pass"
    );
    assert_eq!(
        call(
            a.post(&devices).set(pass::HEADER, &builder),
            Some(json!({"link": true}))
        )
        .status,
        403
    );
    let got = call(
        a.post(&devices).set(pass::HEADER, &pat),
        Some(json!({"link": true})),
    );
    assert_eq!(
        (got.status, got.body["here"].clone()),
        (200, json!(false)),
        "{}",
        got.body
    );
    let link = got.body["link"].as_str().unwrap().to_string();
    let (path, code) = link.split_once('#').unwrap();
    assert_eq!(path, format!("/apps/acme/{id}/device"));

    // the phone has no pass of the door: the code gives it a pass that a browser sends
    // over https only
    let entry = format!("{open}{path}");
    let got = call(
        a.post(&entry).set("x-dolton-device", "1").set(
            "User-Agent",
            "Mozilla/5.0 (Linux; Android 15) Chrome/130.0 Mobile Safari/537.36",
        ),
        Some(json!(code)),
    );
    assert_eq!(got.status, 204);
    let cookie = got.cookie.unwrap();
    assert!(
        cookie.contains("; Secure") && cookie.contains(&format!("Path=/apps/acme/{id}/device;")),
        "the cookie is for https and for this application"
    );
    let pass_of_phone = cookie.split(';').next().unwrap().to_string();
    let got = call(a.get(&entry).set("Cookie", &pass_of_phone), None);
    assert_eq!(got.status, 303);
    let page = format!("{open}{}", got.location.unwrap());

    // the phone is the teammate who made the link, not the owner of the team
    let me = call(a.get(&format!("{page}api/team/me")), None);
    assert_eq!(me.body["id"], "pat");
    call(
        a.put(&format!("{page}api/records/items/i1")),
        Some(json!({"text": "from the phone"})),
    );
    assert_eq!(
        dolton_agent::inapp::records(&h, &id, "items").unwrap()["i1"]["_by"],
        "pat"
    );

    // the pass opens no page of the team: the routes of the team's service ask for a pass
    // of the door
    for path in [
        "/api/workspace",
        "/api/applications",
        "/api/talk/conversations",
    ] {
        let no = call(
            a.get(&format!("{open}{path}"))
                .set("Cookie", &pass_of_phone),
            None,
        );
        assert_eq!(no.body["code"], "no_pass", "{path}");
    }
    assert_eq!(
        call(a.get(&devices).set("Cookie", &pass_of_phone), None).body["code"],
        "no_pass"
    );

    // each person sees and ends their own browsers only
    let list =
        |who: &str| call(a.get(&devices).set(pass::HEADER, who), None).body["devices"].clone();
    let yara = mk("person", "yara");
    assert_eq!(list(&yara), json!([]));
    let mine = list(&pat);
    assert_eq!(mine[0]["name"], "Android, Chrome");
    call(
        a.post(&devices).set(pass::HEADER, &yara),
        Some(json!({"end": mine[0]["id"]})),
    );
    assert_eq!(
        call(a.get(&entry).set("Cookie", &pass_of_phone), None).status,
        303
    );
    call(
        a.post(&devices).set(pass::HEADER, &pat),
        Some(json!({"end": mine[0]["id"]})),
    );
    assert_eq!(
        call(a.get(&entry).set("Cookie", &pass_of_phone), None).status,
        200
    );
    assert_eq!(call(a.get(&page), None).status, 404);

    // a person who left the team is no person of a browser
    let again = call(
        a.post(&devices).set(pass::HEADER, &pat),
        Some(json!({"link": true})),
    );
    let code = again.body["link"]
        .as_str()
        .unwrap()
        .split_once('#')
        .unwrap()
        .1
        .to_string();
    let mut ws: Value =
        serde_json::from_slice(&std::fs::read(tmp.path().join("workspace.json")).unwrap()).unwrap();
    ws["people"] = json!([]);
    std::fs::write(tmp.path().join("workspace.json"), ws.to_string()).unwrap();
    assert_eq!(
        call(
            a.post(&entry).set("x-dolton-device", "1"),
            Some(json!(code))
        )
        .status,
        403
    );
}
