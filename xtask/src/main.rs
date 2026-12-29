//! The project's own tools (`docs/build-log/004-no-python`), run as
//! `cargo xtask <tool> …` (the alias is in `.cargo/config.toml`) or through
//! `scripts/revert_check.sh` and `scripts/measure_ledgers.sh`.

mod measure;
mod measure_imports;
mod names;
mod revert_check;
mod schema;

use std::process::ExitCode;

const USAGE: &str = "usage: cargo xtask <tool> [args]

tools:
  revert-check     revert checks: undo a mechanism in a scratch copy and run the
                   tests that must catch it (run with no arguments for details)
  measure-ledgers  measure a gl-node serving many ledgers (--help for details)
  measure-imports  measure a large import, a large bank statement inbox (017), Pending's suggestions (018),
                   cleared marks (019), reconciling (020) and its undo and history (022)
  names            refuse a defined name that holds an abbreviation (012)
  schema           rewrite the published GraphQL schemas in docs/api from the code";

fn main() -> ExitCode {
    let mut arguments = std::env::args().skip(1);
    let tool = arguments.next();
    let rest: Vec<String> = arguments.collect();
    match tool.as_deref() {
        Some("revert-check") => revert_check::main(&rest),
        Some("measure-ledgers") => measure::main(&rest),
        Some("measure-imports") => measure_imports::main(&rest),
        Some("names") => names::main(&rest),
        Some("schema") => schema::main(&rest),
        _ => {
            eprintln!("{USAGE}");
            ExitCode::from(2)
        }
    }
}

/// The repository root: the parent of this crate.
fn repository_root() -> std::path::PathBuf {
    std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .expect("xtask lives in the repository root")
        .to_path_buf()
}
