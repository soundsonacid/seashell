//! The vector-op gate: with `enable_vector_ops` off (SVM_VEC_DISABLE_VECTOR_OPS, read by the
//! vec-bench agave worktree's create_program_runtime_environment) a program that uses vector ops
//! must not run. Own test binary because it sets a process-wide environment variable.

use seashell::Seashell;
use solana_account::Account;
use solana_instruction::{AccountMeta, Instruction};
use solana_pubkey::Pubkey;

const DEFAULT_SO: &str = "/home/ubuntu/dev/svm-vec/programs/keccak-acct/target/deploy/keccak_acct.so";

#[test]
fn keccak_acct_rejected_without_vector_ops() {
    let path = std::env::var("KECCAK_ACCT_SO").unwrap_or_else(|_| DEFAULT_SO.to_string());
    let Ok(bytes) = std::fs::read(&path) else {
        eprintln!("{path} not built; skipping");
        return;
    };
    unsafe { std::env::set_var("SVM_VEC_DISABLE_VECTOR_OPS", "1") };

    let mut seashell = Seashell::new();
    seashell.enable_log_collector();
    let program_id = Pubkey::new_unique();
    let loaded = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        seashell.load_program_from_bytes(program_id, &bytes)
    }));
    if loaded.is_err() {
        println!("rejected at load");
        return;
    }

    let target = Pubkey::new_unique();
    seashell.set_account(
        target,
        Account { lamports: 10_000_000, data: vec![0; 200], owner: program_id, executable: false, rent_epoch: 0 },
    );
    let ixn = Instruction {
        program_id,
        accounts: vec![AccountMeta::new(target, false)],
        data: 1u64.to_le_bytes().to_vec(),
    };
    for (engine, result) in [
        ("jit", seashell.process_instruction(ixn.clone())),
        ("interpreter", seashell.profile_instruction(ixn)),
    ] {
        println!("{engine}: error {:?}, {} CU, logs {:?}", result.error, result.compute_units_consumed, seashell.logs());
        assert!(result.error.is_some(), "{engine}: vector program ran with vector ops disabled");
    }
}
