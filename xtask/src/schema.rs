//! `cargo xtask schema`: rewrite the published GraphQL schemas,
//! `docs/api/schema.graphql` (a ledger's endpoint) and
//! `docs/api/node-schema.graphql` (the node endpoint), from the code
//! (`docs/build-log/011-web-ui-on-gl-node`, unit 1). It runs gl-node's
//! published-schema tests with `GL_NODE_WRITE_SCHEMA` set, which makes them
//! write the files instead of comparing them.

use std::path::Path;
use std::process::{Command, ExitCode};
use std::time::SystemTime;

/// The files the tests write, from the repository root.
const PUBLISHED_FILES: [&str; 2] = ["docs/api/schema.graphql", "docs/api/node-schema.graphql"];

/// Whether `path` was written at or after `started`.
fn written_since(path: &Path, started: SystemTime) -> bool {
    std::fs::metadata(path)
        .and_then(|metadata| metadata.modified())
        .map(|modified| modified >= started)
        .unwrap_or(false)
}

const USAGE: &str = "usage: cargo xtask schema

Rewrites docs/api/schema.graphql and docs/api/node-schema.graphql from the
code. Run it after changing anything a GraphQL client sees (a type, a field,
an argument, a description), then commit the files.";

pub fn main(arguments: &[String]) -> ExitCode {
    if !arguments.is_empty() {
        eprintln!("{USAGE}");
        return ExitCode::from(2);
    }
    let root = crate::repository_root();
    let started = SystemTime::now();
    let cargo = std::env::var("CARGO").unwrap_or_else(|_| "cargo".to_owned());
    let status = Command::new(cargo)
        .current_dir(&root)
        .args([
            "test",
            "--locked",
            "-p",
            "gl-node",
            "--bin",
            "gl-node",
            "published_schema",
        ])
        .env("GL_NODE_WRITE_SCHEMA", "1")
        .status();
    match status {
        Ok(status) if status.success() => {
            // A filter that matches no test passes too: say so rather than
            // claim files were written.
            let unwritten: Vec<&str> = PUBLISHED_FILES
                .iter()
                .copied()
                .filter(|file| !written_since(&root.join(file), started))
                .collect();
            if unwritten.is_empty() {
                println!("wrote {}", PUBLISHED_FILES.join(" and "));
                ExitCode::SUCCESS
            } else {
                eprintln!(
                    "the tests passed but did not write {}: does the filter \
                     `published_schema` still name gl-node's published-schema tests?",
                    unwritten.join(", ")
                );
                ExitCode::FAILURE
            }
        }
        Ok(status) => {
            eprintln!("the schema tests did not pass ({status}); nothing to commit");
            ExitCode::FAILURE
        }
        Err(error) => {
            eprintln!("could not run cargo: {error}");
            ExitCode::FAILURE
        }
    }
}
