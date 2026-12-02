//! svm-vec vector ops through the agave bpf loader: svm-vec's programs/keccak-acct (pinocchio
//! entrypoint, vector Keccak-f[1600] k times on a 200-byte account) checked against the host
//! reference, under the JIT (process_instruction) and the interpreter (profile_instruction).
//!
//! build the program first:
//!   cd ~/dev/svm-vec/programs/keccak-acct && cargo +nightly build-sbpf
//! KECCAK_ACCT_SO overrides the default path below.

use seashell::Seashell;
use solana_account::Account;
use solana_instruction::{AccountMeta, Instruction};
use solana_pubkey::Pubkey;
use std::sync::atomic::{AtomicU64, Ordering};

#[path = "../../../../../svm-vec/programs/keccak/keccak.rs"]
mod keccak;

const DEFAULT_SO: &str = "/home/ubuntu/dev/svm-vec/programs/keccak-acct/target/deploy/keccak_acct.so";

fn program_bytes() -> Option<Vec<u8>> {
    let path = std::env::var("KECCAK_ACCT_SO").unwrap_or_else(|_| DEFAULT_SO.to_string());
    match std::fs::read(&path) {
        Ok(bytes) => Some(bytes),
        Err(_) => {
            eprintln!("{path} not built; skipping");
            None
        }
    }
}

/// keccak-host's seed-1 state
fn initial_state() -> [u64; 25] {
    let mut seed: u64 = 1;
    std::array::from_fn(|_| {
        seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        seed ^ seed >> 29
    })
}

fn to_bytes(state: &[u64; 25]) -> Vec<u8> {
    state.iter().flat_map(|lane| lane.to_le_bytes()).collect()
}

struct Run {
    cu: u64,
    data: Vec<u8>,
}

fn run(seashell: &mut Seashell, program_id: Pubkey, target: Pubkey, k: u64, interpreted: bool) -> Run {
    seashell.set_account(
        target,
        Account {
            lamports: 10_000_000,
            data: to_bytes(&initial_state()),
            owner: program_id,
            executable: false,
            rent_epoch: 0,
        },
    );
    let ixn = Instruction {
        program_id,
        accounts: vec![AccountMeta::new(target, false)],
        data: k.to_le_bytes().to_vec(),
    };
    let result = if interpreted {
        let result = seashell.profile_instruction(ixn);
        seashell.clear_profiler();
        result
    } else {
        seashell.process_instruction(ixn)
    };
    assert!(result.error.is_none(), "k = {k}: {:?} logs: {:?}", result.error, seashell.logs());
    let data = result
        .post_execution_accounts
        .iter()
        .find(|(pubkey, _)| *pubkey == target)
        .expect("state account")
        .1
        .data
        .clone();
    Run { cu: result.compute_units_consumed, data }
}

#[test]
fn keccak_acct_vector_ops() {
    let Some(bytes) = program_bytes() else { return };
    let mut seashell = Seashell::new();
    seashell.enable_log_collector();
    let program_id = Pubkey::new_unique();
    seashell.load_program_from_bytes(program_id, &bytes);
    let target = Pubkey::new_unique();

    let entry = seashell.accounts_db.programs.find(&program_id).expect("program in cache");
    let count = |field: &AtomicU64| field.load(Ordering::Relaxed);

    let mut cus = Vec::new();
    for k in [0u64, 1, 2, 10, 100] {
        let mut expected = initial_state();
        for _ in 0..k {
            keccak::keccak_f(&mut expected);
        }
        let expected = to_bytes(&expected);

        let (jit_before, interp_before) = (count(&entry.stats.jit_invocations), count(&entry.stats.interpreted_invocations));
        let jit = run(&mut seashell, program_id, target, k, false);
        assert_eq!(
            (count(&entry.stats.jit_invocations) - jit_before, count(&entry.stats.interpreted_invocations) - interp_before),
            (1, 0),
            "process_instruction should run under the jit"
        );
        let interp = run(&mut seashell, program_id, target, k, true);
        assert_eq!(
            (count(&entry.stats.jit_invocations) - jit_before, count(&entry.stats.interpreted_invocations) - interp_before),
            (1, 1),
            "profile_instruction should run under the interpreter"
        );

        assert_eq!(jit.data, expected, "k = {k}: jit result differs from the host reference");
        assert_eq!(interp.data, expected, "k = {k}: interpreter result differs from the host reference");
        assert_eq!(jit.cu, interp.cu, "k = {k}: jit and interpreter CU differ");
        println!("k = {k:>3}: {} CU (jit = interpreter)", jit.cu);
        cus.push((k, jit.cu));
    }
    let (k0, cu0) = cus[0];
    let (k100, cu100) = *cus.last().unwrap();
    println!("per permutation: ({cu100} - {cu0}) / {} = {}", k100 - k0, (cu100 - cu0) as f64 / (k100 - k0) as f64);
}
