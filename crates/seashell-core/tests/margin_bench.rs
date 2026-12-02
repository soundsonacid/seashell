//! CU of svm-vec's streamed margin check (`svm-vec/programs/margin`, built with
//! `--features onchain`) under the real program runtime, scalar and vector, on the BTC boards.
//!
//! Accounts: the profile header and the golf course's leg stream, each in its own read-only
//! account owned by the program. The program checks its IM and MM against the expected values
//! in the instruction data (bit-exact for scalar, the golf course's tolerance for vector) and
//! returns them with a status byte through `sol_set_return_data`.
//!
//! ```text
//! cargo test --release -p seashell --test margin_bench -- --ignored --nocapture
//! ```
//! `MARGIN_SO` is the program (default: svm-vec's target-onchain build), `MARGIN_CASES` the
//! directory margin-host wrote (default /tmp/margin-cases). The table also goes to
//! `$MARGIN_CASES/results-seashell.tsv`.
//!
//! The compute unit limit is raised far past the 1.4M a transaction may request: a check over
//! 100,000 legs costs hundreds of transactions' worth. The heap frame is 256 KiB, what
//! RequestHeapFrame(262144) gives a transaction.
//!
//! CU and wall time are the jit's (`process_instruction`). Up to 10,000 legs the scalar and
//! vector checks are repeated under the interpreter (`profile_instruction`), which must agree.

use seashell::Seashell;
use solana_account::Account;
use solana_instruction::{AccountMeta, Instruction};
use solana_pubkey::Pubkey;
use std::fmt::Write as _;
use std::time::Instant;

const SIZES: [usize; 5] = [100, 1_000, 2_900, 10_000, 100_000];
const HEAP_BYTES: u32 = 256 * 1024;
const LEG_BYTES: usize = 68;
/// The scalar and vector checks also run under the interpreter up to this size, which must
/// agree with the jit on CU and return data.
const INTERPRETER_MAX_LEGS: usize = 10_000;

/// (label, mode byte, checked against the expected IM/MM)
const MODES: [(&str, u8, bool); 7] = [
    ("scalar", 0, true),
    ("vector", 1, true),
    ("entry", 6, false),
    ("header", 2, false),
    ("decode", 3, false),
    ("scalar-nocells", 4, false),
    ("vector-nocells", 5, false),
];

struct Expected {
    im: i128,
    mm: i128,
    tol_im: i128,
    tol_mm: i128,
}

fn expected(cases: &str) -> std::collections::HashMap<String, Expected> {
    let tsv = std::fs::read_to_string(format!("{cases}/cases.tsv")).expect("cases.tsv: run margin-host first");
    tsv.lines()
        .skip(1)
        .map(|line| {
            let f: Vec<&str> = line.split('\t').collect();
            let p = |i: usize| f[i].parse::<i128>().unwrap();
            (f[0].to_string(), Expected { im: p(3), mm: p(4), tol_im: p(5), tol_mm: p(6) })
        })
        .collect()
}

fn i128_at(d: &[u8], at: usize) -> i128 {
    i128::from_le_bytes(d[at..at + 16].try_into().unwrap())
}

fn u64_at(d: &[u8], at: usize) -> u64 {
    u64::from_le_bytes(d[at..at + 8].try_into().unwrap())
}

#[test]
#[ignore]
fn margin_bench() {
    let so = std::env::var("MARGIN_SO").unwrap_or_else(|_| {
        "/home/ubuntu/dev/svm-vec/programs/margin/target-onchain/bpfel-unknown-none/release/libmargin.so".into()
    });
    let cases = std::env::var("MARGIN_CASES").unwrap_or_else(|_| "/tmp/margin-cases".into());
    let bytes = std::fs::read(&so).unwrap_or_else(|e| panic!("{so}: {e}"));
    let want = expected(&cases);

    let mut seashell = Seashell::new();
    seashell.compute_budget.compute_unit_limit = 1 << 40;
    seashell.compute_budget.heap_size = HEAP_BYTES;
    let program_id = Pubkey::new_unique();
    seashell.load_program_from_bytes(program_id, &bytes);

    let q = (1u64 << 30) as f64;
    let mut out = String::from("case\tlegs\tmode\tcu\tcu_per_leg\tms\tim\tmm\tstatus\n");
    println!("{:<14} {:>7} {:<15} {:>14} {:>10} {:>10}  {}", "case", "legs", "mode", "CU", "CU/leg", "ms", "dIM, dMM (USD)");
    for n in SIZES {
        let name = format!("board-{n}");
        let dir = format!("{cases}/{name}");
        let profile = std::fs::read(format!("{dir}/profile.bin")).unwrap();
        let positions = std::fs::read(format!("{dir}/positions.bin")).unwrap();
        assert_eq!(positions.len(), 2 + LEG_BYTES * n);
        let e = &want[&name];
        let (profile_key, positions_key) = (Pubkey::new_unique(), Pubkey::new_unique());
        for (key, data) in [(profile_key, profile), (positions_key, positions)] {
            seashell.set_account(
                key,
                Account { lamports: 1_000_000_000_000, data, owner: program_id, executable: false, rent_epoch: 0 },
            );
        }
        for (label, mode, checked) in MODES {
            let mut data = vec![0u8; 72];
            data[0] = mode;
            data[8..24].copy_from_slice(&e.im.to_le_bytes());
            data[24..40].copy_from_slice(&e.mm.to_le_bytes());
            if mode == 1 {
                data[40..56].copy_from_slice(&e.tol_im.to_le_bytes());
                data[56..72].copy_from_slice(&e.tol_mm.to_le_bytes());
            }
            let ixn = Instruction {
                program_id,
                accounts: vec![AccountMeta::new_readonly(profile_key, false), AccountMeta::new_readonly(positions_key, false)],
                data,
            };
            let start = Instant::now();
            let result = seashell.process_instruction(ixn.clone());
            let ms = start.elapsed().as_secs_f64() * 1e3;
            assert!(result.error.is_none(), "{name} {label}: {:?}", result.error);
            if checked && n <= INTERPRETER_MAX_LEGS {
                // process_instruction runs the jit; profile_instruction the interpreter.
                let interp = seashell.profile_instruction(ixn);
                seashell.clear_profiler();
                assert!(interp.error.is_none(), "{name} {label} interpreter: {:?}", interp.error);
                assert_eq!(interp.compute_units_consumed, result.compute_units_consumed, "{name} {label}: jit and interpreter CU differ");
                assert_eq!(interp.return_data, result.return_data, "{name} {label}: jit and interpreter results differ");
            }
            let r = &result.return_data;
            assert_eq!(r.len(), 120, "{name} {label}: return data");
            let (im, mm, status) = (i128_at(r, 0), i128_at(r, 16), r[32]);
            let mut note = String::new();
            if checked {
                assert_eq!(status, 1, "{name} {label}: IM/MM outside tolerance");
                assert_eq!(u64_at(r, 40), n as u64);
                assert_eq!(u64_at(r, 48), 0, "{name} {label}: no leg of a board takes the wide path");
                note = format!("{:+.6}, {:+.6}", (im - e.im) as f64 / q, (mm - e.mm) as f64 / q);
            }
            let cu = result.compute_units_consumed;
            println!("{name:<14} {n:>7} {label:<15} {cu:>14} {:>10.1} {ms:>10.1}  {note}", cu as f64 / n as f64);
            writeln!(out, "{name}\t{n}\t{label}\t{cu}\t{:.3}\t{ms:.3}\t{im}\t{mm}\t{status}", cu as f64 / n as f64).unwrap();
        }
    }
    std::fs::write(format!("{cases}/results-seashell.tsv"), out).unwrap();
}
