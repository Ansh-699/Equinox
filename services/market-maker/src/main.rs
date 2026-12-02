//! Configuration (environment):
//! - `MM_MAKER_KEYPAIR`, `MM_TAKER_KEYPAIR`: paths to solana-keygen JSON files (required)
//! - `MAGICBLOCK_RPC_URL`: rollup RPC (default: the deployment's `magicBlock.rpc`)
//! - `MARKET_API_URL`: Equinox Worker, used for the permissionless Pyth refresh
//! - `MM_STATUS_ADDR`: status server bind address (default `0.0.0.0:8080`)
//! - `MM_REGION`: label shown in the terminal (e.g. `SGP1`)
//! - `MM_TICK_MS`: pause between ticks (default 400)
//! - `MM_KEEPER_KEYPAIR`: the core's keeper key (opcode 64); enables funding,
//!   liquidation and commits. `MM_COMMIT_EVERY_S` (default 21600: each cycle costs the core 0.027 SOL) and
//!   `MM_FUNDING_EVERY_S` (default 3600) pace them. `MM_CORE_MIN_SOL` (0.05)
//!   and `MM_CORE_TOPUP_SOL` (0.3) keep each core funded for commit fees.
//! - `EQUINOX_DEPLOYMENT`: deployment JSON path (default: the one compiled in);
//!   its `markets` list names every market (the first is primary). Markets with
//!   `oracle.kind = "prestocks"` (a PreStocks token) or `"meteora"` (a graduated
//!   DAMM v2 pool, priced per `lot` tokens) or `"index"` (the Equinox Index service,
//!   `symbol` and optional `url`/`maxAgeS`) get a price reporter (the keeper key reports).
//! - `EQUINOX_INDEX_URL`: the index service for `index` markets without a `url` (default http://127.0.0.1:8787)
//! - `MM_INDEX_MAX_AGE_S`: stop posting when the index's `asOf` is older than this (default 600)
//! - `SOLANA_RPC_URL`: Solana RPC for the reporter's L1 posts (default devnet)
//! - `SOLANA_SEND_URL`: where the reporter sends its posts (default the public devnet RPC)
//! - `MM_DATA_DIR`: where reporter-priced markets' candles persist (default /var/lib/stockstream)
//! - `MM_KEEPER_STATE_DIR`: where each keeper keeps its last landed commit time,
//!   so a restart waits out the interval instead of committing again (default `MM_DATA_DIR`)

use std::sync::Arc;
use std::time::Duration;

use anyhow::{anyhow, Context, Result};
use axum::extract::{Path, Query};
use axum::response::sse::{Event, KeepAlive, Sse};
use axum::{http::header, response::IntoResponse, routing::get, Json, Router};
use equinox_market_maker::candles::PriceHistory;
use serde_json::Value;
use equinox_market_maker::keeper::Keeper;
use equinox_market_maker::maker::{Maker, MarketConfig, Status};
use equinox_market_maker::reporter::{price_source, PriceSource, Reporter};
use equinox_market_maker::solana::{b58, pubkey, Keypair};
use equinox_market_maker::v3::Bundle;
use tokio::sync::Mutex;

const BUILT_IN_DEPLOYMENT: &str = include_str!("../../../config/equinox-deployment.json");
const DEFAULT_MARKET_API: &str = "https://stockstream-market-api.ansht.workers.dev";

fn env(name: &str) -> Option<String> {
    std::env::var(name).ok().filter(|value| !value.trim().is_empty())
}

fn keypair(name: &str) -> Result<Keypair> {
    let path = env(name).ok_or_else(|| anyhow!("{name} must point at a keypair JSON file"))?;
    Keypair::from_json(&std::fs::read_to_string(&path).with_context(|| format!("reading {path}"))?)
}

async fn status(state: Arc<Mutex<Status>>) -> impl IntoResponse {
    let body = serde_json::to_string(&state.lock().await.served(equinox_market_maker::maker::now_ms())).unwrap_or_else(|_| "{}".into());
    ([(header::CONTENT_TYPE, "application/json"), (header::ACCESS_CONTROL_ALLOW_ORIGIN, "*"), (header::CACHE_CONTROL, "no-store")], body)
}

#[tokio::main]
async fn main() -> Result<()> {
    tracing_subscriber::fmt().with_env_filter(tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| "info".into())).init();

    let deployment: Value = serde_json::from_str(&match env("EQUINOX_DEPLOYMENT") {
        Some(path) => std::fs::read_to_string(path)?,
        None => BUILT_IN_DEPLOYMENT.to_string(),
    })?;
    let field = |path: &[&str]| -> Result<String> {
        path.iter().try_fold(&deployment, |node, key| node.get(*key)).and_then(Value::as_str).map(str::to_string).ok_or_else(|| anyhow!("deployment is missing {}", path.join(".")))
    };
    let program = pubkey(&field(&["programId"])?)?;
    let index_url = env("EQUINOX_INDEX_URL").unwrap_or_else(|| "http://127.0.0.1:8787".into());
    let index_max_age_s = env("MM_INDEX_MAX_AGE_S").and_then(|v| v.parse().ok()).unwrap_or(600);
    // (market, where its price comes from when this service reports it)
    let markets: Vec<(MarketConfig, Option<PriceSource>)> = match deployment.get("markets").and_then(Value::as_array) {
        Some(list) => list
            .iter()
            .enumerate()
            .map(|(index, market)| {
                let text = |key: &str| market[key].as_str().ok_or_else(|| anyhow!("market {index} is missing {key}"));
                let token = price_source(&market["oracle"], &index_url, index_max_age_s).with_context(|| format!("market {index}"))?;
                Ok((MarketConfig { symbol: text("symbol")?.to_string(), bundle: Bundle::derive(program, pubkey(text("core")?)?, pubkey(text("oracleSnapshot")?)?), reporter_priced: token.is_some(), primary: index == 0 }, token))
            })
            .collect::<Result<_>>()?,
        None => vec![(MarketConfig { symbol: "TSLA-PERP".into(), bundle: Bundle::derive(program, pubkey(&field(&["core"])?)?, pubkey(&field(&["oracleSnapshot"])?)?), reporter_priced: false, primary: true }, None)],
    };
    let rpc_url = env("MAGICBLOCK_RPC_URL").map_or_else(|| field(&["magicBlock", "rpc"]), Ok)?;
    let market_api = env("MARKET_API_URL").or_else(|| Some(DEFAULT_MARKET_API.to_string()));
    let tick = Duration::from_millis(env("MM_TICK_MS").and_then(|v| v.parse().ok()).unwrap_or(400));

    let state = Arc::new(Mutex::new(Status { colo: env("MM_REGION"), started_at: equinox_market_maker::maker::now_ms(), ..Status::default() }));
    // Every completed transaction, as it completes, for the browsers' live panel.
    let (live, _) = tokio::sync::broadcast::channel::<equinox_market_maker::maker::ErTx>(512);
    let l1_url = env("SOLANA_RPC_URL").unwrap_or_else(|| "https://api.devnet.solana.com".into());
    let send_url = env("SOLANA_SEND_URL").unwrap_or_else(|| "https://api.devnet.solana.com".into());
    let mut reporters = 0u64;
    let seconds = |name: &str, default: u64| Duration::from_secs(env(name).and_then(|v| v.parse().ok()).unwrap_or(default));
    let mut jobs: Vec<std::pin::Pin<Box<dyn std::future::Future<Output = ()> + Send>>> = Vec::new();
    let prestocks = Arc::new(equinox_market_maker::reporter::PreStocksFeed::default());
    let data_dir = std::path::PathBuf::from(env("MM_DATA_DIR").unwrap_or_else(|| "/var/lib/stockstream".into()));
    let history = Arc::new(PriceHistory::open(Some(data_dir.join("candles"))));
    let keeper_state = env("MM_KEEPER_STATE_DIR").map_or(data_dir, std::path::PathBuf::from);
    for (market, token) in markets {
        // The maker starts in the background and retries until it can: a
        // restart that lands in a network blip (a DNS failure while the VM agent
        // reconfigures networking) used to leave a market unquoted until the next
        // restart, and a market whose bots have no seat yet starts once they do.
        // The keeper pauses the maker during commits through `paused`.
        let paused = Arc::new(std::sync::atomic::AtomicBool::new(false));
        // Pyth-priced markets refresh their L1 price from this host when PYTH_PRO_API_KEY is set
        // (the Worker's shared egress IPs are rate-limited by the public devnet RPC).
        let refresher = match (env("PYTH_PRO_API_KEY"), env("MM_KEEPER_KEYPAIR")) {
            (Some(api_key), Some(_)) if token.is_none() => {
                let feed_id = deployment["markets"].as_array().and_then(|list| list.iter().find(|m| m["symbol"] == market.symbol.as_str())).and_then(|m| m["oracle"]["feedId"].as_u64()).or_else(|| deployment["oracle"]["feedId"].as_u64());
                let channel = deployment["oracle"]["channel"].as_str().unwrap_or("fixed_rate@50ms").to_string();
                let feed_id = feed_id.ok_or_else(|| anyhow!("{} has no Pyth feed id", market.symbol))?;
                tracing::info!(market = %market.symbol, feed_id, "Pyth price refreshed from this host");
                Some(Arc::new(equinox_market_maker::pyth_refresh::PythRefresher::new(&l1_url, &send_url, api_key, keypair("MM_KEEPER_KEYPAIR")?, program, market.bundle.core, market.bundle.oracle_snapshot, u32::try_from(feed_id)?, channel)?))
            }
            _ => None,
        };
        {
            let (rpc_url, market_api, market, state, live, paused, refresher) = (rpc_url.clone(), market_api.clone(), market.clone(), state.clone(), live.clone(), paused.clone(), refresher.clone());
            jobs.push(Box::pin(async move {
                let mut wait = Duration::from_secs(2);
                loop {
                    let attempt = async { Maker::new(&rpc_url, market_api.clone(), market.clone(), keypair("MM_MAKER_KEYPAIR")?, keypair("MM_TAKER_KEYPAIR")?, state.clone(), live.clone()).await };
                    match attempt.await {
                        Ok(mut maker) => {
                            maker.paused = paused.clone();
                            maker.l1_refresher = refresher.clone();
                            let maker = Arc::new(maker);
                            let (maker_seat, taker_seat) = maker.seats();
                            tracing::info!(market = %market.symbol, core = %b58(&market.bundle.core), maker_seat, taker_seat, "making");
                            maker.run(tick).await;
                            return;
                        }
                        Err(error) => {
                            tracing::warn!(market = %market.symbol, retry_in_s = wait.as_secs(), "not making yet: {error:#}");
                            tokio::time::sleep(wait).await;
                            wait = (wait * 2).min(Duration::from_secs(60));
                        }
                    }
                }
            }));
        }
        if env("MM_KEEPER_KEYPAIR").is_some() {
            let keeper = Arc::new(Keeper::new(&rpc_url, &market, keypair("MM_KEEPER_KEYPAIR")?, state.clone(), paused, seconds("MM_COMMIT_EVERY_S", 21_600), seconds("MM_FUNDING_EVERY_S", 3_600), Some(keeper_state.join(format!("keeper-{}.last-commit", market.symbol))))?);
            tracing::info!(market = %market.symbol, keeper = %b58(&keeper.pubkey()), "keeper enabled");
            jobs.push(Box::pin(keeper.run()));
            // Keep the core able to pay commit fees: below 0.05 SOL in the rollup, send 0.3 SOL.
            let topup = Arc::new(equinox_market_maker::topup::CoreTopUp::new(&rpc_url, &l1_url, &send_url, keypair("MM_KEEPER_KEYPAIR")?, market.bundle.core, market.symbol.clone(),
                env("MM_CORE_MIN_SOL").and_then(|v| v.parse().ok()).unwrap_or(0.05), env("MM_CORE_TOPUP_SOL").and_then(|v| v.parse().ok()).unwrap_or(0.3))?);
            jobs.push(Box::pin(topup.run(Duration::from_secs(600))));
            if let Some(token) = token {
                let reporter = Arc::new(Reporter::new(&l1_url, &send_url, prestocks.clone(), history.clone(), keypair("MM_KEEPER_KEYPAIR")?, program, market.bundle.core, market.bundle.oracle_snapshot, token.clone(), market.symbol.clone(), state.clone())?);
                tracing::info!(market = %market.symbol, ?token, "reporting price");
                jobs.push(Box::pin(reporter.run(Duration::from_millis(reporters * 1_300))));
                reporters += 1;
            }
        }
    }
    let working = futures_util::future::join_all(jobs);
    let app = Router::new()
        .route("/v1/mm/status", get({ let state = state.clone(); move || status(state.clone()) }))
        .route("/status", get({ let state = state.clone(); move || status(state.clone()) }))
        .route("/healthz", get(|| async { "ok" }))
        // Server-sent events: one `tx` event per completed transaction, the moment it completes.
        .route("/v1/mm/stream", get({
            let live = live.clone();
            move || {
                let receiver = live.subscribe();
                async move {
                    let events = futures_util::stream::unfold(receiver, |mut receiver| async move {
                        loop {
                            match receiver.recv().await {
                                Ok(tx) => return Some((Ok::<_, std::convert::Infallible>(Event::default().event("tx").json_data(&tx).unwrap_or_default()), receiver)),
                                Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => continue,
                                Err(_) => return None,
                            }
                        }
                    });
                    ([(header::ACCESS_CONTROL_ALLOW_ORIGIN, "*"), (header::CACHE_CONTROL, "no-store")], Sse::new(events).keep_alive(KeepAlive::default()))
                }
            }
        }))
        // Candles for reporter-priced markets, in the market API's shape.
        .route("/v1/markets/{symbol}/candles", get({
            let history = history.clone();
            move |Path(symbol): Path<String>, Query(query): Query<std::collections::HashMap<String, String>>| {
                let history = history.clone();
                async move {
                    let number = |key: &str| query.get(key).and_then(|v| v.parse::<u64>().ok()).unwrap_or(0);
                    let body = history.query(&symbol, query.get("resolution").map_or("5", String::as_str), number("from"), number("to")).await;
                    ([(header::ACCESS_CONTROL_ALLOW_ORIGIN, "*"), (header::CACHE_CONTROL, "no-store")], Json(body))
                }
            }
        }));
    let addr = env("MM_STATUS_ADDR").unwrap_or_else(|| "0.0.0.0:8080".into());
    let listener = tokio::net::TcpListener::bind(&addr).await.with_context(|| format!("binding {addr}"))?;
    tracing::info!("status on http://{addr}/v1/mm/status");

    // systemd and `docker stop` send SIGTERM; a terminal sends SIGINT.
    let mut terminate = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())?;
    tokio::select! {
        result = axum::serve(listener, app) => result?,
        _ = working => {}
        _ = tokio::signal::ctrl_c() => tracing::info!("interrupted; quotes expire on their own within 60 s"),
        _ = terminate.recv() => tracing::info!("terminated; quotes expire on their own within 60 s"),
    }
    Ok(())
}
