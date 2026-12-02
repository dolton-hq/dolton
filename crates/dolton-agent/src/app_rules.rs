//! The rules of one application (30 Nov 2026): what a call of one of its tools must be
//! like, checked at Dolton's door before the call reaches the application.
//!
//! An application is not always rows and columns. What every application has is tools,
//! and a call of a tool has arguments. So a rule is on a tool of one application, and it
//! holds for each agent, of each program, whatever the application is: a connected
//! product (an issue tracker, a CRM, a mailbox) or an application of the workspace.
//!
//! A person sets the rules of an application (`set`); no agent does. A rule says, for
//! one tool (or `*`: each tool):
//!
//! - `agents`: only these agents call it;
//! - `needs`: arguments that the call must give;
//! - `values`: an argument is one of a list;
//! - `never`: values that no agent gives an argument;
//! - `formats`: an argument is a mail address, a web address or a domain;
//! - `max`: the most characters of an argument;
//! - `unless_found`: no duplicate. Before the call, Dolton asks the application itself
//!   with a tool that only reads (a search), and refuses the call when the thing is
//!   there already ("Acme" is "Acme Ltd").
//!
//!   With `own` (the argument that names the thing itself, its key or id), a call that
//!   names the thing that is there changes it: a tool that makes and changes in one call
//!   (a put) stays usable.
//! - `yes`: each call waits for the yes of a person. Dolton keeps the call, asks the
//!   person on their screen, and lets the same call (the same agent, tool and arguments)
//!   run one time after the yes. The yes is the person's own: no agent gives it.
//!
//! An argument is named by its path: `title`, or `value.name` for a field inside an
//! argument. A call against a rule does not run, the agent reads why, and the refusal is
//! a line of the record. This is beside the level of an agent in the application (off,
//! read, write), the yes for a tool that deletes, and the rules of the whole team
//! (`crate::rules`). The state is `.dolton-agent/app-rules.json`.

use crate::http::Http;
use crate::workspace::Tab;
use anyhow::{bail, Result};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::BTreeMap;

const FILE: &str = ".dolton-agent/app-rules.json";
const RULES_MOST: usize = 60;

/// No duplicate: the read that looks for the thing first.
#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq)]
pub struct Check {
    /// A tool of the same application that only reads: a search or a list.
    pub tool: String,
    /// Its input. `{name}` in a text is the argument `name` of the call that is checked.
    #[serde(default)]
    pub arguments: Value,
    /// The field of a found item that is compared. Empty: any found item is the thing.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub field: String,
    /// The argument of the call that it is compared with (its path). Empty: as `field`.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub argument: String,
    /// How two values are the same: `exact`, `name` (the name of a firm) or `address`.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub same: String,
    /// The argument of the call that names the thing itself: its key or its id. A found
    /// item with this id is the thing that the call changes, and no second one. Without
    /// it, a tool that makes and changes with one call (a put) could not change.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub own: String,
}

/// One rule of one application.
#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq)]
pub struct Rule {
    /// The tool, or `*`: each tool of the application.
    pub tool: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub agents: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub needs: Vec<String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub values: BTreeMap<String, Vec<Value>>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub never: BTreeMap<String, Vec<Value>>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub formats: BTreeMap<String, String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub max: BTreeMap<String, usize>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unless_found: Option<Check>,
    /// Each call waits for the yes of a person, kept by Dolton.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub yes: bool,
    /// Why the rule is there, for the agent that is refused.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub why: String,
}

static LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

fn load(h: &Http) -> BTreeMap<String, Vec<Rule>> {
    std::fs::read_to_string(h.dir.join(FILE))
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or_default()
}

/// The rules of one application.
pub fn of(h: &Http, tab: &str) -> Vec<Rule> {
    load(h).remove(tab).unwrap_or_default()
}

/// A person sets the rules of one application: the whole list. An empty list takes them away.
pub fn set(h: &Http, tab: &Tab, rules: &Value, by: &str) -> Result<Vec<Rule>> {
    let rules: Vec<Rule> = serde_json::from_value(rules.clone())
        .map_err(|e| anyhow::anyhow!("The rules cannot be read: {e}. Give rules as a list, each as {{\"tool\": \"create_company\", \"needs\": [\"name\"], \"unless_found\": {{\"tool\": \"search_companies\", \"arguments\": {{\"query\": \"{{name}}\"}}, \"field\": \"name\", \"same\": \"name\"}}, \"why\": \"one company for one firm\"}}."))?;
    if rules.len() > RULES_MOST {
        bail!("An application has {RULES_MOST} rules at most.");
    }
    let ws = h.load()?;
    for r in &rules {
        if r.tool.trim().is_empty() {
            bail!("A rule names its tool, or * for each tool of the application.");
        }
        for a in &r.agents {
            ws.agent(a)?;
        }
        if let Some(f) = r
            .formats
            .values()
            .find(|f| !["email", "url", "domain"].contains(&f.as_str()))
        {
            bail!(
                "The rule of {} has the format {f:?}. The formats: email, url, domain.",
                r.tool
            );
        }
        if let Some(c) = &r.unless_found {
            if c.tool.trim().is_empty() || c.tool == r.tool {
                bail!("unless_found of {} names another tool of the application, one that only reads (a search or a list).", r.tool);
            }
            if !c.same.is_empty() && !["exact", "name", "address"].contains(&c.same.as_str()) {
                bail!("unless_found of {} has same {:?}: exact, name (the name of a firm) or address.", r.tool, c.same);
            }
        }
        let rule_has = !r.agents.is_empty()
            || !r.needs.is_empty()
            || !r.values.is_empty()
            || !r.never.is_empty()
            || !r.formats.is_empty()
            || !r.max.is_empty()
            || r.unless_found.is_some()
            || r.yes;
        if !rule_has {
            bail!("The rule of {} says nothing: give agents, needs, values, never, formats, max, unless_found or yes. To close a tool for each agent, use a rule of the team (never <tool> in <application>).", r.tool);
        }
    }
    let _guard = LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let mut all = load(h);
    if rules.is_empty() {
        all.remove(&tab.id);
    } else {
        all.insert(tab.id.clone(), rules.clone());
    }
    let path = h.dir.join(FILE);
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let tmp = crate::workspace::temp_beside(&path);
    std::fs::write(&tmp, serde_json::to_string_pretty(&all)?)?;
    std::fs::rename(&tmp, &path)?;
    crate::record::note(
        &h.dir,
        by,
        "rule",
        &tab.title,
        &format!(
            "set {} for \"{}\"",
            crate::journal::count(rules.len(), "rule"),
            tab.title
        ),
        true,
        &tab.id,
    );
    Ok(rules)
}

/// The value of an argument at a path of names, as `value.name`.
fn at<'a>(args: &'a Value, path: &str) -> &'a Value {
    path.split('.').fold(args, |v, k| &v[k])
}

fn empty(v: &Value) -> bool {
    v.is_null() || v.as_str().is_some_and(|s| s.trim().is_empty())
}

fn shown(v: &Value) -> String {
    match v {
        Value::String(s) => crate::journal::cut(s, 60),
        other => crate::journal::cut(&other.to_string(), 60),
    }
}

fn same_value(a: &Value, b: &Value) -> bool {
    a == b
        || matches!((a.as_str(), b.as_str()), (Some(x), Some(y)) if x.trim().eq_ignore_ascii_case(y.trim()))
}

fn format_ok(format: &str, v: &Value) -> bool {
    let Some(t) = v.as_str().map(str::trim) else {
        return false;
    };
    let plain = !t.chars().any(char::is_whitespace);
    match format {
        "email" => {
            plain
                && t.split_once('@')
                    .is_some_and(|(a, b)| !a.is_empty() && b.contains('.') && !b.contains('@'))
        }
        "url" => plain && (t.starts_with("https://") || t.starts_with("http://")) && t.len() > 10,
        _ => plain && !t.contains("://") && !t.contains('/') && !t.contains('@') && t.contains('.'),
    }
}

/// `{name}` in each text of `v` becomes the argument `name` of the call.
fn filled(v: &Value, args: &Value) -> Value {
    match v {
        Value::String(s) => {
            let mut out = String::new();
            let mut rest = s.as_str();
            while let Some(a) = rest.find('{') {
                let Some(b) = rest[a..].find('}') else { break };
                out.push_str(&rest[..a]);
                let path = &rest[a + 1..a + b];
                match at(args, path) {
                    Value::String(t) => out.push_str(t),
                    Value::Null => {}
                    other => out.push_str(&other.to_string()),
                }
                rest = &rest[a + b + 1..];
            }
            out.push_str(rest);
            json!(out)
        }
        Value::Array(a) => Value::Array(a.iter().map(|x| filled(x, args)).collect()),
        Value::Object(o) => Value::Object(
            o.iter()
                .map(|(k, x)| (k.clone(), filled(x, args)))
                .collect(),
        ),
        other => other.clone(),
    }
}

/// The check of one call against the rules of its application: none when the call may
/// run; else the words for the agent. A refusal is kept in the record here.
pub fn check(
    h: &Http,
    tab: &Tab,
    agent: &str,
    tool: &str,
    args: &Value,
    said: &str,
) -> Option<String> {
    let rules = of(h, &tab.id);
    let mut asks_yes = false;
    for r in rules.iter().filter(|r| r.tool == tool || r.tool == "*") {
        let why = if r.why.is_empty() {
            String::new()
        } else {
            format!(" The reason: {}.", r.why.trim_end_matches('.'))
        };
        let no = |short: String, words: String| {
            crate::record::note(
                &h.dir,
                agent,
                "refused",
                &tab.title,
                &format!("refused: {tool}: {short} (a rule of the application)"),
                false,
                &tab.id,
            );
            Some(format!("Nothing ran: a rule of \"{}\" for {tool}: {words}{why} A person set the rule; if the work needs it another way, ask your person.", tab.title))
        };
        if !r.agents.is_empty() && !r.agents.iter().any(|a| a == agent) {
            return no(
                format!("{agent} is not one of its agents"),
                format!("only {} call it.", r.agents.join(", ")),
            );
        }
        if let Some(missing) = r.needs.iter().find(|p| empty(at(args, p))) {
            return no(
                format!("no {missing}"),
                format!("the call must give {missing}. Give {}.", r.needs.join(", ")),
            );
        }
        for (path, list) in &r.values {
            let v = at(args, path);
            if !empty(v) && !list.iter().any(|x| same_value(x, v)) {
                return no(
                    format!("{path} is {}", shown(v)),
                    format!(
                        "{path} is one of {}, and you give {}.",
                        list.iter().map(shown).collect::<Vec<_>>().join(", "),
                        shown(v)
                    ),
                );
            }
        }
        for (path, list) in &r.never {
            let v = at(args, path);
            if list.iter().any(|x| same_value(x, v)) {
                return no(
                    format!("{path} is {}", shown(v)),
                    format!("no agent sets {path} to {}.", shown(v)),
                );
            }
        }
        for (path, format) in &r.formats {
            let v = at(args, path);
            if !empty(v) && !format_ok(format, v) {
                return no(
                    format!("{path} is no {format}"),
                    format!(
                        "{path} is {}, and you give {}.",
                        match format.as_str() {
                            "email" => "a mail address",
                            "url" => "a web address",
                            _ => "a domain, as northwind.example",
                        },
                        shown(v)
                    ),
                );
            }
        }
        for (path, most) in &r.max {
            let n = at(args, path).as_str().map_or(0, |s| s.chars().count());
            if n > *most {
                return no(
                    format!("{path} is too long"),
                    format!("{path} has {most} characters at most, and you give {n}."),
                );
            }
        }
        if let Some(c) = &r.unless_found {
            let wanted = at(
                args,
                if c.argument.is_empty() {
                    &c.field
                } else {
                    &c.argument
                },
            );
            if c.field.is_empty() || !empty(wanted) {
                // the application itself is asked, at the level of the agent and under the
                // sign-in of its person, with a tool that only reads
                let found = match crate::http::feed_read(h, &tab.id, agent, &c.tool, &filled(&c.arguments, args)) {
                    Ok(answer) if answer["isError"] != true => items_whole(&answer, "").into_iter().map(|i| (i.0, i.3)).collect::<Vec<(String, Value)>>(),
                    Ok(_) => return no("the check for a duplicate failed".into(), format!("it runs only after a look with {} that the thing is not there yet, and {} refused that look. Nothing was changed.", c.tool, tab.title)),
                    Err(e) => return no("the check for a duplicate failed".into(), format!("it runs only after a look with {} that the thing is not there yet, and that look failed: {e:#}. Nothing was changed.", c.tool)),
                };
                let how = if c.same.is_empty() { "exact" } else { &c.same };
                // the thing that the call names itself is no second one
                let own = if c.own.is_empty() {
                    String::new()
                } else {
                    match at(args, &c.own) {
                        Value::String(s) => s.trim().to_string(),
                        Value::Null => String::new(),
                        other => other.to_string(),
                    }
                };
                let twin = found
                    .iter()
                    .filter(|(id, _)| own.is_empty() || !id.eq_ignore_ascii_case(&own))
                    .map(|(_, item)| item)
                    .find(|item| {
                        c.field.is_empty()
                            || same_key(how, &item[&c.field]) == same_key(how, wanted)
                                && !same_key(how, wanted).is_empty()
                    });
                if let Some(item) = twin {
                    let id = ["id", "key", "identifier", "uuid", "url"]
                        .iter()
                        .find_map(|k| {
                            item[*k]
                                .as_str()
                                .map(str::to_string)
                                .or_else(|| item[*k].as_u64().map(|n| n.to_string()))
                        });
                    return no(
                        format!("{} is there already", shown(if c.field.is_empty() { wanted } else { &item[&c.field] })),
                        format!(
                            "the thing is there already ({}{}), found with {}. Change that one, and make no second one. If it is another thing with a like name, ask your person.",
                            shown(if c.field.is_empty() { item } else { &item[&c.field] }),
                            id.map(|i| format!(", {i}")).unwrap_or_default(),
                            c.tool
                        ),
                    );
                }
            }
        }
        asks_yes |= r.yes;
    }
    // the last check: a call that is right in each other way waits for the person
    if asks_yes {
        return held(h, tab, agent, tool, args, said);
    }
    None
}

/// True when a rule of the application makes this tool wait for the yes of a person.
pub fn waits_for_yes(h: &Http, tab: &str, tool: &str) -> bool {
    of(h, tab)
        .iter()
        .any(|r| r.yes && (r.tool == tool || r.tool == "*"))
}

const YES_FILE: &str = ".dolton-agent/app-yes.json";
/// The calls of one agent in one application that wait for a person at one time.
pub const WAITING_MOST: usize = 5;

/// A call that waits for the yes of a person, or that got it.
#[derive(Clone, Debug, Default, Deserialize, Serialize)]
pub struct Held {
    pub id: String,
    pub tab: String,
    pub title: String,
    pub agent: String,
    pub tool: String,
    pub arguments: Value,
    /// What the agent said the call is for.
    #[serde(default)]
    pub said: String,
    pub at: i64,
    /// `waits`, `yes`, `no` or `ran`.
    pub state: String,
    /// The person that said yes or no, and their words.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub by: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub why: String,
}

#[derive(Default, Deserialize, Serialize)]
struct Yes {
    #[serde(default)]
    next: u64,
    #[serde(default)]
    calls: Vec<Held>,
}

fn yes_load(h: &Http) -> Yes {
    std::fs::read_to_string(h.dir.join(YES_FILE))
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or_default()
}

fn yes_save(h: &Http, y: &mut Yes) {
    // the calls that are over do not stay for good
    let over = y
        .calls
        .iter()
        .filter(|c| c.state != "waits" && c.state != "yes")
        .count();
    if over > 200 {
        let mut drop = over - 200;
        y.calls.retain(|c| {
            let goes = drop > 0 && c.state != "waits" && c.state != "yes";
            if goes {
                drop -= 1;
            }
            !goes
        });
    }
    let path = h.dir.join(YES_FILE);
    let tmp = crate::workspace::temp_beside(&path);
    if std::fs::write(&tmp, serde_json::to_string(y).unwrap_or_default()).is_ok() {
        let _ = std::fs::rename(&tmp, &path);
    }
}

/// The calls that wait for a person, for the person's screen.
pub fn waiting(h: &Http) -> Vec<Held> {
    yes_load(h)
        .calls
        .into_iter()
        .filter(|c| c.state == "waits")
        .collect()
}

/// A call under a rule `yes`: it runs when a person said yes to this same call, one
/// time. Else it is kept, the person is asked, and the agent reads that it waits.
fn held(h: &Http, tab: &Tab, agent: &str, tool: &str, args: &Value, said: &str) -> Option<String> {
    let _guard = LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let mut y = yes_load(h);
    let same =
        |c: &Held| c.tab == tab.id && c.agent == agent && c.tool == tool && c.arguments == *args;
    if let Some(c) = y.calls.iter_mut().find(|c| same(c) && c.state == "yes") {
        c.state = "ran".into();
        let (id, by) = (c.id.clone(), c.by.clone());
        yes_save(h, &mut y);
        crate::record::note(
            &h.dir,
            agent,
            "call",
            &tab.title,
            &format!("{tool} runs on the yes of {by} ({id})"),
            true,
            &tab.id,
        );
        return None;
    }
    if let Some(c) = y.calls.iter().find(|c| same(c) && c.state == "waits") {
        return Some(format!("Nothing ran: this call of {tool} in \"{}\" waits for the yes of a person ({}). Your person says yes or no on the page of the application in Dolton, and Dolton tells you the answer. Do other work now; do not make the call again before the answer.", tab.title, c.id));
    }
    if let Some(c) = y.calls.iter().rev().find(|c| same(c) && c.state == "no") {
        return Some(format!("Nothing ran: {} said no to this call of {tool} in \"{}\" ({}){}. Do not make it again.", c.by, tab.title, c.id, if c.why.is_empty() { String::new() } else { format!(": {}", c.why) }));
    }
    if y.calls
        .iter()
        .filter(|c| c.tab == tab.id && c.agent == agent && c.state == "waits")
        .count()
        >= WAITING_MOST
    {
        return Some(format!("Nothing ran: {WAITING_MOST} calls of yours in \"{}\" wait for a person already. Wait for those answers first.", tab.title));
    }
    y.next += 1;
    let id = format!("y{}", y.next);
    y.calls.push(Held {
        id: id.clone(),
        tab: tab.id.clone(),
        title: tab.title.clone(),
        agent: agent.into(),
        tool: tool.into(),
        arguments: args.clone(),
        said: crate::journal::cut(said, 300),
        at: crate::journal::now_ms(),
        state: "waits".into(),
        by: String::new(),
        why: String::new(),
    });
    yes_save(h, &mut y);
    crate::record::note(
        &h.dir,
        agent,
        "held",
        &tab.title,
        &format!("{tool} waits for the yes of a person ({id}): a rule of the application"),
        false,
        &tab.id,
    );
    let words = format!("{agent} wants to call {tool} in \"{}\" with {}{}. A rule of the application makes this call wait for your yes ({id}): the page of the application, under Applications.", tab.title, crate::journal::cut(&args.to_string(), 300), if said.is_empty() { String::new() } else { format!(", for: {}", crate::journal::cut(said, 200)) });
    crate::talk::tell_person(h, agent, &words);
    // No part of the page waits for the person: the agent that made the call tells its own
    // person, in its own program. The yes itself stays a click of the person on the page of
    // the application: no agent gives it.
    let at = crate::hosted::get()
        .map(|g| {
            format!(
                " ({}/home#applications/{})",
                g.url.trim_end_matches('/'),
                tab.id
            )
        })
        .unwrap_or_default();
    Some(format!("Nothing ran yet: a rule of \"{}\" makes each call of {tool} wait for the yes of a person. Dolton kept the call ({id}). Tell your person now, in your own words: what you want to do and why, and that the call waits for their yes on the page of \"{}\" under Applications in Dolton{at}. Only your person says yes, on that page: you cannot. You get a message with the answer. After a yes, make the same call again (the same arguments): it runs one time. Do other work now.", tab.title, tab.title))
}

/// A person says yes or no to a call that waits. The agent is told.
/// The agent of a call that waits, or None when no call has that id.
pub fn agent_of_call(h: &Http, id: &str) -> Option<String> {
    let _guard = LOCK.lock().unwrap_or_else(|e| e.into_inner());
    yes_load(h)
        .calls
        .iter()
        .find(|c| c.id == id)
        .map(|c| c.agent.clone())
}

pub fn decide(h: &Http, id: &str, yes: bool, by: &str, why: &str) -> Result<Held> {
    let done = {
        let _guard = LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let mut y = yes_load(h);
        let Some(c) = y.calls.iter_mut().find(|c| c.id == id) else {
            bail!("No call {id:?} waits.");
        };
        if c.state != "waits" {
            bail!("The call {id} does not wait any more: it is {}.", c.state);
        }
        c.state = if yes { "yes" } else { "no" }.into();
        c.by = by.into();
        c.why = crate::journal::cut(why, 300);
        let done = c.clone();
        yes_save(h, &mut y);
        done
    };
    crate::record::note(
        &h.dir,
        by,
        "yes",
        &done.title,
        &format!(
            "said {} to {} of {} ({id}){}",
            if yes { "yes" } else { "no" },
            done.tool,
            done.agent,
            if why.is_empty() {
                String::new()
            } else {
                format!(": {why}")
            }
        ),
        true,
        &done.tab,
    );
    let text = if yes {
        format!("{by} said yes to your call of {} in \"{}\" ({id}). Make the same call again now, with the same arguments: it runs one time.", done.tool, done.title)
    } else {
        format!(
            "{by} said no to your call of {} in \"{}\" ({id}){}. Do not make it again.",
            done.tool,
            done.title,
            if why.is_empty() {
                String::new()
            } else {
                format!(": {why}")
            }
        )
    };
    let _ = h
        .inbox
        .asks
        .open("Dolton", &text, &done.agent, &json!({"text": text}));
    h.inbox.refresh();
    Ok(done)
}

/// The rules in words, for the list of the tools of the application: an agent reads them
/// before it calls.
pub fn words(h: &Http, tab: &Tab) -> Option<String> {
    let rules = of(h, &tab.id);
    if rules.is_empty() {
        return None;
    }
    let mut out = format!("The rules of \"{}\", set by a person. Dolton checks each call, and a call against a rule does not run:\n", tab.title);
    for r in &rules {
        let mut parts: Vec<String> = Vec::new();
        if !r.agents.is_empty() {
            parts.push(format!("only {} call it", r.agents.join(", ")));
        }
        if !r.needs.is_empty() {
            parts.push(format!("it needs {}", r.needs.join(", ")));
        }
        for (p, l) in &r.values {
            parts.push(format!(
                "{p} is one of {}",
                l.iter().map(shown).collect::<Vec<_>>().join(", ")
            ));
        }
        for (p, l) in &r.never {
            parts.push(format!(
                "{p} is never {}",
                l.iter().map(shown).collect::<Vec<_>>().join(" or ")
            ));
        }
        for (p, f) in &r.formats {
            parts.push(format!(
                "{p} is {}",
                match f.as_str() {
                    "email" => "a mail address",
                    "url" => "a web address",
                    _ => "a domain",
                }
            ));
        }
        for (p, m) in &r.max {
            parts.push(format!("{p} has {m} characters at most"));
        }
        if let Some(c) = &r.unless_found {
            parts.push(format!(
                "no duplicate: Dolton looks with {} first, and refuses when the thing is there{}{}",
                c.tool,
                if c.same == "name" {
                    " (Acme is Acme Ltd)"
                } else {
                    ""
                },
                if c.own.is_empty() {
                    String::new()
                } else {
                    format!(
                        "; a call with the {} of the thing that is there changes that one",
                        c.own
                    )
                }
            ));
        }
        if r.yes {
            parts.push("each call waits for the yes of a person: Dolton asks the person, you do not; after the yes you make the same call again".into());
        }
        out.push_str(&format!(
            "- {}: {}{}\n",
            if r.tool == "*" { "each tool" } else { &r.tool },
            parts.join("; "),
            if r.why.is_empty() {
                String::new()
            } else {
                format!(". Why: {}", r.why)
            }
        ));
    }
    Some(out)
}

const LEGAL_FORMS: [&str; 30] = [
    "ltd",
    "limited",
    "inc",
    "incorporated",
    "llc",
    "llp",
    "lp",
    "plc",
    "gmbh",
    "ag",
    "sa",
    "sas",
    "sarl",
    "bv",
    "nv",
    "oy",
    "ab",
    "as",
    "srl",
    "spa",
    "co",
    "corp",
    "corporation",
    "company",
    "pty",
    "kk",
    "ug",
    "se",
    "kg",
    "holdings",
];

/// The key by which two values of a unique field are the same value.
fn same_key(how: &str, value: &Value) -> String {
    let text = match value {
        Value::String(s) => s.clone(),
        Value::Null => return String::new(),
        other => other.to_string(),
    };
    let low = text.trim().to_lowercase();
    match how {
        // the name of a person: the last name and the first letter ("D. Okafor" may be
        // "Dana Okafor"). For the command duplicates only: it is a hint, never a refusal.
        "initial" => {
            let words: Vec<&str> = low
                .split(|c: char| !c.is_alphanumeric())
                .filter(|w| !w.is_empty())
                .collect();
            match (words.first(), words.last()) {
                (Some(a), Some(b)) if words.len() > 1 => {
                    format!("{b} {}", a.chars().next().unwrap_or(' '))
                }
                _ => String::new(),
            }
        }
        "name" => {
            // letters and digits only, each run of other characters one space
            let mut plain = String::new();
            for c in low.chars() {
                if c.is_alphanumeric() {
                    plain.push(c);
                } else if c == '&' {
                    plain.push_str(" and ");
                } else if c != '.' && c != '\'' && !plain.ends_with(' ') {
                    plain.push(' ');
                }
            }
            let mut words: Vec<&str> = plain.split_whitespace().collect();
            if words.len() > 1 && words[0] == "the" {
                words.remove(0);
            }
            while words.len() > 1
                && (LEGAL_FORMS.contains(words.last().unwrap()) || *words.last().unwrap() == "and")
            {
                words.pop();
            }
            words.join(" ")
        }
        "address" => {
            // a mail address out of "Dana <dana@northwind.example>", or the host of a web address
            let inner = match (low.rfind('<'), low.rfind('>')) {
                (Some(a), Some(b)) if a < b => low[a + 1..b].trim().to_string(),
                _ => low,
            };
            if inner.contains('@') {
                return inner;
            }
            let host = inner
                .trim_start_matches("https://")
                .trim_start_matches("http://")
                .trim_start_matches("www.");
            host.split(['/', '?', '#'])
                .next()
                .unwrap_or("")
                .trim_end_matches('.')
                .to_string()
        }
        _ => low.split_whitespace().collect::<Vec<_>>().join(" "),
    }
}

/// The items in the answer of a tool: each with its id, the hash of its content, its
/// words for a person and its whole value. An answer that is JSON gives the items of its
/// list (or the records of its map); another answer gives its lines.
fn items_whole(answer: &Value, key: &str) -> Vec<(String, String, String, Value)> {
    let text: String = answer["content"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|p| p["text"].as_str())
        .collect::<Vec<_>>()
        .join("\n");
    let hash = |v: &str| blake3::hash(v.as_bytes()).to_hex()[..16].to_string();
    let item = |id: Option<String>, v: &Value| {
        let whole = v.to_string();
        let id = id
            .or_else(|| {
                [key, "id", "key", "uuid", "url", "name"]
                    .iter()
                    .filter(|k| !k.is_empty())
                    .find_map(|k| match &v[*k] {
                        Value::String(s) if !s.is_empty() => Some(s.clone()),
                        Value::Number(n) => Some(n.to_string()),
                        _ => None,
                    })
            })
            .unwrap_or_else(|| hash(&whole));
        let words = ["title", "subject", "name", "summary", "text"]
            .iter()
            .find_map(|k| v[*k].as_str().filter(|s| !s.is_empty()))
            .map_or_else(|| whole.clone(), str::to_string);
        (id, hash(&whole), words, v.clone())
    };
    let parsed = serde_json::from_str::<Value>(text.trim()).ok().or_else(|| {
        (!answer["structuredContent"].is_null()).then(|| answer["structuredContent"].clone())
    });
    match parsed {
        Some(Value::Array(list)) => list.iter().map(|v| item(None, v)).collect(),
        Some(Value::Object(map)) => {
            // a list inside an object ({"issues": [...]}), else the records of a map
            if let Some(list) = map.values().find_map(Value::as_array) {
                list.iter().map(|v| item(None, v)).collect()
            } else {
                map.iter().map(|(k, v)| item(Some(k.clone()), v)).collect()
            }
        }
        _ => text
            .lines()
            .map(str::trim)
            .filter(|l| !l.is_empty())
            .map(|l| (hash(l), hash(l), l.to_string(), json!({"text": l})))
            .collect(),
    }
}
