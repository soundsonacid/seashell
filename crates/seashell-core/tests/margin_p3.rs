//! Phase 3 of svm-vec's margin check under agave's program runtime: N distinct option
//! contracts over 1–16 complexes, scalar and vector, after each step (0 the phase-2 format
//! per complex, 1 the atlantis account layout, 2 strike merging, 3 bookkeeping, 4 the joint
//! scenarios and the account's requirement as risk.rs builds it, 5 a leg's rails alone in the
//! wide format when only they leave the kernel's range, 6 the flatter rail's range widened to
//! m ≥ 1/4, 7 the index-independent marks read from the listing), with the diagnostic modes
//! that split the cost per contract.
//!
//! ```text
//! RUST_LOG=error MARGIN_P3=/tmp/margin-p3 cargo test --release -p seashell --test margin_p3 -- --ignored --nocapture
//! ```
//! `MARGIN_SO` is the program (default: svm-vec's target-onchain build), `MARGIN_P3` the
//! directory `p3` wrote. The table also goes to `$MARGIN_P3/results-p3.tsv`.
//!
//! The scalar run of every step reproduces the host's expectation bit for bit (steps 0 and 1:
//! the golf course's native result; steps 2–4: `margin::pm` run natively); the vector run is
//! within the golf course's tolerance of it. CU are the jit's; up to 10,000 contracts the
//! scalar and vector checks are repeated under the interpreter, which must agree. The compute
//! limit is raised far past the 1.4M a transaction may request, the heap frame is 256 KiB.

use seashell::Seashell;
use solana_account::Account;
use solana_instruction::{AccountMeta, Instruction};
use solana_pubkey::Pubkey;
use std::collections::HashMap;
use std::fmt::Write as _;

const SIZES: [usize; 5] = [100, 1_000, 2_900, 10_000, 100_000];
const INTERPRETER_MAX: usize = 10_000;

/// (label, mode byte, joint byte, skip-wide byte, checked)
const MODES: [(&str, u8, u8, u8, bool); 12] = [
    ("scalar", 0, 1, 0, true),
    ("vector", 1, 1, 0, true),
    ("entry", 6, 1, 0, false),
    ("header", 2, 1, 0, false),
    ("read", 3, 1, 0, false),
    ("marks", 7, 1, 0, false),
    ("scalar-nocells", 4, 1, 0, false),
    ("vector-nocells", 5, 1, 0, false),
    ("scalar-nojoint", 0, 0, 0, true),
    ("vector-nojoint", 1, 0, 0, true),
    ("scalar-nowide", 0, 1, 1, false),
    ("vector-nowide", 1, 1, 1, false),
];

struct Want {
    im: i128,
    mm: i128,
    tol_im: i128,
    tol_mm: i128,
}

fn expected(dir: &str) -> HashMap<String, Want> {
    let tsv = std::fs::read_to_string(format!("{dir}/expected.tsv")).unwrap();
    tsv.lines()
        .skip(1)
        .map(|line| {
            let f: Vec<&str> = line.split('\t').collect();
            let p = |i: usize| f[i].parse::<i128>().unwrap();
            (f[0].to_string(), Want { im: p(1), mm: p(2), tol_im: p(3), tol_mm: p(4) })
        })
        .collect()
}

fn i128_at(d: &[u8], at: usize) -> i128 {
    i128::from_le_bytes(d[at..at + 16].try_into().unwrap())
}
fn i64_at(d: &[u8], at: usize) -> i64 {
    i64::from_le_bytes(d[at..at + 8].try_into().unwrap())
}

#[test]
#[ignore]
fn margin_p3() {
    let so = std::env::var("MARGIN_SO").unwrap_or_else(|_| {
        "/home/ubuntu/dev/svm-vec/programs/margin/target-onchain/bpfel-unknown-none/release/libmargin.so".into()
    });
    let root = std::env::var("MARGIN_P3").unwrap_or_else(|_| "/tmp/margin-p3".into());
    let bytes = std::fs::read(&so).unwrap_or_else(|e| panic!("{so}: {e}"));
    let mut seashell = Seashell::new();
    seashell.compute_budget.compute_unit_limit = 1 << 40;
    seashell.compute_budget.heap_size = 256 * 1024;
    let program_id = Pubkey::new_unique();
    seashell.load_program_from_bytes(program_id, &bytes);

    let q = (1u64 << 30) as f64;
    let mut out = String::from("contracts\tstep\tmode\tcu\tcu_per_contract\tim\tmm\tstatus\twide\tcredit\trequirement_usd\tim_usd\tmm_usd\tcredit_usd\trails_wide\n");
    for n in SIZES {
        let dir = format!("{root}/p3-{n}");
        let want = expected(&dir);
        let mut key_of = |name: &str| {
            let data = std::fs::read(format!("{dir}/{name}")).unwrap();
            let key = Pubkey::new_unique();
            seashell.set_account(key, Account { lamports: 1_000_000_000_000, data, owner: program_id, executable: false, rent_epoch: 0 });
            key
        };
        let mut nc = 0;
        while std::path::Path::new(&format!("{dir}/listing-{nc}.bin")).exists() {
            nc += 1;
        }
        let mut wire = Vec::new();
        for c in 0..nc {
            wire.push(key_of(&format!("wire-prof-{c}.bin")));
            wire.push(key_of(&format!("wire-stream-{c}.bin")));
        }
        let mut layout = vec![key_of("profile.bin")];
        for c in 0..nc {
            layout.push(key_of(&format!("listing-{c}.bin")));
        }
        let positions = key_of("positions.bin");
        layout.push(positions);
        // Step 7 reads the listings that carry the index-independent marks.
        let mut layout7 = vec![layout[0]];
        for c in 0..nc {
            layout7.push(key_of(&format!("listing7-{c}.bin")));
        }
        layout7.push(positions);

        for step in 0u8..=7 {
            for (label, mode, joint, skip_wide, checked) in MODES {
                if (step == 0 && (mode == 7 || skip_wide != 0)) || (label.ends_with("nojoint") && step < 4) {
                    continue;
                }
                let w = &want[&if label.ends_with("nojoint") { format!("{step}-nojoint") } else { step.to_string() }];
                let mut data = vec![0u8; 72];
                data[0] = mode;
                data[1] = step;
                data[2] = joint;
                data[3] = skip_wide;
                data[8..24].copy_from_slice(&w.im.to_le_bytes());
                data[24..40].copy_from_slice(&w.mm.to_le_bytes());
                if mode == 1 {
                    data[40..56].copy_from_slice(&w.tol_im.to_le_bytes());
                    data[56..72].copy_from_slice(&w.tol_mm.to_le_bytes());
                }
                let keys = match step {
                    0 => &wire,
                    7 => &layout7,
                    _ => &layout,
                };
                let ixn = Instruction { program_id, accounts: keys.iter().map(|k| AccountMeta::new_readonly(*k, false)).collect(), data };
                let r = seashell.process_instruction(ixn.clone());
                assert!(r.error.is_none(), "p3-{n} step {step} {label}: {:?}", r.error);
                let d = &r.return_data;
                assert_eq!(d.len(), 120);
                let (im, mm, status) = (i128_at(d, 0), i128_at(d, 16), d[32]);
                let mut note = String::new();
                if checked {
                    assert_eq!(status, 1, "p3-{n} step {step} {label}: IM {} MM {} against {} {}", im, mm, w.im, w.mm);
                    assert_eq!(i64_at(d, 40) as usize, n);
                    note = format!("dIM {:+.6} dMM {:+.6}", (im - w.im) as f64 / q, (mm - w.mm) as f64 / q);
                    if n <= INTERPRETER_MAX {
                        let ri = seashell.profile_instruction(ixn);
                        seashell.clear_profiler();
                        assert!(ri.error.is_none());
                        assert_eq!(ri.compute_units_consumed, r.compute_units_consumed, "p3-{n} step {step} {label}: jit and interpreter CU differ");
                        assert_eq!(ri.return_data, r.return_data, "p3-{n} step {step} {label}: jit and interpreter results differ");
                    }
                }
                let cu = r.compute_units_consumed;
                let rails_wide = if step >= 1 && mode != 3 { i64_at(d, 112) } else { 0 };
                println!("p3-{n:<7} step {step} {label:<15} {cu:>13} {:>9.1}  wide {}  rails-wide {rails_wide}  {note}", cu as f64 / n as f64, i64_at(d, 48));
                writeln!(
                    out,
                    "{n}\t{step}\t{label}\t{cu}\t{:.3}\t{im}\t{mm}\t{status}\t{}\t{}\t{}\t{}\t{}\t{}\t{rails_wide}",
                    cu as f64 / n as f64,
                    i64_at(d, 48),
                    i128_at(d, 56),
                    i64_at(d, 72),
                    i64_at(d, 80),
                    i64_at(d, 88),
                    i64_at(d, 96)
                )
                .unwrap();
            }
        }
    }
    std::fs::write(format!("{root}/results-p3.tsv"), out).unwrap();
}
