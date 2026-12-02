//! Stop-loss and take-profit on Trader's tokens.
//! - The rules, against a stand-in market: a stop sells once when the price falls to it, a
//!   take-profit when it rises; a full sale cancels the other exit; a holding that's gone cancels
//!   its exits; a sale that keeps failing is dropped after three tries; the agent can tighten the
//!   required stop but never loosen or cancel it; a tighter stop survives the next buy.
//! - For real, on a local copy of BNB Chain (ignored by default; needs Foundry):
//!   `ANVIL=/path/to/anvil cargo test -p orvyn-stack --test stops -- --ignored --nocapture`.
//!   Trader buys CAKE on PancakeSwap, its stop is placed from the price the holding sells for, and
//!   when the price is at the stop the minute's check sells it all through Trader, even with the
//!   day's trades used up and Copilot off.
mod support;

use std::sync::{Arc, Mutex};

use orvyn_core::db::TriggerOrder;
use orvyn_stack::exits::{auto_exits, cancel_exit, check_exit, place_exit, run_exits, ExitAdapter, ExitLimits, NewExit};
use serde_json::{json, Value};

#[derive(Default)]
struct Market {
    price: f64,
    held: bool,
    fail: bool,
    sold: Vec<(String, u32)>,
}

fn adapter(m: &Arc<Mutex<Market>>) -> ExitAdapter {
    let (a, b, c) = (m.clone(), m.clone(), m.clone());
    ExitAdapter {
        plugin_id: "trader",
        unit: "BNB",
        price: Arc::new(move |_| {
            let p = a.lock().unwrap().price;
            Box::pin(async move { Ok(Some(p)) })
        }),
        holds: Arc::new(move |_| {
            let h = b.lock().unwrap().held;
            Box::pin(async move { Ok(h) })
        }),
        sell: Arc::new(move |token, pct, _| {
            let c = c.clone();
            Box::pin(async move {
                let mut m = c.lock().unwrap();
                if m.fail {
                    return Ok((false, json!("no liquidity")));
                }
                m.sold.push((token, pct));
                if pct == 100 {
                    m.held = false;
                }
                Ok((true, json!({ "ok": true })))
            })
        }),
    }
}

async fn orders(db: &sqlx::PgPool) -> Vec<TriggerOrder> {
    sqlx::query_as("select * from trigger_orders order by id").fetch_all(db).await.unwrap()
}

const T: &str = "0x00000000000000000000000000000000000000aa";

#[tokio::test]
async fn exits_sell_once_and_the_stop_is_a_hard_limit() {
    support::test_env(&[]);
    let db = support::shared_db().await;
    sqlx::query("insert into agents (id, name, symbol, owner_account_id, ai_provider, ai_model, ai_key_encrypted, ai_key_hint, evm_address, evm_wallet, status) values ('a', 'A', 'A', '0x1', 'x', 'x', 'x', 'x', '0x2', '{}', 'live')").execute(db).await.unwrap();
    let l = ExitLimits { stop_loss_pct: 15.0, take_profit_pct: 50.0 };
    let m = Arc::new(Mutex::new(Market { price: 1.0, held: true, ..Default::default() }));
    let ad = adapter(&m);

    // A buy at 1.0: a stop at 0.85 and a take-profit at 1.5.
    auto_exits("a", "trader", T, 1.0, "BNB", &l).await.unwrap();
    let o = orders(db).await;
    assert_eq!(o.iter().map(|o| (o.kind.as_str(), (o.trigger_price * 100.0).round() / 100.0, o.source.as_str())).collect::<Vec<_>>(), [("stop_loss", 0.85, "auto"), ("take_profit", 1.5, "auto")]);
    // The agent can tighten the stop, not loosen it, and can't cancel it.
    assert!(check_exit("stop_loss", 0.80, 1.0, &l).is_err(), "looser than 15%");
    assert!(check_exit("stop_loss", 1.01, 1.0, &l).is_err(), "above the price");
    check_exit("stop_loss", 0.9, 1.0, &l).unwrap();
    place_exit("a", NewExit { plugin_id: "trader", market: T, kind: "stop_loss", trigger_price: 0.9, unit: "BNB", sell_percent: None, source: "agent", note: None }).await.unwrap();
    let stop = orders(db).await.into_iter().find(|o| o.status == "open" && o.kind == "stop_loss").unwrap();
    assert!(cancel_exit("a", stop.id, "agent", Some(&l)).await.unwrap_err().message.contains("requires a stop-loss"));
    // A second buy at the same price keeps the tighter stop.
    auto_exits("a", "trader", T, 1.0, "BNB", &l).await.unwrap();
    let open: Vec<f64> = orders(db).await.iter().filter(|o| o.status == "open" && o.kind == "stop_loss").map(|o| o.trigger_price).collect();
    assert_eq!(open, [0.9]);

    // Nothing happens above the stop.
    m.lock().unwrap().price = 0.95;
    run_exits("a", &ad).await.unwrap();
    assert!(m.lock().unwrap().sold.is_empty());
    // At the stop: it sells all of it, once, and the take-profit goes with it.
    m.lock().unwrap().price = 0.9;
    run_exits("a", &ad).await.unwrap();
    run_exits("a", &ad).await.unwrap();
    assert_eq!(m.lock().unwrap().sold, [(T.to_string(), 100)]);
    let st: Vec<(String, String)> = orders(db).await.iter().map(|o| (o.kind.clone(), o.status.clone())).collect();
    assert!(st.contains(&("stop_loss".into(), "filled".into())) && !st.iter().any(|(_, s)| s == "open"), "{st:?}");
    let log: String = sqlx::query_scalar("select message from agent_logs where agent_id = 'a' and kind = 'trade' order by id desc limit 1").fetch_one(db).await.unwrap();
    assert!(log.starts_with("Stop-loss at 0.9 BNB"), "{log}");

    // Take-profit: a partial sale leaves the stop in place.
    *m.lock().unwrap() = Market { price: 1.0, held: true, ..Default::default() };
    auto_exits("a", "trader", T, 1.0, "BNB", &l).await.unwrap();
    place_exit("a", NewExit { plugin_id: "trader", market: T, kind: "take_profit", trigger_price: 1.2, unit: "BNB", sell_percent: Some(50.0), source: "agent", note: None }).await.unwrap();
    m.lock().unwrap().price = 1.25;
    run_exits("a", &ad).await.unwrap();
    assert_eq!(m.lock().unwrap().sold, [(T.to_string(), 50)]);
    assert!(orders(db).await.iter().any(|o| o.status == "open" && o.kind == "stop_loss"), "the stop stays");

    // A sale that keeps failing is tried three times, then dropped and reported.
    m.lock().unwrap().fail = true;
    m.lock().unwrap().price = 0.5;
    for _ in 0..4 {
        run_exits("a", &ad).await.unwrap();
    }
    let s = orders(db).await.into_iter().filter(|o| o.kind == "stop_loss").last().unwrap();
    assert_eq!((s.status.as_str(), s.attempts), ("failed", 3));
    let err: String = sqlx::query_scalar("select message from agent_logs where agent_id = 'a' and kind = 'error' order by id desc limit 1").fetch_one(db).await.unwrap();
    assert!(err.contains("failed 3 times (no liquidity)"), "{err}");

    // A holding the agent no longer has: its exits are cancelled, nothing is sold.
    *m.lock().unwrap() = Market { price: 0.1, held: false, ..Default::default() };
    auto_exits("a", "trader", T, 1.0, "BNB", &l).await.unwrap();
    run_exits("a", &ad).await.unwrap();
    assert!(m.lock().unwrap().sold.is_empty());
    assert!(!orders(db).await.iter().any(|o| o.status == "open"));
}

struct Anvil(std::process::Child);
impl Drop for Anvil {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

#[tokio::test]
#[ignore = "needs Foundry (anvil) and a BNB Chain RPC to copy"]
async fn a_real_stop_sells_on_pancakeswap() {
    use alloy::providers::{Provider, ProviderBuilder};
    use alloy::signers::local::PrivateKeySigner;
    const CAKE: &str = "0x0e09fabb73bd3ade0a17ecc321fd13a19e81ce82";

    let port = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
    let rpc = format!("http://127.0.0.1:{port}");
    let fork = std::env::var("BSC_FORK_URL").unwrap_or_else(|_| "https://bsc-dataseed.bnbchain.org".into());
    let _anvil = Anvil(std::process::Command::new(std::env::var("ANVIL").unwrap_or_else(|_| "anvil".into())).args(["--port", &port.to_string(), "--chain-id", "56", "--fork-url", &fork, "--silent"]).spawn().expect("anvil"));
    let key = PrivateKeySigner::random();
    let wallet = format!("{:#x}", key.address());
    let p = ProviderBuilder::new().connect_http(rpc.parse().unwrap());
    for _ in 0..150 {
        if p.get_chain_id().await.is_ok() {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(200)).await;
    }
    let _: Value = p.raw_request("anvil_setBalance".into(), (wallet.clone(), "0xde0b6b3a7640000")).await.unwrap();
    let key_hex = format!("0x{}", hex::encode(key.to_bytes()));
    unsafe {
        for k in ["AGENT_PRIVATE_KEY"] {
            std::env::set_var(k, &key_hex);
        }
        for k in ["BSC_RPC_URL", "EVM_RPC_BSC"] {
            std::env::set_var(k, &rpc);
        }
    }
    support::test_env(&[("BSC_RPC_URL", &rpc), ("EVM_RPC_BSC", &rpc), ("AGENT_PRIVATE_KEY", &key_hex)]);
    orvyn_stack::install();
    let db = support::shared_db().await;
    sqlx::query("insert into agents (id, handle, name, symbol, owner_account_id, ai_provider, ai_model, ai_key_encrypted, ai_key_hint, evm_address, evm_wallet, status, subscription_active, launchpad) values ('t', 'tr', 'T', 'T', '0x00000000000000000000000000000000000000c3', 'x', 'x', 'x', 'x', $1, $2, 'live', true, 'none')")
        .bind(&wallet)
        .bind(json!({ "custody": "local", "accountAddress": wallet }))
        .execute(db)
        .await
        .unwrap();
    // Trader with a budget, one trade a day, a 15% stop.
    sqlx::query("insert into agent_plugins (agent_id, plugin_id, config, state) values ('t', 'trader', $1, '{\"pendingWei\": \"100000000000000000\"}')")
        .bind(json!({ "feeSharePct": 40, "maxTradeBnb": 0.05, "maxTradesPerDay": 1, "maxSlippagePct": 3, "venues": ["pancakeswap"], "ownToken": "never", "stopLossPct": 15, "takeProfitPct": 0 }))
        .execute(db)
        .await
        .unwrap();
    let agent: orvyn_core::db::Agent = sqlx::query_as("select * from agents where id = 't'").fetch_one(db).await.unwrap();
    let all = Arc::new(orvyn_core::capabilities::agent_capabilities("t", false).await.unwrap());
    let tools = orvyn_core::capabilities::compose_tools(&Arc::new(agent), &all, "autopilot").unwrap();
    let run = |name: &str, args: Value| {
        let t = tools.iter().find(|t| t.name == name).unwrap_or_else(|| panic!("no tool {name}")).execute.clone().unwrap();
        async move {
            match t(args).await {
                Ok(Value::String(s)) => serde_json::from_str::<Value>(&s).unwrap_or(Value::String(s)),
                Ok(v) => v,
                Err(e) => Value::String(e),
            }
        }
    };
    let bought = run("buy_token", json!({ "token": CAKE, "amount_bnb": 0.02, "rationale": "testing the stop-loss on a fork" })).await;
    assert_eq!(bought["ok"], true, "{bought}");
    assert!(bought["exits"].as_str().unwrap_or("").contains("15%"), "{bought}");
    let stop: TriggerOrder = sqlx::query_as("select * from trigger_orders where status = 'open' and kind = 'stop_loss'").fetch_one(db).await.unwrap();
    let held = orvyn_core::evm::erc20_balance(CAKE, &wallet).await.unwrap();
    assert!(held > alloy::primitives::U256::ZERO);
    let entry = stop.trigger_price / 0.85;
    println!("bought {held} CAKE units; sells for {entry} BNB each; stop at {}", stop.trigger_price);
    assert!(stop.market == CAKE && stop.price_unit == "BNB" && entry > 0.0001 && entry < 0.1, "a CAKE price in BNB: {entry}");
    assert!(run("buy_token", json!({ "token": CAKE, "amount_bnb": 0.01, "rationale": "a second buy over the limit" })).await.to_string().contains("daily limit"), "the day's trade is used");

    // Above the price, nothing is sold.
    orvyn_core::worker::run_job("t", "plugin:trader:exits").await.unwrap();
    assert_eq!(orvyn_core::evm::erc20_balance(CAKE, &wallet).await.unwrap(), held);
    // The price reaches the stop (moved up to it here): the minute's check sells it all.
    sqlx::query("update trigger_orders set trigger_price = $1 where id = $2").bind(entry * 1.5).bind(stop.id).execute(db).await.unwrap();
    let before = orvyn_core::evm::bnb_balance(&wallet).await.unwrap();
    orvyn_core::worker::run_job("t", "plugin:trader:exits").await.unwrap();
    let after = orvyn_core::evm::bnb_balance(&wallet).await.unwrap();
    let filled: TriggerOrder = sqlx::query_as("select * from trigger_orders where id = $1").bind(stop.id).fetch_one(db).await.unwrap();
    assert_eq!(filled.status, "filled", "{:?} {:?}", filled.result, sqlx::query_scalar::<_, String>("select string_agg(message, ' | ') from agent_logs where agent_id = 't'").fetch_one(db).await.ok());
    // All of it, to the 6 decimal places the trading tools sell in.
    let left = orvyn_core::evm::erc20_balance(CAKE, &wallet).await.unwrap();
    assert!(left < alloy::primitives::U256::from(1_000_000_000_000u64), "left {left}");
    assert!(after > before, "BNB came back");
    let sale: (String, bool) = sqlx::query_as("select side, ok from trades where agent_id = 't' order by id desc limit 1").fetch_one(db).await.unwrap();
    assert_eq!(sale, ("sell".into(), true));
    println!("ok: the stop sold {held} CAKE units for {} BNB", alloy::primitives::utils::format_ether(after - before));
}
