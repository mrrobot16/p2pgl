//! The published GraphQL schemas (`docs/build-log/011-web-ui-on-gl-node`,
//! unit 1): `docs/api/schema.graphql` is what a ledger's endpoint serves
//! (`/graphql`, `/ledgers/<name>/graphql`), `docs/api/node-schema.graphql`
//! what the node endpoint serves (`/node/graphql`). A web UI generates its
//! typed client from them, so they must say exactly what a node serves: these
//! tests fail when the code and the files differ, and `cargo xtask schema`
//! rewrites the files from the code.

use std::path::PathBuf;

/// Set to `1` by `cargo xtask schema`: the tests write the files instead of
/// comparing them. Any other value, or none, compares — a variable left in a
/// shell with another value cannot make a gate run rewrite the files.
const WRITE_VARIABLE: &str = "GL_NODE_WRITE_SCHEMA";

/// What a ledger's endpoint serves, built as a running node builds it
/// (introspection does not change it).
fn ledger_endpoint_schema() -> String {
    super::schema_builder(false).finish().sdl()
}

/// What the node endpoint serves.
fn node_endpoint_schema() -> String {
    crate::ledger_admin::node_schema_builder(false)
        .finish()
        .sdl()
}

fn published_path(file_name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../docs/api")
        .join(file_name)
}

/// Compare `served` with the published file, or write it when
/// [`WRITE_VARIABLE`] is set.
fn check_published(file_name: &str, served: &str) {
    let path = published_path(file_name);
    if std::env::var(WRITE_VARIABLE).as_deref() == Ok("1") {
        std::fs::write(&path, served)
            .unwrap_or_else(|error| panic!("writing {}: {error}", path.display()));
        return;
    }
    // A missing file is a difference (it shows as an empty file); any other
    // error is reported as itself, not as a difference.
    let published = match std::fs::read_to_string(&path) {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(error) => panic!("reading {}: {error}", path.display()),
    };
    assert!(
        published == served,
        "docs/api/{file_name} is not what the node serves ({}); run `cargo xtask schema` and commit the file",
        first_difference(&published, served),
    );
}

/// Where two texts first differ, as a line number and the two lines.
fn first_difference(published: &str, served: &str) -> String {
    let mut published_lines = published.lines();
    let mut served_lines = served.lines();
    let mut line_number = 1;
    loop {
        match (published_lines.next(), served_lines.next()) {
            (None, None) => {
                return "they differ only in line endings or the final newline".to_owned();
            }
            (published_line, served_line) if published_line == served_line => {
                line_number += 1;
            }
            (published_line, served_line) => {
                return format!(
                    "line {line_number}: the file has {:?}, the node serves {:?}",
                    published_line.unwrap_or("<end of file>"),
                    served_line.unwrap_or("<end of schema>"),
                );
            }
        }
    }
}

/// `docs/api/schema.graphql` is what a ledger's endpoint serves.
///
/// Bug-catch: a GraphQL field, argument or description of a ledger's endpoint
/// changed without the file being regenerated (WU-R1).
#[test]
fn the_published_ledger_schema_is_what_a_ledger_serves() {
    check_published("schema.graphql", &ledger_endpoint_schema());
}

/// `docs/api/node-schema.graphql` is what the node endpoint serves.
///
/// Bug-catch: a field or description of the node endpoint changed without
/// the file being regenerated (WU-R2).
#[test]
fn the_published_node_schema_is_what_the_node_endpoint_serves() {
    check_published("node-schema.graphql", &node_endpoint_schema());
}

/// The failure message points at the first line that differs.
///
/// Bug-catch: the line count not advancing past equal lines, so every
/// difference is reported as line 1 (WU-R3).
#[test]
fn a_difference_is_reported_by_its_first_line() {
    assert_eq!(
        first_difference("type A {\n  one: Int\n}\n", "type A {\n  two: Int\n}\n"),
        "line 2: the file has \"  one: Int\", the node serves \"  two: Int\""
    );
    assert_eq!(
        first_difference("type A\n", "type A\ntype B\n"),
        "line 2: the file has \"<end of file>\", the node serves \"type B\""
    );
    assert_eq!(
        first_difference("type A\n", "type A\r\n"),
        "they differ only in line endings or the final newline"
    );
    assert_eq!(
        first_difference("type A", "type A\n"),
        "they differ only in line endings or the final newline"
    );
}
