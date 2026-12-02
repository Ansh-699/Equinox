//! Price reporter for markets with no Pyth feed (pre-IPO perps). Every second
//! it reads the market's L1 oracle snapshot and PreStocks' prices, and posts a
//! new price (opcode 67) when the snapshot is getting old or the price moved.
//!
//! The index is the PreStocks token's on-chain price (what holders trade), kept
//! within ±50% of PreStocks' mark for the private company. The program caps
//! each post at 0.5% + 0.1% per elapsed second (≤ 10%), so a large move is
//! walked in over a few posts rather than jumped.
//!
//! An `index` market reads the Equinox Index service (`services/index`) instead:
//! one price from every issuer's token, with its own `asOf`. The reporter stops
//! posting while that index is degraded or older than its limit, rather than
//! stamping old data with a fresh publish time.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use anyhow::{anyhow, bail, Context, Result};
use serde_json::Value;
use equinox::instruction::REPORT_PRICE_V3;
use equinox::oracle_snapshot::{OFFSET_AUTHENTICATED, OFFSET_PRICE, OFFSET_PUBLISH_TIMESTAMP};
use tokio::sync::Mutex;

use crate::maker::{now_ms, Status};
use crate::rpc::Rpc;
use crate::solana::{b58, sign_transaction, AccountMeta, Instruction, Keypair, Pubkey};

const PRESTOCKS_API: &str = "https://prestocks.com/api/prestocks";
/// Post when the snapshot is this old: orders accept prices up to 10 s old.
const POST_WHEN_AGE_S: u64 = 4;
/// ...or when the target moved more than this (bps).
const POST_WHEN_MOVED_BPS: i128 = 20;
/// One PreStocks request serves every market; it is asked at most this often
/// (successful or not): their prices move slowly and the API rate-limits.
const API_EVERY: Duration = Duration::from_secs(15);
const REPORT_EVERY: Duration = Duration::from_secs(4);
/// PreStocks intermittently omits `tokenPrice` (about 1 list in 10, sometimes for minutes).
/// Falling back to the mark each time swung OPENAI-PERP between ~1075 and ~1490 all day,
/// so a recently seen token price is reused; only a lasting absence falls back to the mark.
const TOKEN_PRICE_HOLD: Duration = Duration::from_secs(30 * 60);

/// The token price to use: a fresh one (remembered), else one seen within `TOKEN_PRICE_HOLD`.
pub fn held_token_price(seen: &mut HashMap<String, (Instant, f64)>, token: &str, fresh: Option<f64>, now: Instant) -> Option<f64> {
    match fresh.filter(|price| price.is_finite() && *price > 0.0) {
        Some(price) => {
            seen.insert(token.to_string(), (now, price));
            Some(price)
        }
        None => seen.get(token).filter(|(at, _)| now.saturating_duration_since(*at) <= TOKEN_PRICE_HOLD).map(|(_, price)| *price),
    }
}

/// PreStocks' price list, shared by every reporter.
#[derive(Default)]
pub struct PreStocksFeed {
    last: Mutex<Option<(Instant, Option<Value>)>>,
    token_prices: Mutex<HashMap<String, (Instant, f64)>>,
    http: reqwest::Client,
}

impl PreStocksFeed {
    /// (mark, token price) for `token`, from a list at most `API_EVERY` old.
    async fn prices(&self, token: &str) -> Result<(f64, Option<f64>)> {
        let mut last = self.last.lock().await;
        if last.as_ref().is_none_or(|(at, _)| at.elapsed() > API_EVERY) {
            let fetched = async { self.http.get(PRESTOCKS_API).header("accept", "application/json").timeout(Duration::from_secs(10)).send().await?.error_for_status()?.json::<Value>().await }.await;
            // Keep the previous list on failure: stale by seconds beats hammering the API.
            let previous = last.take().and_then(|(_, rows)| rows);
            *last = Some((Instant::now(), fetched.ok().or(previous)));
        }
        let rows = last.as_ref().and_then(|(_, rows)| rows.as_ref()).ok_or_else(|| anyhow!("PreStocks API unavailable"))?;
        let row = rows.as_array().into_iter().flatten().find(|r| r["symbol"].as_str() == Some(token)).ok_or_else(|| anyhow!("PreStocks has no {token}"))?;
        let mark = row["markPrice"].as_f64().filter(|m| *m > 0.0).ok_or_else(|| anyhow!("PreStocks {token} has no mark price"))?;
        let token_price = held_token_price(&mut *self.token_prices.lock().await, token, row["tokenPrice"].as_f64(), Instant::now());
        Ok((mark, token_price))
    }
}

#[derive(Clone, Default, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ReporterStatus {
    pub key: String,
    pub source: String,
    /// When the source's data is from (index markets: the oldest issuer used), unix seconds.
    pub source_as_of: Option<u64>,
    pub source_age_s: Option<u64>,
    /// The index's own spread (USD); the chain gets it clamped under 1% of the price.
    pub index_spread: Option<f64>,
    /// Why nothing is being posted right now (degraded or stale source); `None` while posting.
    pub stopped: Option<String>,
    /// Age of the price on chain when last read.
    pub onchain_age_s: Option<u64>,
    /// PreStocks' reference price for the private company.
    pub mark_price: Option<f64>,
    /// The PreStocks token's on-chain price.
    pub token_price: Option<f64>,
    /// Token over mark, percent.
    pub premium_pct: Option<f64>,
    /// What the source says the price should be; posts walk toward it under the program's move cap.
    pub target_price: Option<f64>,
    /// Last price posted on chain.
    pub last_price: Option<f64>,
    /// When the last post was sent (an attempt).
    pub last_posted_at: Option<u64>,
    pub posts: u64,
    /// When a post was last seen on chain (the snapshot carried its publish time), and its signature.
    pub last_landed_at: Option<u64>,
    pub last_landed_signature: Option<String>,
    pub landed_posts: u64,
    pub errors: u64,
    pub last_error: Option<String>,
}

/// Where a reporter-priced market's price comes from.
#[derive(Clone, Debug)]
pub enum PriceSource {
    /// A PreStocks pre-IPO token: its on-chain price, within ±50% of PreStocks' mark.
    PreStocks { token: String },
    /// A token launched on Meteora DBC that graduated to a DAMM v2 pool (USDC
    /// quoted): the pool's price for `lot` tokens (launched tokens trade far
    /// below a cent, under the perps' 5-decimal price scale).
    MeteoraPool { pool: Pubkey, lot: f64 },
    /// The Equinox Index service: `GET {url}/v1/index/{symbol}`, refused when
    /// degraded or when its `asOf` is more than `max_age_s` old.
    Index { symbol: String, url: String, max_age_s: u64 },
}

/// A market's `oracle` block from the deployment JSON; `None` for Pyth markets (not reported here).
pub fn price_source(oracle: &Value, index_url: &str, index_max_age_s: u64) -> Result<Option<PriceSource>> {
    Ok(match oracle["kind"].as_str() {
        Some("prestocks") => oracle["token"].as_str().map(|token| PriceSource::PreStocks { token: token.to_string() }),
        Some("meteora") => Some(PriceSource::MeteoraPool { pool: crate::solana::pubkey(oracle["pool"].as_str().ok_or_else(|| anyhow!("meteora oracle needs a pool"))?)?, lot: oracle["lot"].as_f64().unwrap_or(1_000_000.0) }),
        Some("index") => Some(PriceSource::Index {
            symbol: oracle["symbol"].as_str().ok_or_else(|| anyhow!("index oracle needs a symbol"))?.to_string(),
            url: oracle["url"].as_str().unwrap_or(index_url).trim_end_matches('/').to_string(),
            max_age_s: oracle["maxAgeS"].as_u64().unwrap_or(index_max_age_s),
        }),
        _ => None,
    })
}

/// The fields of `GET /v1/index/:symbol` the reporter relies on.
#[derive(Clone, Debug, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct IndexReading {
    pub price: Option<f64>,
    #[serde(default)]
    pub confidence: f64,
    #[serde(default)]
    pub spread: f64,
    pub as_of: Option<u64>,
    pub degraded: bool,
    #[serde(default)]
    pub reasons: Vec<String>,
}

/// (price, confidence) in USD to post, or why not to post at all.
pub fn index_target(reading: &IndexReading, now_s: u64, max_age_s: u64) -> Result<(f64, f64)> {
    if reading.degraded {
        bail!("index degraded: {}", reading.reasons.join("; "));
    }
    let as_of = reading.as_of.ok_or_else(|| anyhow!("index has no asOf"))?;
    let age = now_s.saturating_sub(as_of);
    if age > max_age_s {
        bail!("index is {age} s old (limit {max_age_s} s)");
    }
    let price = reading.price.filter(|p| p.is_finite() && *p > 0.0).ok_or_else(|| anyhow!("index has no price"))?;
    Ok((price, reading.confidence.max(0.0)))
}

/// Confidence (price units) the program accepts: at most 0.9% of the posted price (it refuses above 1%).
pub fn chain_confidence(price: i64, confidence: u64) -> u64 {
    confidence.min(price.unsigned_abs() * 9 / 1_000)
}

/// A post landed once the on-chain snapshot carries its publish time (or a later one of ours).
pub fn landed(pending_publish: Option<u64>, snapshot_publish: u64) -> bool {
    pending_publish.is_some_and(|publish| snapshot_publish >= publish)
}

/// DAMM v2 pool: `sqrt_price` (Q64.64 of quote per base) sits at byte 456 of the
/// account, after the fee struct, both mints and vaults, liquidity and fee counters.
const DAMM_V2_SQRT_PRICE_OFFSET: usize = 456;

/// Quote (USDC) per base token from a DAMM v2 pool account, both 6 decimals.
pub fn damm_v2_price(pool: &[u8]) -> Option<f64> {
    let bytes: [u8; 16] = pool.get(DAMM_V2_SQRT_PRICE_OFFSET..DAMM_V2_SQRT_PRICE_OFFSET + 16)?.try_into().ok()?;
    let sqrt = u128::from_le_bytes(bytes) as f64 / 18_446_744_073_709_551_616.0;
    (sqrt > 0.0).then_some(sqrt * sqrt)
}

/// Largest move (bps) the program accepts after `elapsed_s` seconds, less a margin.
pub fn allowed_move_bps(elapsed_s: u64) -> i128 {
    i128::from(elapsed_s.saturating_mul(10).saturating_add(50).min(1_000)) - 5
}

/// Wait before the next check: a full interval after a post, else only until the snapshot is due.
/// Sleeping the full interval after a skip let it reach ~10 s (4 s + 4 s + confirmation),
/// past the 8 s the terminal accepts, so deposits and orders failed as "price is stale".
pub fn next_check(posted: bool, age_s: u64) -> Duration {
    if posted { REPORT_EVERY } else { Duration::from_secs(POST_WHEN_AGE_S.saturating_sub(age_s).max(1)) }
}

/// The index: token price kept within ±50% of the mark (mark alone when there is no token price).
pub fn index_usd(mark: f64, token: Option<f64>) -> f64 {
    token.filter(|t| t.is_finite() && *t > 0.0).map_or(mark, |t| t.clamp(mark * 0.5, mark * 1.5))
}

/// The next price to post: `target`, stepped no further than the program allows from `previous`.
pub fn next_price(previous: i64, target: i64, elapsed_s: u64) -> i64 {
    if previous <= 0 {
        return target;
    }
    let band = i128::from(previous) * allowed_move_bps(elapsed_s) / 10_000;
    i128::from(target).clamp(i128::from(previous) - band, i128::from(previous) + band) as i64
}

/// What one pass learned, kept for the status even when the pass fails.
#[derive(Default)]
struct Seen {
    onchain_age_s: Option<u64>,
    landed: Option<String>,
    source_as_of: Option<u64>,
    index_spread: Option<f64>,
    stopped: Option<String>,
}

pub struct Reporter {
    l1: Rpc,
    /// Sends go to a separate endpoint: a keyed RPC's free tier rate-limits sendTransaction.
    sender: Rpc,
    history: Arc<crate::candles::PriceHistory>,
    feed: Arc<PreStocksFeed>,
    http: reqwest::Client,
    key: Keypair,
    program: Pubkey,
    core: Pubkey,
    snapshot: Pubkey,
    source: PriceSource,
    symbol: String,
    status: Arc<Mutex<Status>>,
}

impl Reporter {
    #[allow(clippy::too_many_arguments)]
    pub fn new(l1_url: &str, send_url: &str, feed: Arc<PreStocksFeed>, history: Arc<crate::candles::PriceHistory>, key: Keypair, program: Pubkey, core: Pubkey, snapshot: Pubkey, source: PriceSource, symbol: String, status: Arc<Mutex<Status>>) -> Result<Self> {
        Ok(Self { l1: Rpc::new(l1_url)?, sender: Rpc::new(send_url)?.with_fallback(l1_url), history, feed, http: reqwest::Client::builder().timeout(Duration::from_secs(5)).build()?, key, program, core, snapshot, source, symbol, status })
    }

    /// `offset` staggers several reporters so their posts do not land together.
    pub async fn run(self: Arc<Self>, offset: Duration) {
        tokio::time::sleep(offset).await;
        self.status.lock().await.market(&self.symbol).reporter = Some(ReporterStatus { key: b58(&self.key.pubkey()), source: match &self.source {
            PriceSource::PreStocks { token } => format!("PreStocks {token}"),
            PriceSource::MeteoraPool { pool, lot } => format!("Meteora DAMM v2 {} × {lot}", b58(pool)),
            PriceSource::Index { symbol, url, .. } => format!("Equinox Index {symbol} ({url})"),
        }, ..ReporterStatus::default() });
        // (publish time, signature) of the last post not yet seen on chain.
        let mut pending: Option<(u64, String)> = None;
        let mut blockhash: Option<(Instant, [u8; 32])> = None;
        let mut retry_delay = REPORT_EVERY;
        loop {
            let mut seen = Seen::default();
            let result = async {
                // The chain first: it tells whether the last post landed, even when the source is down.
                let snapshot = self.l1.account(&self.snapshot).await?.ok_or_else(|| anyhow!("oracle snapshot missing"))?;
                let previous = i64::from_le_bytes(snapshot[OFFSET_PRICE..OFFSET_PRICE + 8].try_into()?);
                let previous_publish = u64::from_le_bytes(snapshot[OFFSET_PUBLISH_TIMESTAMP..OFFSET_PUBLISH_TIMESTAMP + 8].try_into()?);
                let previous = if snapshot[OFFSET_AUTHENTICATED] == 1 { previous } else { 0 };
                let now_s = now_ms() / 1_000;
                seen.onchain_age_s = Some(now_s.saturating_sub(previous_publish));
                if landed(pending.as_ref().map(|(publish, _)| *publish), previous_publish) {
                    seen.landed = pending.take().map(|(_, signature)| signature);
                }
                let (mark, token, confidence) = match &self.source {
                    PriceSource::PreStocks { token } => {
                        let (mark, token) = self.feed.prices(token).await.context("PreStocks API")?;
                        (mark, token, None)
                    }
                    PriceSource::MeteoraPool { pool, lot } => {
                        let bytes = self.l1.account(pool).await?.ok_or_else(|| anyhow!("Meteora pool missing"))?;
                        let price = damm_v2_price(&bytes).ok_or_else(|| anyhow!("Meteora pool has no price"))? * lot;
                        (price, Some(price), None)
                    }
                    PriceSource::Index { symbol, url, max_age_s } => {
                        let reading = async { self.http.get(format!("{url}/v1/index/{symbol}")).send().await?.error_for_status()?.json::<IndexReading>().await }
                            .await
                            .inspect_err(|e| seen.stopped = Some(format!("index unreachable: {e}")))
                            .context("Equinox Index")?;
                        seen.source_as_of = reading.as_of;
                        seen.index_spread = Some(reading.spread);
                        let (price, confidence) = index_target(&reading, now_s, *max_age_s).inspect_err(|e| seen.stopped = Some(format!("{e:#}")))?;
                        (price, None, Some(confidence))
                    }
                };
                let target = (index_usd(mark, token) * 1e5).round() as i64;
                // Devnet's clock trails wall time by 1-2 s; the program rejects prices from its future.
                let publish = now_s.saturating_sub(1).max(previous_publish + 1);
                let moved = previous > 0 && (i128::from(target) - i128::from(previous)).abs() * 10_000 > i128::from(previous) * POST_WHEN_MOVED_BPS;
                let posted = if previous == 0 || now_s.saturating_sub(previous_publish) >= POST_WHEN_AGE_S || moved {
                    let price = next_price(previous, target, publish.saturating_sub(previous_publish));
                    if blockhash.as_ref().is_none_or(|(at, _)| at.elapsed() > Duration::from_secs(20)) {
                        blockhash = Some((Instant::now(), self.l1.latest_blockhash().await?));
                    }
                    let mut data = vec![REPORT_PRICE_V3];
                    data.extend_from_slice(&price.to_le_bytes());
                    let confidence = match confidence {
                        Some(usd) => chain_confidence(price, (usd * 1e5).round() as u64),
                        None => price.unsigned_abs() / 200, // ±0.5%
                    };
                    data.extend_from_slice(&confidence.to_le_bytes());
                    data.extend_from_slice(&publish.to_le_bytes());
                    let ix = Instruction {
                        program_id: self.program,
                        accounts: vec![
                            AccountMeta { pubkey: self.snapshot, is_signer: false, is_writable: true },
                            AccountMeta { pubkey: self.core, is_signer: false, is_writable: false },
                            AccountMeta { pubkey: self.key.pubkey(), is_signer: true, is_writable: true },
                        ],
                        data,
                    };
                    let (wire, signature) = sign_transaction(&self.key, &[ix], &blockhash.as_ref().expect("set above").1)?;
                    self.sender.send_transaction(&wire).await?;
                    pending = Some((publish, b58(&signature)));
                    Some(price)
                } else {
                    None
                };
                Ok::<_, anyhow::Error>((mark, token, posted, now_s.saturating_sub(previous_publish), target))
            }
            .await;
            let mut status = self.status.lock().await;
            let Some(reporter) = status.market(&self.symbol).reporter.as_mut() else { continue };
            let now = now_ms();
            reporter.onchain_age_s = seen.onchain_age_s.or(reporter.onchain_age_s);
            if let Some(signature) = seen.landed {
                reporter.landed_posts += 1;
                reporter.last_landed_at = Some(now);
                reporter.last_landed_signature = Some(signature);
            }
            if matches!(self.source, PriceSource::Index { .. }) {
                reporter.source_as_of = seen.source_as_of;
                reporter.source_age_s = seen.source_as_of.map(|as_of| (now / 1_000).saturating_sub(as_of));
                reporter.index_spread = seen.index_spread;
                reporter.stopped = seen.stopped;
            }
            match result {
                Ok((mark, token, posted, age_s, target)) => {
                    retry_delay = next_check(posted.is_some(), age_s);
                    reporter.target_price = Some(target as f64 / 1e5);
                    reporter.mark_price = Some(mark);
                    reporter.token_price = token;
                    reporter.premium_pct = token.map(|t| ((t / mark - 1.0) * 1_000.0).round() / 10.0);
                    if let Some(price) = posted {
                        let history = self.history.clone();
                        let symbol = self.symbol.clone();
                        tokio::spawn(async move { history.record(&symbol, now_ms() / 1_000, price as f64 / 1e5).await });
                        reporter.posts += 1;
                        reporter.last_price = Some(price as f64 / 1e5);
                        reporter.last_posted_at = Some(now_ms());
                    }
                }
                Err(error) => {
                    retry_delay = (retry_delay * 2).min(Duration::from_secs(60));
                    reporter.errors += 1;
                    reporter.last_error = Some(format!("{error:#}").chars().take(300).collect());
                    blockhash = None;
                    tracing::warn!(market = %self.symbol, "reporter: {error:#}");
                }
            }
            drop(status);
            tokio::time::sleep(retry_delay).await;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_every_oracle_kind() {
        let parse = |v: Value| price_source(&v, "http://127.0.0.1:8787", 600);
        assert!(matches!(parse(serde_json::json!({ "kind": "prestocks", "token": "OPENAI" })).unwrap(), Some(PriceSource::PreStocks { token }) if token == "OPENAI"));
        assert!(matches!(parse(serde_json::json!({ "kind": "meteora", "pool": "11111111111111111111111111111111" })).unwrap(), Some(PriceSource::MeteoraPool { lot, .. }) if lot == 1_000_000.0));
        match parse(serde_json::json!({ "kind": "index", "symbol": "SPACEX" })).unwrap() {
            Some(PriceSource::Index { symbol, url, max_age_s }) => assert_eq!((symbol.as_str(), url.as_str(), max_age_s), ("SPACEX", "http://127.0.0.1:8787", 600)),
            other => panic!("{other:?}"),
        }
        match parse(serde_json::json!({ "kind": "index", "symbol": "SPACEX", "url": "https://index.example/", "maxAgeS": 120 })).unwrap() {
            Some(PriceSource::Index { url, max_age_s, .. }) => assert_eq!((url.as_str(), max_age_s), ("https://index.example", 120)),
            other => panic!("{other:?}"),
        }
        assert!(parse(serde_json::json!({ "kind": "index" })).is_err());
        assert!(parse(serde_json::json!({ "kind": "pyth", "feedId": 1435 })).unwrap().is_none());
    }

    fn reading(degraded: bool, as_of: Option<u64>) -> IndexReading {
        IndexReading { price: Some(139.7), confidence: 0.13, spread: 0.13, as_of, degraded, reasons: if degraded { vec!["quorum: 2 of 4 issuers".into()] } else { vec![] } }
    }

    #[test]
    fn the_index_is_posted_only_while_healthy_and_fresh() {
        let now = 1_796_240_000;
        assert_eq!(index_target(&reading(false, Some(now - 120)), now, 600).unwrap(), (139.7, 0.13));
        // Degraded: stop, whatever the age.
        assert!(index_target(&reading(true, Some(now)), now, 600).unwrap_err().to_string().contains("quorum"));
        // Older than the limit: stop; never re-stamp old data as fresh.
        assert!(index_target(&reading(false, Some(now - 601)), now, 600).unwrap_err().to_string().contains("601 s old"));
        assert!(index_target(&reading(false, None), now, 600).is_err());
        assert!(index_target(&IndexReading { price: None, ..reading(false, Some(now)) }, now, 600).is_err());
        assert!(index_target(&IndexReading { price: Some(f64::NAN), ..reading(false, Some(now)) }, now, 600).is_err());
    }

    #[test]
    fn index_confidence_stays_under_the_program_limit() {
        // The program refuses confidence above 1% of the posted price.
        assert_eq!(chain_confidence(13_970_000, 13_000), 13_000);
        assert_eq!(chain_confidence(86_176_746, 14_400_000), 775_590); // OpenAI's real spread, clamped to 0.9%
        assert!(chain_confidence(86_176_746, u64::MAX) <= 86_176_746 / 100);
        assert_eq!(chain_confidence(0, 5), 0);
    }

    #[test]
    fn a_post_lands_when_the_snapshot_carries_its_timestamp() {
        assert!(!landed(Some(1_000), 999));
        assert!(landed(Some(1_000), 1_000));
        assert!(landed(Some(1_000), 1_004)); // a later post of ours landed after it
        assert!(!landed(None, 1_004));
    }

    #[test]
    fn the_next_check_lands_when_the_snapshot_is_due() {
        assert_eq!(next_check(true, 0), REPORT_EVERY);
        assert_eq!(next_check(false, 3), Duration::from_secs(1));
        assert_eq!(next_check(false, 1), Duration::from_secs(3));
        assert_eq!(next_check(false, 9), Duration::from_secs(1));
    }

    #[test]
    fn a_missing_token_price_is_held_then_expires() {
        let (mut seen, start) = (HashMap::new(), Instant::now());
        assert_eq!(held_token_price(&mut seen, "OPENAI", Some(1470.0), start), Some(1470.0));
        // PreStocks drops the field for a list or two: keep the token price, not the mark.
        assert_eq!(held_token_price(&mut seen, "OPENAI", None, start + Duration::from_secs(60)), Some(1470.0));
        assert_eq!(held_token_price(&mut seen, "OPENAI", Some(f64::NAN), start + Duration::from_secs(61)), Some(1470.0));
        // Other tokens are separate.
        assert_eq!(held_token_price(&mut seen, "ANTHROPIC", None, start), None);
        // Gone for longer than the hold: fall back to the mark.
        assert_eq!(held_token_price(&mut seen, "OPENAI", None, start + TOKEN_PRICE_HOLD + Duration::from_secs(1)), None);
    }

    #[test]
    fn reads_a_damm_v2_pool_price() {
        // The devnet graduation test pool: $2,000 market cap over 1e9 tokens.
        let mut pool = vec![0u8; 1_112];
        pool[456..472].copy_from_slice(&26_087_635_650_665_564u128.to_le_bytes());
        let price = damm_v2_price(&pool).unwrap();
        assert!((price - 2e-6).abs() < 1e-12, "{price}");
        assert_eq!(damm_v2_price(&[0u8; 100]), None);
    }

    #[test]
    fn index_follows_the_token_within_half_the_mark() {
        assert_eq!(index_usd(100.0, Some(120.0)), 120.0);
        assert_eq!(index_usd(100.0, Some(400.0)), 150.0);
        assert_eq!(index_usd(100.0, Some(10.0)), 50.0);
        assert_eq!(index_usd(100.0, None), 100.0);
    }

    #[test]
    fn a_big_move_is_walked_in_within_the_program_bound() {
        // One second: 0.6% allowed (less the margin) → 0.55%.
        assert_eq!(next_price(100_000_000, 200_000_000, 1), 100_550_000);
        assert_eq!(next_price(100_000_000, 99_000_000, 1), 99_450_000);
        // Small moves pass through untouched; the first price is taken as is.
        assert_eq!(next_price(100_000_000, 100_100_000, 5), 100_100_000);
        assert_eq!(next_price(0, 137_974_000, 0), 137_974_000);
        // Never more than 10% at once.
        assert_eq!(next_price(100_000_000, 300_000_000, 3_600), 109_950_000);
    }
}
