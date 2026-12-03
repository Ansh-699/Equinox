//! The hand-rolled MagicBlock encodings in `src/magicblock.rs`, byte for
//! byte against the official crates' own serialisation.

use dlp_api as dlp;
use equinox_v2::{
    magicblock::*,
    state::{DELEGATION_PROGRAM_ID, MARKET_SEED, USER_SEED},
};
use magic::args::{
    ActionArgs, BaseActionArgs, CommitTypeArgs, MagicIntentBundleArgs, ShortAccountMeta,
};
use magic::instruction::MagicBlockInstruction;
use magicblock_magic_program_api as magic;
use solana_address::Address;

fn pk(address: &Address) -> magic::Pubkey {
    magic::Pubkey::new_from_array(address.to_bytes())
}

#[test]
fn program_ids_match_the_official_crates() {
    assert_eq!(MAGIC_PROGRAM_ID.to_bytes(), magic::id().to_bytes());
    assert_eq!(
        MAGIC_CONTEXT_ID.to_bytes(),
        magic::MAGIC_CONTEXT_PUBKEY.to_bytes()
    );
    assert_eq!(
        EPHEMERAL_VAULT_ID.to_bytes(),
        magic::EPHEMERAL_VAULT_PUBKEY.to_bytes()
    );
    assert_eq!(DELEGATION_PROGRAM_ID.to_bytes(), dlp::id().to_bytes());
}

#[test]
fn fee_vault_and_escrow_pdas_match() {
    let validator = [9u8; 32];
    let ours = fee_vault_address(&validator);
    let theirs = dlp::pda::magic_fee_vault_pda_from_validator(
        &dlp::compat::Pubkey::new_from_array(validator),
    );
    assert_eq!(ours.to_bytes(), theirs.to_bytes());

    let authority = Address::new_from_array([4; 32]);
    let (ours, _) = Address::find_program_address(
        &[ESCROW_TAG, authority.as_ref(), &[ACTION_ESCROW_INDEX]],
        &DELEGATION_PROGRAM_ID,
    );
    let theirs = dlp::pda::ephemeral_balance_pda_from_payer(
        &dlp::compat::Pubkey::new_from_array(authority.to_bytes()),
        ACTION_ESCROW_INDEX,
    );
    assert_eq!(ours.to_bytes(), theirs.to_bytes());
}

#[test]
fn delegate_data_matches_borsh_delegate_args() {
    use dlp::compat::borsh::BorshSerialize;
    let validator = Address::new_from_array([9; 32]);
    let owner = [7u8; 32];
    for seeds in [
        vec![USER_SEED, &owner[..]],
        vec![MARKET_SEED, &3u16.to_le_bytes()[..]],
    ] {
        let mut out = [0u8; DELEGATE_DATA_MAX];
        let len = encode_delegate_data(&seeds, &validator, &mut out).unwrap();
        let mut expected = 0u64.to_le_bytes().to_vec();
        dlp::args::DelegateArgs {
            commit_frequency_ms: COMMIT_FREQUENCY_MS,
            seeds: seeds.iter().map(|s| s.to_vec()).collect(),
            validator: Some(dlp::compat::Pubkey::new_from_array(validator.to_bytes())),
        }
        .serialize(&mut expected)
        .unwrap();
        assert_eq!(&out[..len], expected.as_slice());
    }
}

#[test]
fn commit_data_matches_bincode_intent_bundle() {
    for index in [0u8, 3] {
        let expected = bincode::serialize(&MagicBlockInstruction::ScheduleIntentBundle(
            MagicIntentBundleArgs {
                commit: Some(CommitTypeArgs::Standalone(vec![index])),
                ..Default::default()
            },
        ))
        .unwrap();
        assert_eq!(encode_commit(index).as_slice(), expected.as_slice());
    }
}

#[test]
fn commit_with_action_matches_bincode_intent_bundle() {
    let destination = Address::new_from_array([1; 32]);
    let a = Address::new_from_array([2; 32]);
    let b = Address::new_from_array([3; 32]);
    let data = [18u8];
    let mut out = [0u8; ACTION_COMMIT_DATA_MAX];
    let len = encode_commit_with_action(&destination, &data, &[(&a, false), (&b, true)], &mut out)
        .unwrap();
    let expected = bincode::serialize(&MagicBlockInstruction::ScheduleIntentBundle(
        MagicIntentBundleArgs {
            commit: Some(CommitTypeArgs::WithBaseActions {
                committed_accounts: vec![3],
                base_actions: vec![BaseActionArgs {
                    args: ActionArgs {
                        escrow_index: ACTION_ESCROW_INDEX,
                        data: data.to_vec(),
                    },
                    compute_units: ACTION_COMPUTE_UNITS,
                    escrow_authority: 0,
                    destination_program: pk(&destination),
                    accounts: vec![
                        ShortAccountMeta {
                            pubkey: pk(&a),
                            is_writable: false,
                        },
                        ShortAccountMeta {
                            pubkey: pk(&b),
                            is_writable: true,
                        },
                    ],
                }],
            }),
            ..Default::default()
        },
    ))
    .unwrap();
    assert_eq!(&out[..len], expected.as_slice());
}

#[test]
fn create_ephemeral_matches_bincode() {
    let expected =
        bincode::serialize(&MagicBlockInstruction::CreateEphemeralAccount { data_len: 10_184 })
            .unwrap();
    assert_eq!(
        encode_create_ephemeral(10_184).as_slice(),
        expected.as_slice()
    );
}

#[test]
fn commit_and_undelegate_matches_bincode_intent_bundle() {
    use magic::args::{CommitAndUndelegateArgs, UndelegateTypeArgs};
    for (count, indices) in [(1u8, vec![3u8]), (2, vec![3, 4])] {
        let expected = bincode::serialize(&MagicBlockInstruction::ScheduleIntentBundle(
            MagicIntentBundleArgs {
                commit_and_undelegate: Some(CommitAndUndelegateArgs {
                    commit_type: CommitTypeArgs::Standalone(indices),
                    undelegate_type: UndelegateTypeArgs::Standalone,
                }),
                ..Default::default()
            },
        ))
        .unwrap();
        let (data, len) = encode_commit_and_undelegate(count).unwrap();
        assert_eq!(&data[..len], expected.as_slice());
    }
    assert!(encode_commit_and_undelegate(0).is_err() && encode_commit_and_undelegate(3).is_err());
}

#[test]
fn close_ephemeral_matches_bincode() {
    let expected = bincode::serialize(&MagicBlockInstruction::CloseEphemeralAccount).unwrap();
    assert_eq!(encode_close_ephemeral().as_slice(), expected.as_slice());
}

#[test]
fn undelegate_callback_constants_match_the_delegation_program() {
    assert_eq!(
        EXTERNAL_UNDELEGATE_DISCRIMINATOR,
        dlp::consts::EXTERNAL_UNDELEGATE_DISCRIMINATOR
    );
    assert_eq!(UNDELEGATE_BUFFER_TAG, dlp::pda::UNDELEGATE_BUFFER_TAG);
}

#[test]
fn seeds_parse_from_borsh_and_reject_anything_else() {
    let borsh = |seeds: Vec<Vec<u8>>| {
        use dlp::compat::borsh::BorshSerialize;
        let mut out = vec![];
        seeds.serialize(&mut out).unwrap();
        out
    };
    let owner = [7u8; 32];
    let payload = borsh(vec![USER_SEED.to_vec(), owner.to_vec()]);
    let mut out: [&[u8]; 4] = [&[]; 4];
    assert_eq!(parse_seeds(&payload, &mut out).unwrap(), 2);
    assert_eq!((out[0], out[1]), (USER_SEED, &owner[..]));
    // Trailing bytes, no seeds, too many, too long, or truncated.
    let mut trailing = payload.clone();
    trailing.push(0);
    for bad in [
        trailing,
        borsh(vec![]),
        borsh(vec![vec![1u8]; 5]),
        borsh(vec![vec![1u8; 33]]),
        payload[..payload.len() - 1].to_vec(),
    ] {
        let mut scratch: [&[u8]; 4] = [&[]; 4];
        assert!(parse_seeds(&bad, &mut scratch).is_err());
    }
}
