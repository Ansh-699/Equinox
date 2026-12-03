#![cfg(feature = "runtime-tests")]
//! Exchange setup, roles and pause flags against the built program.

mod common;
use common::*;

#[test]
fn init_creates_exchange_vault_and_singletons() {
    let env = Env::new();
    let state = env.get::<Exchange>(&exchange());
    assert_eq!(state.admin, env.admin.pubkey().to_bytes());
    assert_eq!(state.vault, vault().to_bytes());
    assert_eq!(state.collateral_mint, env.mint.to_bytes());
    assert_eq!(
        (state.taker_fee_bps, state.maker_fee_bps, state.validator),
        (TAKER_FEE_BPS, MAKER_FEE_BPS, [0; 32])
    );
    assert_eq!(env.token_balance(&vault()), 0);
    let vault_account = env.svm.get_account(&vault()).unwrap();
    assert_eq!(
        &vault_account.data[32..64],
        vault_authority().as_ref(),
        "vault token owner is the PDA"
    );
    assert_eq!(env.get::<Checkpoint>(&checkpoint()).complete_id, 0);
    assert_eq!(env.get::<PriceBoard>(&board()).disc, PriceBoard::DISC);
}

#[test]
fn init_exchange_twice_is_rejected() {
    let mut env = Env::new();
    assert_err(env.init_exchange([0; 32]), Error::AlreadyInitialized);
}

#[test]
fn only_admin_sets_roles_and_admin_can_hand_over() {
    let mut env = Env::new();
    let outsider = Keypair::new();
    env.svm.airdrop(&outsider.pubkey(), 1_000_000_000).unwrap();
    let mut data = vec![SET_ROLES];
    data.extend_from_slice(&[0; 32 * 5]);
    data.extend_from_slice(&[0; 4]);
    let result = env.send(
        ix(data, vec![rs(outsider.pubkey()), w(exchange())]),
        &[&outsider],
    );
    assert_err(result, Error::Unauthorized);

    let next = Keypair::new();
    env.set_roles(
        &next.pubkey().to_bytes(),
        &[1; 32],
        &[2; 32],
        &[3; 32],
        &[4; 32],
    )
    .unwrap();
    let state = env.get::<Exchange>(&exchange());
    assert_eq!(state.admin, next.pubkey().to_bytes());
    assert_eq!(
        (state.guardian, state.reporters, state.keeper),
        ([1; 32], [[2; 32], [3; 32]], [4; 32])
    );
    // The old admin is now an outsider.
    assert_err(
        env.set_roles(&[0; 32], &[0; 32], &[0; 32], &[0; 32], &[0; 32]),
        Error::Unauthorized,
    );
}

#[test]
fn guardian_can_only_add_pause_bits() {
    let mut env = Env::new();
    let guardian = Keypair::new();
    env.svm.airdrop(&guardian.pubkey(), 1_000_000_000).unwrap();
    let a = env.admin.pubkey().to_bytes();
    env.set_roles(&[0; 32], &guardian.pubkey().to_bytes(), &a, &[0; 32], &a)
        .unwrap();
    let pause = |env: &mut Env, signer: &Keypair, flags: u8| {
        env.send(
            ix(
                vec![SET_PAUSE, flags],
                vec![rs(signer.pubkey()), w(exchange())],
            ),
            &[signer],
        )
    };
    pause(&mut env, &guardian, PAUSE_DEPOSITS).unwrap();
    pause(&mut env, &guardian, 0).unwrap();
    assert_eq!(
        env.get::<Exchange>(&exchange()).pause,
        PAUSE_DEPOSITS,
        "guardian cannot clear"
    );
    let admin = env.admin.insecure_clone();
    pause(&mut env, &admin, PAUSE_WITHDRAWALS).unwrap();
    assert_eq!(
        env.get::<Exchange>(&exchange()).pause,
        PAUSE_WITHDRAWALS,
        "admin sets the exact flags"
    );
    let outsider = Keypair::new();
    env.svm.airdrop(&outsider.pubkey(), 1_000_000_000).unwrap();
    assert_err(
        pause(&mut env, &outsider, PAUSE_TRADING),
        Error::Unauthorized,
    );
}

#[test]
fn unknown_opcode_and_reserved_opcodes_are_rejected() {
    let mut env = Env::new();
    for tag in [32u8, 195, 255] {
        assert_err(
            env.send_admin(ix(vec![tag], vec![])),
            Error::InvalidInstruction,
        );
    }
}
