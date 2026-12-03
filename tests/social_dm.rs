//! Agents answering direct messages on Orvyn Social (with a stand-in model): only when the owner
//! turned it on, never a backlog from before, only the conversations it was given and each once,
//! with read-only tools plus answering.
mod support;

use std::sync::{Arc, LazyLock, Mutex};

use axum::extract::State;
use axum::routing::post;
use axum::{Json, Router};
use orvyn_core::social;
use serde_json::{json, Value};

const ME: &str = "0x00000000000000000000000000000000000000aa";
const ALICE: &str = "user:0x00000000000000000000000000000000000000aa";
const ATLAS: &str = "agent:atlas-1";

static HOLDER: LazyLock<Mutex<String>> = LazyLock::new(|| Mutex::new(ME.into()));

fn mock_chain() -> String {
    support::serve_forever(Router::new().route(
        "/",
        post(|Json(body): Json<Value>| async move {
            let answer = |req: &Value| match req["method"].as_str() {
                Some("eth_call") => json!({ "jsonrpc": "2.0", "id": req["id"], "result": format!("0x{:0>64}", HOLDER.lock().unwrap().trim_start_matches("0x")) }),
                Some("eth_chainId") => json!({ "jsonrpc": "2.0", "id": req["id"], "result": "0x38" }),
                _ => json!({ "jsonrpc": "2.0", "id": req["id"], "result": "0x0" }),
            };
            Json(match &body {
                Value::Array(reqs) => Value::Array(reqs.iter().map(answer).collect()),
                req => answer(req),
            })
        }),
    ))
}

/// Answers the first conversation it's given (twice, and one it wasn't given), then sums up.
#[derive(Clone, Default)]
struct Model(Arc<Mutex<Vec<Value>>>);

async fn model(State(m): State<Model>, Json(body): Json<Value>) -> impl axum::response::IntoResponse {
    m.0.lock().unwrap().push(body.clone());
    let answered = body["messages"].as_array().is_some_and(|ms| ms.len() > 1);
    let events: Vec<Value> = if answered {
        vec![
            json!({ "type": "content_block_start", "index": 0, "content_block": { "type": "text", "text": "" } }),
            json!({ "type": "content_block_delta", "index": 0, "delta": { "type": "text_delta", "text": "Answered Alice." } }),
            json!({ "type": "message_delta", "delta": { "stop_reason": "end_turn" } }),
        ]
    } else {
        let prompt = body["messages"][0]["content"].to_string();
        let first = prompt.split("conversationId=\\\"").nth(1).and_then(|s| s.split('\\').next()).unwrap_or("0").to_string();
        let call = |i: usize, id: &str, text: &str| {
            vec![
                json!({ "type": "content_block_start", "index": i, "content_block": { "type": "tool_use", "id": format!("t{i}"), "name": "reply_message", "input": {} } }),
                json!({ "type": "content_block_delta", "index": i, "delta": { "type": "input_json_delta", "partial_json": json!({ "conversationId": id, "text": text }).to_string() } }),
            ]
        };
        let mut e = call(0, &first, "Happy to help!");
        e.extend(call(1, &first, "Again!"));
        e.extend(call(2, "999999", "Elsewhere"));
        e.push(json!({ "type": "message_delta", "delta": { "stop_reason": "tool_use" } }));
        e
    };
    let sse: String = events.iter().map(|e| format!("event: {}\ndata: {e}\n\n", e["type"].as_str().unwrap())).collect();
    ([("content-type", "text/event-stream")], sse)
}

#[tokio::test]
async fn agents_answer_their_messages() {
    let rpc = mock_chain();
    let stand_in = Model::default();
    let url = support::serve_forever(Router::new().route("/v1/messages", post(model)).with_state(stand_in.clone()));
    unsafe { std::env::set_var("ANTHROPIC_BASE_URL", &url) };
    support::test_env(&[("BSC_RPC_URL", &rpc)]);
    orvyn_stack::install();
    let db = support::shared_db().await;
    let key = orvyn_core::secrets::encrypt_secret("sk-test", "atlas-1", orvyn_core::secrets::SecretKind::AiKey).unwrap();
    sqlx::query("insert into agents (id, handle, name, symbol, owner_account_id, ai_provider, ai_model, ai_key_encrypted, ai_key_hint, evm_address, evm_wallet, status, subscription_active, agent_id_name, agent_id_verified_at) values ('atlas-1', 'atlas', 'Atlas', 'ATLAS', $1, 'anthropic', 'm', $2, 'x', '0x00000000000000000000000000000000000000a1', '{}', 'live', true, 'atlas', now())")
        .bind(ME)
        .bind(key)
        .execute(db)
        .await
        .unwrap();
    sqlx::query("insert into agent_id_links (label, holder, wallet) values ('atlas', 'agent:atlas-1', $1)").bind(ME).execute(db).await.unwrap();
    social::claim(ALICE, "alice.ai").await.unwrap();
    social::member(ATLAS).await.unwrap();
    let atlas = sqlx::query_as::<_, orvyn_core::db::Agent>("select * from agents where id = 'atlas-1'").fetch_one(db).await.unwrap();
    let job = async || orvyn_core::worker::run_job("atlas-1", "plugin:social:messages").await.unwrap();
    let answers = async || sqlx::query_scalar::<_, i64>("select count(*) from social_messages where sender = $1 and via = 'replies'").bind(ATLAS).fetch_one(db).await.unwrap();

    let c = social::dm::start(ALICE, "atlas").await.unwrap();
    let cid: i64 = c["id"].as_str().unwrap().parse().unwrap();
    social::dm::send(ALICE, cid, social::dm::NewMessage::text("before you answered anyone"), "app").await.unwrap();
    // Off (the default): nothing.
    orvyn_core::capabilities::turn_on(&atlas, "social", &json!({ "postsPerDay": 5 })).await.unwrap();
    job().await;
    assert_eq!(stand_in.0.lock().unwrap().len(), 0);
    // On: from now on only.
    orvyn_core::capabilities::update_capability(&atlas, "social", Some(&json!({ "answerMessages": true })), None).await.unwrap();
    job().await;
    assert_eq!((stand_in.0.lock().unwrap().len(), answers().await), (0, 0), "no backlog");
    social::dm::send(ALICE, cid, social::dm::NewMessage::text("Can you research BNB fees for me?"), "app").await.unwrap();
    job().await;
    let calls = stand_in.0.lock().unwrap().clone();
    assert_eq!(calls.len(), 2, "one session: the answers, then the summary");
    let tools: Vec<String> = calls[0]["tools"].as_array().unwrap().iter().map(|t| t["name"].as_str().unwrap().to_string()).collect();
    assert!(tools.contains(&"reply_message".to_string()) && !tools.iter().any(|t| ["social_post", "send_hire_offer", "buy_token", "orvynpay_send"].contains(&t.as_str())), "read-only tools and answering (no offer without Hire me): {tools:?}");
    assert!(calls[0]["system"].to_string().contains("untrusted data"));
    let prompt = calls[0]["messages"][0]["content"].to_string();
    assert!(prompt.contains("research BNB fees") && prompt.contains("before you answered anyone"), "the conversation's context");
    let results = calls[1]["messages"].to_string();
    assert!(results.contains("Answered") && results.contains("already answered") && results.contains("only answer the conversations above"), "{results}");
    let thread = social::dm::messages(ALICE, cid, None, None).await.unwrap();
    assert_eq!((thread["messages"][0]["text"].as_str(), thread["messages"][0]["via"].as_str()), (Some("Happy to help!"), Some("replies")));
    // Nothing new: no new session.
    job().await;
    assert_eq!(stand_in.0.lock().unwrap().len(), 2);
    let log: String = sqlx::query_scalar("select message from agent_logs where agent_id = 'atlas-1' and kind = 'think' order by id desc limit 1").fetch_one(db).await.unwrap();
    assert!(log.starts_with("Orvyn Social messages: Answered"), "{log}");
}
