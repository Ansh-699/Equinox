#![cfg(feature = "runtime-tests")]
//! Price board posts: move cap, staleness, confidence, reporters.

mod common;
use common::*;

#[test]
fn reporter_posts_and_the_board_tracks_sequence_and_risk() {
    let mut env = Env::new();
    let m = env.list_market();
    env.post_price(&m, 1_000_000);
    let slot = env.get::<PriceBoard>(&board()).slots[0];
    assert_eq!(
        (slot.price, slot.publish_time, slot.sequence),
        (1_000_000, env.now, 1)
    );
    assert_eq!((slot.initial_margin_bps, slot.max_leverage), (1_000, 10));
}

#[test]
fn move_cap_staleness_and_confidence_are_enforced() {
    let mut env = Env::new();
    let m = env.list_market();
    env.post_price(&m, 1_000_000);
    let t = env.now + 1;
    env.set_time(t);
    // One second allows 0.6%.
    assert_err(
        env.post_price_at(&m, 1_006_100, 0, t),
        Error::PriceMoveTooLarge,
    );
    env.post_price_at(&m, 1_006_000, 0, t).unwrap();
    // Same publish time again, and a time too far ahead.
    assert_err(env.post_price_at(&m, 1_006_000, 0, t), Error::StalePrice);
    assert_err(
        env.post_price_at(&m, 1_006_000, 0, t + 3),
        Error::StalePrice,
    );
    // Confidence above 1% of price.
    assert_err(
        env.post_price_at(&m, 1_006_000, 10_061, t + 1),
        Error::ConfidenceTooWide,
    );
    env.post_price_at(&m, 1_006_000, 10_060, t + 1).unwrap();
    assert_err(env.post_price_at(&m, -5, 0, t + 2), Error::InvalidPrice);
}

#[test]
fn only_reporters_post() {
    let mut env = Env::new();
    let m = env.list_market();
    let outsider = Keypair::new();
    env.svm.airdrop(&outsider.pubkey(), 1_000_000_000).unwrap();
    let mut data = vec![POST_PRICE];
    data.extend_from_slice(&1_000_000i64.to_le_bytes());
    data.extend_from_slice(&0u64.to_le_bytes());
    data.extend_from_slice(&env.now.to_le_bytes());
    let result = env.send(
        ix(
            data,
            vec![rs(outsider.pubkey()), r(exchange()), w(board()), r(m)],
        ),
        &[&outsider],
    );
    assert_err(result, Error::Unauthorized);
}
