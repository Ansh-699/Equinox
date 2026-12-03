#![cfg(feature = "runtime-tests")]
//! The insurance fund and the LP vault are ordinary cross-margin accounts
//! whose owner key nobody can sign for.

mod common;
use common::*;

#[test]
fn only_the_admin_opens_funds_and_nobody_can_withdraw_from_them() {
    let mut env = Env::new();
    let owner = fund_owner(FUND_INSURANCE, &ID);
    let outsider = env.trader(0);
    let key = outsider.pubkey();
    let open = |kind: u8| {
        ix(
            vec![OPEN_FUND, kind],
            vec![
                ws(key),
                r(exchange()),
                w(receipt(&owner)),
                w(user(&owner)),
                w(ticket(&owner)),
                r(SYSTEM),
            ],
        )
    };
    assert_err(
        env.send(open(FUND_INSURANCE), &[&outsider]),
        Error::Unauthorized,
    );
    let a = env.admin.pubkey();
    let mut bad_kind = open(FUND_INSURANCE);
    bad_kind.data[1] = 2;
    bad_kind.accounts[0] = ws(a);
    assert_err(env.send_admin(bad_kind), Error::InvalidInstruction);

    let insurance = env.open_fund(FUND_INSURANCE);
    let lp = env.open_fund(FUND_LP_VAULT);
    assert_ne!(insurance, lp);
    for fund in [insurance, lp] {
        let account = env.get::<UserAccount>(&user(&fund));
        assert_eq!(account.owner, fund.to_bytes());
        assert!(account.positions.iter().all(|p| p.market == NO_MARKET));
        // Off-curve owner: no keypair exists, so no wallet signature can
        // ever authorise a withdrawal from it.
        assert!(!fund.is_on_curve());
    }
    assert!(
        env.open_fund_again(FUND_INSURANCE).is_err(),
        "a fund opens once"
    );
}
