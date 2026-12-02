//! svm-vec's step-7 margin check in its one-cell bench mode (one regular cell, no tails, no
//! joint scenarios) over one case, scalar and vector, with CU and wall time.
//!
//! RUST_LOG=error MARGIN_P3=<dir with p3-N> MARGIN_N=30000 MARGIN_SO=<libmargin.so> \
//!   cargo test --release -p seashell --test margin_onecell -- --ignored --nocapture
//!
//! Wall time is the median of `RUNS` calls of `process_instruction` after one warm-up. The
//! `entry` mode returns right after the entrypoint parsed the accounts: its time is the
//! runtime's per-call overhead (account serialization, vm setup), reported to subtract.

use seashell::Seashell;
use solana_account::Account;
use solana_instruction::{AccountMeta, Instruction};
use solana_pubkey::Pubkey;
use std::time::Instant;

const RUNS: usize = 15;

fn i128_at(d: &[u8], at: usize) -> i128 {
    i128::from_le_bytes(d[at..at + 16].try_into().unwrap())
}
fn i64_at(d: &[u8], at: usize) -> i64 {
    i64::from_le_bytes(d[at..at + 8].try_into().unwrap())
}

#[test]
#[ignore]
fn margin_onecell() {
    let so = std::env::var("MARGIN_SO").unwrap();
    let root = std::env::var("MARGIN_P3").unwrap();
    let n: usize = std::env::var("MARGIN_N").unwrap().parse().unwrap();
    let dir = format!("{root}/p3-{n}");
    let bytes = std::fs::read(&so).unwrap_or_else(|e| panic!("{so}: {e}"));
    let mut seashell = Seashell::new();
    seashell.compute_budget.compute_unit_limit = 1 << 40;
    seashell.compute_budget.heap_size = 256 * 1024;
    let program_id = Pubkey::new_unique();
    seashell.load_program_from_bytes(program_id, &bytes);

    // The native result and tolerance of the one-cell check (host/src/bin/p3.rs).
    let tsv = std::fs::read_to_string(format!("{dir}/expected.tsv")).unwrap();
    let line = tsv.lines().find(|l| l.starts_with("7-onecell\t")).expect("expected.tsv: no 7-onecell row");
    let f: Vec<i128> = line.split('\t').skip(1).take(4).map(|x| x.parse().unwrap()).collect();
    let (want_im, want_mm, tol_im, tol_mm) = (f[0], f[1], f[2], f[3]);

    let mut key_of = |name: &str| {
        let data = std::fs::read(format!("{dir}/{name}")).unwrap();
        let key = Pubkey::new_unique();
        seashell.set_account(key, Account { lamports: 1_000_000_000_000, data, owner: program_id, executable: false, rent_epoch: 0 });
        key
    };
    let mut keys = vec![key_of("profile.bin")];
    let mut nc = 0;
    while std::path::Path::new(&format!("{dir}/listing7-{nc}.bin")).exists() {
        keys.push(key_of(&format!("listing7-{nc}.bin")));
        nc += 1;
    }
    keys.push(key_of("positions.bin"));

    println!("contracts {n}, complexes {nc}, step 7, one cell, {RUNS} runs");
    println!("mode\tcu\tcu_per_contract\tmedian_us\tmin_us\twide\tdIM\tdMM");
    // (label, mode byte, tolerance applied)
    for (label, mode, tol) in [("entry", 6u8, false), ("scalar", 0, false), ("vector", 1, true)] {
        let mut data = vec![0u8; 72];
        data[0] = mode;
        data[1] = 7;
        data[4] = 1;
        data[8..24].copy_from_slice(&want_im.to_le_bytes());
        data[24..40].copy_from_slice(&want_mm.to_le_bytes());
        if tol {
            data[40..56].copy_from_slice(&tol_im.to_le_bytes());
            data[56..72].copy_from_slice(&tol_mm.to_le_bytes());
        }
        let ixn = Instruction { program_id, accounts: keys.iter().map(|k| AccountMeta::new_readonly(*k, false)).collect(), data };
        let first = seashell.process_instruction(ixn.clone());
        assert!(first.error.is_none(), "{label}: {:?}", first.error);
        let mut times = Vec::with_capacity(RUNS);
        for _ in 0..RUNS {
            let t = Instant::now();
            let r = seashell.process_instruction(ixn.clone());
            times.push(t.elapsed().as_nanos() as f64 / 1e3);
            assert!(r.error.is_none());
            assert_eq!(r.compute_units_consumed, first.compute_units_consumed);
            assert_eq!(r.return_data, first.return_data);
        }
        times.sort_by(|a, b| a.partial_cmp(b).unwrap());
        let d = &first.return_data;
        let cu = first.compute_units_consumed;
        let (mut dim, mut dmm, mut wide) = (0.0, 0.0, 0);
        if mode != 6 {
            let q = (1u64 << 30) as f64;
            let (im, mm) = (i128_at(d, 0), i128_at(d, 16));
            assert_eq!(d[32], 1, "{label}: IM {im} MM {mm} against {want_im} {want_mm}");
            assert_eq!(i64_at(d, 40) as usize, n);
            dim = (im - want_im) as f64 / q;
            dmm = (mm - want_mm) as f64 / q;
            wide = i64_at(d, 48);
        }
        println!("{label}\t{cu}\t{:.1}\t{:.1}\t{:.1}\t{wide}\t{dim:+.6}\t{dmm:+.6}", cu as f64 / n as f64, times[RUNS / 2], times[0]);
    }
}
