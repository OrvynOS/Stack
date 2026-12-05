//! Every agent has the whole stack, and what its owner chose always wins:
//! - without a saved choice, what only looks things up is on and what can act is off;
//! - a new agent starts with everything that acts only in Copilot, and its limits are saved;
//! - email replies, paid jobs and running a node always wait for the owner;
//! - older apps still get exactly what their owner picked;
//! - settings this stack can't read turn a capability that acts off, never back to default limits;
//! - turning one off keeps its settings and budget, and stops it counting towards income shares.
mod support;

use std::collections::HashSet;
use std::sync::Arc;

use orvyn_core::capabilities::{self as caps, Choice, Installed, Start};
use orvyn_core::db::Agent;
use serde_json::{json, Value};
use sqlx::PgPool;

/// What works without Copilot. A new one needs adding here on purpose.
const ASKS: [&str; 4] = ["orvyn-rng", "mail", "hire", "bnb-commerce"];
/// What can act in Copilot: trades, pays, hires, posts or publishes. Same here.
const ACTS: [&str; 12] = ["trader", "automation", "venus", "aster", "binance", "binance-wallet", "orvynpay", "hire-agents", "market", "game-studio", "social", "gossip"];

async fn setup() -> &'static PgPool {
    support::test_env(&[]);
    orvyn_stack::install();
    support::shared_db().await
}

async fn agent(db: &PgPool, id: &str) -> Agent {
    sqlx::query("insert into agents (id, handle, name, symbol, owner_account_id, ai_provider, ai_model, ai_key_encrypted, ai_key_hint, evm_address, evm_wallet, status) values ($1, $1, $1, 'X', '0x1', 'x', 'x', 'x', 'x', '0x00000000000000000000000000000000000000a1', '{}', 'live')")
        .bind(id)
        .execute(db)
        .await
        .unwrap();
    sqlx::query_as("select * from agents where id = $1").bind(id).fetch_one(db).await.unwrap()
}

fn ids(list: &[Installed]) -> HashSet<String> {
    list.iter().map(|p| p.plugin.meta().id.clone()).collect()
}

async fn on(id: &str) -> HashSet<String> {
    ids(&caps::agent_capabilities(id, false).await.unwrap())
}

async fn saved(db: &PgPool, id: &str, cap: &str) -> Option<(Value, Value, bool)> {
    sqlx::query_as("select config, state, enabled from agent_plugins where agent_id = $1 and plugin_id = $2").bind(id).bind(cap).fetch_optional(db).await.unwrap()
}

fn choice(id: &str, config: Value, on: Option<bool>) -> Choice {
    Choice { id: id.into(), config, on }
}

#[test]
fn what_can_act_is_what_this_test_says() {
    support::test_env(&[]);
    orvyn_stack::install();
    let of = |s: Start| caps::all_capabilities().iter().filter(|p| p.start() == s).map(|p| p.meta().id.clone()).collect::<HashSet<_>>();
    assert_eq!(of(Start::Asks), ASKS.iter().map(|s| s.to_string()).collect::<HashSet<_>>());
    assert_eq!(of(Start::Acts), ACTS.iter().map(|s| s.to_string()).collect::<HashSet<_>>());
}

/// Nothing that starts on may carry an action tool, take income or run anything but a read-only job.
#[tokio::test]
async fn what_starts_on_cannot_act() {
    let db = setup().await;
    let a = Arc::new(agent(db, "reader").await);
    let all = Arc::new(caps::agent_capabilities("reader", true).await.unwrap());
    for p in all.iter().filter(|p| p.plugin.start() == Start::On) {
        let id = &p.plugin.meta().id;
        assert!(!p.plugin.has_actions() && p.plugin.action_tools(&caps::context_for(&a, p, &all)).is_empty(), "{id} has actions");
        assert_eq!(p.plugin.fee_share(&p.config), None, "{id} takes income");
        // Track Record grades the agent's own earlier calls: it reads prices and writes the result.
        assert!(p.plugin.jobs().is_empty() || id == "track-record", "{id} runs on its own");
    }
}

#[tokio::test]
async fn an_existing_agent_gains_nothing_that_acts() {
    let db = setup().await;
    let a = Arc::new(agent(db, "old").await);
    // It had Trader with its own limits and a budget, Aster switched off, and no more.
    sqlx::query("insert into agent_plugins (agent_id, plugin_id, config, state, enabled) values ('old', 'trader', '{\"maxTradeBnb\": 0.01}', '{\"pendingWei\": \"123\"}', true), ('old', 'aster', '{}', '{\"pendingWei\": \"456\"}', false), ('old', 'goplus', '{}', '{}', false), ('old', 'ext:gone', '{}', '{}', true)")
        .execute(db)
        .await
        .unwrap();
    let now = on("old").await;
    let acting: HashSet<&String> = now.iter().filter(|id| ASKS.contains(&id.as_str()) || ACTS.contains(&id.as_str())).collect();
    assert_eq!(acting.iter().map(|s| s.as_str()).collect::<Vec<_>>(), ["trader"], "only what its owner had on");
    assert!(now.contains("market-pulse") && now.contains("craft-threejs") && now.contains("track-record"), "and everything that looks things up");
    assert!(!now.contains("goplus"), "except what its owner turned off");
    assert!(!now.contains("ext:gone"), "third-party plugins are gone");
    let list = caps::agent_capabilities("old", true).await.unwrap();
    let trader = list.iter().find(|p| p.plugin.meta().id == "trader").unwrap();
    assert_eq!((trader.config["maxTradeBnb"].clone(), trader.state["pendingWei"].clone()), (json!(0.01), json!("123")));
    // Reading never writes.
    let rows: i64 = sqlx::query_scalar("select count(*) from agent_plugins where agent_id = 'old'").fetch_one(db).await.unwrap();
    assert_eq!(rows, 4);

    // No action tool but Trader's reaches its model.
    let arc = Arc::new(caps::agent_capabilities("old", false).await.unwrap());
    let tools: HashSet<String> = caps::compose_tools(&a, &arc, "autopilot").unwrap().into_iter().map(|t| t.name).collect();
    for p in list.iter().filter(|p| !p.enabled) {
        for t in p.plugin.action_tools(&caps::context_for(&a, p, &arc)) {
            assert!(!tools.contains(&t.name), "{} from {}", t.name, p.plugin.meta().id);
        }
    }

    // One click turns on the rest of what acts only in Copilot, keeping what was saved.
    assert_eq!(caps::turn_on_all(&a).await.unwrap(), vec![]);
    let now = on("old").await;
    assert!(ACTS.iter().all(|c| now.contains(*c)) && ASKS.iter().all(|c| !now.contains(*c)), "{now:?}");
    let t = saved(db, "old", "trader").await.unwrap();
    assert_eq!((t.0, t.1), (json!({ "maxTradeBnb": 0.01 }), json!({ "pendingWei": "123" })), "Trader wasn't touched");
    assert_eq!(saved(db, "old", "aster").await.unwrap().1, json!({ "pendingWei": "456" }), "Aster kept its budget");
}

#[tokio::test]
async fn a_new_agent_starts_with_everything_that_acts_in_copilot() {
    let db = setup().await;
    agent(db, "new").await;
    let start = caps::starting_capabilities(&[], None).unwrap();
    assert_eq!(ids(&start), ACTS.iter().map(|s| s.to_string()).collect::<HashSet<_>>(), "only what acts is saved");
    caps::save_starting("new", &start).await.unwrap();
    let now = on("new").await;
    assert!(ACTS.iter().all(|c| now.contains(*c)) && ASKS.iter().all(|c| !now.contains(*c)));
    assert_eq!(now.len(), caps::all_capabilities().len() - ASKS.len());
    // Its limits are saved whole, so a stack release that changes a default can't change them.
    for p in &start {
        let s = saved(db, "new", &p.plugin.meta().id).await.unwrap();
        assert_eq!(s.0, Value::Object(caps::defaults_for(&p.plugin.settings())), "{}", p.plugin.meta().id);
    }

    // With changes: one off, one with tighter limits, and one that has to be asked for.
    let list = caps::starting_capabilities(&[choice("aster", Value::Null, Some(false)), choice("trader", json!({ "maxTradeBnb": 0.02 }), None), choice("mail", json!({ "autoReply": false }), None)], None).unwrap();
    let get = |id: &str| list.iter().find(|p| p.plugin.meta().id == id).unwrap();
    assert!(!get("aster").enabled && get("trader").enabled && get("mail").enabled);
    assert_eq!((get("trader").config["maxTradeBnb"].clone(), get("mail").config["autoReply"].clone()), (json!(0.02), json!(false)));
    // A capability another needs can't be left out without it.
    let e = caps::starting_capabilities(&[choice("trader", Value::Null, Some(false))], None).err().unwrap();
    assert!(e.message.contains("Trader"), "{}", e.message);
    assert!(caps::starting_capabilities(&[choice("nope", Value::Null, None)], None).is_err());
    assert!(caps::starting_capabilities(&[choice("mail", Value::Null, None), choice("mail", Value::Null, None)], None).is_err());
}

#[tokio::test]
async fn an_older_app_gets_what_its_owner_picked() {
    let db = setup().await;
    agent(db, "older").await;
    for (picked, want) in [(vec![], HashSet::new()), (vec![choice("trader", json!({ "maxTradeBnb": 0.03 }), None), choice("market-pulse", Value::Null, None)], HashSet::from(["trader"]))] {
        let start = caps::starting_capabilities(&[], Some(&picked)).unwrap();
        let acting: HashSet<&str> = start.iter().filter(|p| p.enabled && p.plugin.start() != Start::On).map(|p| ACTS.iter().chain(&ASKS).find(|c| **c == p.plugin.meta().id).copied().unwrap()).collect();
        assert_eq!(acting, want);
        sqlx::query("delete from agent_plugins").execute(db).await.unwrap();
        caps::save_starting("older", &start).await.unwrap();
        let now = on("older").await;
        assert_eq!(now.iter().filter(|c| ACTS.contains(&c.as_str()) || ASKS.contains(&c.as_str())).count(), want.len());
        assert!(now.contains("goplus"));
    }
}

#[tokio::test]
async fn unreadable_settings_never_become_the_defaults() {
    let db = setup().await;
    let a = agent(db, "odd").await;
    // Saved by a newer stack (or an old one): this stack can't read them.
    sqlx::query("insert into agent_plugins (agent_id, plugin_id, config, state) values ('odd', 'trader', '{\"maxTradeBnb\": \"lots\", \"feeSharePct\": 10}', '{\"pendingWei\": \"7\"}'), ('odd', 'hire-agents', '{\"maxJobUsd\": \"x\"}', '{}')").execute(db).await.unwrap();
    assert!(!on("odd").await.contains("trader"), "off, not on with default limits");
    assert!(orvyn_core::agent_hiring::limits_of("odd").await.unwrap().is_none(), "and no default limits to approve a hire with");
    let e = caps::update_capability(&a, "trader", None, Some(true)).await.unwrap_err();
    assert!(e.message.contains("need checking"), "{}", e.message);
    // Other changes to the same settings don't hide the one that's wrong.
    assert!(caps::update_capability(&a, "trader", Some(&json!({ "maxTradesPerDay": 1 })), None).await.is_err());
    // Nor does turning it off need them to be right.
    caps::update_capability(&a, "trader", None, Some(false)).await.unwrap();
    let s = saved(db, "odd", "trader").await.unwrap();
    assert_eq!((s.0["maxTradeBnb"].clone(), s.1, s.2), (json!("lots"), json!({ "pendingWei": "7" }), false), "nothing lost");
    caps::turn_on(&a, "trader", &json!({ "maxTradeBnb": 0.01 })).await.unwrap();
    assert!(on("odd").await.contains("trader"));
}

#[tokio::test]
async fn turning_off_keeps_everything_and_frees_its_share() {
    let db = setup().await;
    let a = agent(db, "swap").await;
    let share = |id: &str| {
        let p = caps::get_capability(id).unwrap();
        let key = p.settings().iter().map(|f| f.key()).find(|k| {
            let mut c = caps::defaults_for(&p.settings());
            c.insert(k.to_string(), json!(33));
            p.fee_share(&c) == Some(33.0)
        });
        key.unwrap_or_else(|| panic!("{id} has no share setting"))
    };
    let (trader, aster) = (share("trader"), share("aster"));
    caps::turn_on(&a, "trader", &json!({ trader: 60 })).await.unwrap();
    let e = caps::turn_on(&a, "aster", &json!({ aster: 50 })).await.unwrap_err();
    assert!(e.message.contains("110%"), "{}", e.message);
    assert_eq!(saved(db, "swap", "aster").await, None, "a refused change saves nothing");
    // "Turn on everything" reports what doesn't fit and leaves the shares alone.
    caps::turn_on(&a, "trader", &json!({ trader: 100 })).await.unwrap();
    let failed = caps::turn_on_all(&a).await.unwrap();
    assert_eq!(failed.len(), 1);
    assert!(failed[0].1.contains("100%"), "{failed:?}");
    assert_eq!(saved(db, "swap", "trader").await.unwrap().0[trader], json!(100));

    sqlx::query("update agent_plugins set state = '{\"pendingWei\": \"99\", \"rules\": [1]}' where plugin_id = 'trader'").execute(db).await.unwrap();
    sqlx::query("insert into jobs (agent_id, task, next_run_at) values ('swap', 'plugin:automation:run', now() + interval '1 hour')").execute(db).await.unwrap();
    for c in ["automation", "trader"] {
        caps::update_capability(&a, c, None, Some(false)).await.unwrap();
    }
    let t = saved(db, "swap", "trader").await.unwrap();
    assert_eq!((t.0[trader].clone(), t.1["pendingWei"].clone(), t.1["rules"].clone(), t.2), (json!(100), json!("99"), json!([1]), false));
    caps::turn_on(&a, "aster", &json!({ aster: 100 })).await.expect("Trader is off: its share doesn't count");
    // It's checked again when it comes back.
    assert!(caps::update_capability(&a, "trader", None, Some(true)).await.unwrap_err().message.contains("200%"));
    caps::update_capability(&a, "aster", Some(&json!({ aster: 0 })), None).await.unwrap();
    assert!(caps::update_capability(&a, "automation", None, Some(true)).await.unwrap_err().message.contains("turn Trader on first"));
    caps::update_capability(&a, "trader", None, Some(true)).await.unwrap();
    caps::update_capability(&a, "automation", None, Some(true)).await.unwrap();
    assert_eq!(saved(db, "swap", "trader").await.unwrap().1["pendingWei"], json!("99"), "its budget was kept");
    let due: bool = sqlx::query_scalar("select next_run_at <= now() from jobs where task = 'plugin:automation:run'").fetch_one(db).await.unwrap();
    assert!(due, "its job doesn't wait out the hour");
    let logs: Vec<String> = sqlx::query_scalar("select message from agent_logs where agent_id = 'swap' order by id desc limit 2").fetch_all(db).await.unwrap();
    assert_eq!(logs, ["Turned Automation on", "Turned Trader on"]);
}

/// With everything on, every tool still has its own name and the model's prompt stays a sane size.
#[tokio::test]
async fn everything_on_still_fits_a_model() {
    let db = setup().await;
    let a = Arc::new(agent(db, "full").await);
    let mut all = caps::agent_capabilities("full", true).await.unwrap();
    all.iter_mut().for_each(|p| p.enabled = true);
    let all = Arc::new(all);
    for (surface, most) in [("chat", 64), ("autopilot", 100)] {
        let mut tools = orvyn_stack::sessions::core_tools(&a, &all);
        tools.extend(caps::compose_tools(&a, &all, surface).unwrap());
        let names: HashSet<&str> = tools.iter().map(|t| t.name.as_str()).collect();
        assert_eq!(names.len(), tools.len(), "{surface}: names are unique");
        assert!(tools.len() <= most, "{surface}: {} tools", tools.len());
        println!("{surface}: {} tools", tools.len());
    }
}

/// What each capability may do and its default limits, against the first release's list
/// (vectors/catalog.json). Its wording can be improved freely.
#[test]
fn settings_limits_and_permissions_are_unchanged() {
    support::test_env(&[]);
    orvyn_stack::install();
    // Trader's stop-loss and take-profit (2026-12-02).
    // Perps copying listed traders on Social (2026-12-04).
    const SETTINGS_ADDED: &[(&str, &[&str])] = &[("trader", &["stopLossPct", "takeProfitPct"]), ("aster", &["copyTraders"])];
    // Orvyn Social ("social") is newer than the frozen list; its settings are checked in social.rs.
    const ADDED: &[&str] = &["binance", "binance-wallet", "hire-agents", "bnb-commerce", "market", "social", "gossip", "craft-threejs", "craft-motion", "craft-interface", "craft-blender", "craft-manim", "craft-diagrams", "craft-video"];
    let want: Vec<Value> = serde_json::from_str(include_str!("vectors/catalog.json")).unwrap();
    let got = caps::catalog();
    let of = |l: &[Value]| l.iter().map(|p| p["id"].as_str().unwrap().to_string()).collect::<Vec<_>>();
    let (want_ids, got_ids) = (of(&want), of(&got));
    assert_eq!(got_ids.iter().filter(|id| !want_ids.contains(id)).collect::<Vec<_>>(), ADDED, "added since");
    assert_eq!(got_ids.iter().filter(|id| want_ids.contains(id)).collect::<Vec<_>>(), want_ids.iter().collect::<Vec<_>>(), "same order");
    for w in &want {
        let g = got.iter().find(|g| g["id"] == w["id"]).unwrap();
        let canon = orvyn_core::environment::canonical_json;
        for key in ["category", "permissions", "hasFeeShare", "hasAutopilot"] {
            assert_eq!(canon(&g[key]), canon(&w[key]), "{} {key}", w["id"]);
        }
        // Settings can be added (named here), never changed or removed.
        let id = w["id"].as_str().unwrap();
        let added: &[&str] = SETTINGS_ADDED.iter().find(|(c, _)| *c == id).map_or(&[], |(_, k)| k);
        let (gs, ws) = (g["settings"].as_array().unwrap(), w["settings"].as_array().unwrap());
        assert_eq!(gs.iter().filter(|f| !ws.iter().any(|x| x["key"] == f["key"])).map(|f| f["key"].as_str().unwrap()).collect::<Vec<_>>(), added, "{id}: settings added");
        for f in ws {
            let now = gs.iter().find(|x| x["key"] == f["key"]).unwrap_or_else(|| panic!("{id}: {} was removed", f["key"]));
            assert_eq!(canon(now), canon(f), "{id} {}", f["key"]);
            assert_eq!(g["defaults"][f["key"].as_str().unwrap()], w["defaults"][f["key"].as_str().unwrap()], "{id} default {}", f["key"]);
        }
    }
}
