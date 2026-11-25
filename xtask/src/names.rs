//! `cargo xtask names`: no name this code defines holds an abbreviation (012).
//!
//! Every `.rs` file under `crates/` and `xtask/` is parsed (all of it, so code
//! behind a `#[cfg]` the build machine never compiles is read too), and each
//! name it *defines* is split into its words: a function, method, parameter,
//! `let`/`for`/`match`/closure binding, field, variant, type, trait, constant,
//! static and `use … as` alias. A word on the list below fails the check, with
//! the full word to use.
//!
//! Not checked, because their names come from elsewhere or stay by decision:
//! module names (and so file names), the items of a trait impl (`fn cmp` in
//! `impl Ord`), generic parameters and lifetimes, macro bodies, comments and
//! strings. Single letters are clippy's (`min_ident_chars`), not this check's.

use std::path::{Path, PathBuf};
use std::process::ExitCode;

use syn::visit::Visit;

/// Abbreviations and the words to write instead (intent.md, decision 2).
/// Acronyms that are words of their own (`url`, `http`, `json`, `cbor`, `dag`,
/// `api`, `jwk`) are not on it.
const ABBREVIATIONS: &[(&str, &str)] = &[
    ("acked", "acknowledged"),
    ("addr", "address"),
    ("addrs", "addresses"),
    ("alg", "algorithm"),
    ("amt", "amount"),
    ("app", "application"),
    ("apps", "applications"),
    ("arg", "argument"),
    ("args", "arguments"),
    ("attr", "attribute"),
    ("attrs", "attributes"),
    ("auth", "authentication"),
    ("buf", "buffer"),
    ("bufs", "buffers"),
    ("cb", "callback"),
    ("cfg", "configuration"),
    ("cmp", "comparison"),
    ("cnt", "count"),
    ("config", "configuration"),
    ("configs", "configurations"),
    ("conn", "connection"),
    ("conns", "connections"),
    ("crypto", "cryptocurrency or cryptography"),
    ("ctx", "context"),
    ("cur", "current"),
    ("curr", "current"),
    ("cwd", "current_directory"),
    ("dedup", "deduplicate"),
    ("div", "divide"),
    ("dir", "directory"),
    ("dirs", "directories"),
    ("dst", "destination"),
    ("elem", "element"),
    ("env", "environment"),
    ("eol", "end_of_line"),
    ("err", "error"),
    ("errs", "errors"),
    ("ext", "extension"),
    ("feb", "february"),
    ("fut", "future"),
    ("hdr", "header"),
    ("hex", "hexadecimal"),
    ("id", "identifier"),
    ("ids", "identifiers"),
    ("idx", "index"),
    ("info", "information"),
    ("init", "initialize"),
    ("ipv4", "version_four"),
    ("ipv6", "version_six"),
    ("jan", "january"),
    ("kib", "kibibytes"),
    ("len", "length"),
    ("lhs", "left"),
    ("max", "maximum"),
    ("mgr", "manager"),
    ("mib", "mebibytes"),
    ("millis", "milliseconds"),
    ("min", "minimum"),
    ("msg", "message"),
    ("msgs", "messages"),
    ("mtime", "modified_time"),
    ("mul", "multiply"),
    ("nanos", "nanoseconds"),
    ("noop", "disabled"),
    ("num", "number"),
    ("nums", "numbers"),
    ("obj", "object"),
    ("opt", "option"),
    ("opts", "options"),
    ("p2p", "peer_to_peer"),
    ("pid", "process_identifier"),
    ("pk", "public_key"),
    ("pos", "position"),
    ("pow", "power"),
    ("prev", "previous"),
    ("proto", "protocol"),
    ("ptr", "pointer"),
    ("recv", "receive"),
    ("repr", "representation"),
    ("req", "request"),
    ("resp", "response"),
    ("rhs", "right"),
    ("rng", "random_generator"),
    ("rx", "receiver"),
    ("secs", "seconds"),
    ("seq", "sequence"),
    ("sig", "signature"),
    ("sigs", "signatures"),
    ("spec", "specification"),
    ("specs", "specifications"),
    ("src", "source"),
    ("stats", "statistics"),
    ("svc", "service"),
    ("svcs", "services"),
    ("sync", "synchronize"),
    ("tcp", "stream"),
    ("temp", "temporary"),
    ("tmp", "temporary"),
    ("tx", "sender or transaction"),
    ("txid", "transaction_identifier"),
    ("txids", "transaction_identifiers"),
    ("txn", "transaction"),
    ("txns", "transactions"),
    ("udp", "datagram"),
    ("util", "utility"),
    ("v3", "version_three"),
    ("v4", "version_four"),
    ("val", "value"),
    ("vals", "values"),
    ("var", "variable"),
    ("vars", "variables"),
    ("ver", "version"),
];

/// A defined name that holds an abbreviation.
#[derive(Debug, PartialEq, Eq)]
struct Finding {
    line: usize,
    column: usize,
    name: String,
    word: &'static str,
    instead: &'static str,
}

pub fn main(arguments: &[String]) -> ExitCode {
    if !arguments.is_empty() {
        eprintln!("usage: cargo xtask names   (checks every .rs file under crates/ and xtask/)");
        return ExitCode::from(2);
    }
    let root = crate::repository_root();
    let mut files = Vec::new();
    for top in ["crates", "xtask"] {
        collect_rust_files(&root.join(top), &mut files);
    }
    files.sort();
    let mut found = 0;
    let mut unreadable = 0;
    for file in &files {
        let shown = file.strip_prefix(&root).unwrap_or(file).display();
        let source = match std::fs::read_to_string(file) {
            Ok(source) => source,
            Err(error) => {
                eprintln!("{shown}: cannot read: {error}");
                unreadable += 1;
                continue;
            }
        };
        match findings_in(&source) {
            Ok(findings) => {
                for finding in findings {
                    println!(
                        "{shown}:{}:{}: `{}` holds `{}`: write `{}`",
                        finding.line, finding.column, finding.name, finding.word, finding.instead
                    );
                    found += 1;
                }
            }
            Err(error) => {
                eprintln!("{shown}: cannot parse: {error}");
                unreadable += 1;
            }
        }
    }
    if found == 0 && unreadable == 0 {
        println!(
            "{} files: no defined name holds an abbreviation",
            files.len()
        );
        ExitCode::SUCCESS
    } else {
        eprintln!(
            "{found} abbreviated names, {unreadable} files not read (012: names are full words)"
        );
        ExitCode::FAILURE
    }
}

/// Every `.rs` file under `directory`, build output (`target`) left out.
fn collect_rust_files(directory: &Path, files: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(directory) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            if path.file_name().is_some_and(|name| name == "target") {
                continue;
            }
            collect_rust_files(&path, files);
        } else if path.extension().is_some_and(|extension| extension == "rs") {
            files.push(path);
        }
    }
}

/// The abbreviated names `source` defines, in source order.
fn findings_in(source: &str) -> Result<Vec<Finding>, syn::Error> {
    let file = syn::parse_file(source)?;
    let mut finder = Finder {
        findings: Vec::new(),
        in_trait_impl: false,
    };
    finder.visit_file(&file);
    finder
        .findings
        .sort_by_key(|finding| (finding.line, finding.column));
    Ok(finder.findings)
}

/// The first listed abbreviation among a name's words, and its full word.
fn abbreviation_in(name: &str) -> Option<(&'static str, &'static str)> {
    words(name.trim_matches('_')).into_iter().find_map(|word| {
        let lowered = word.to_ascii_lowercase();
        lookup(&lowered).or_else(|| {
            // `txn3` is `txn` with a number after it.
            let without_digits =
                lowered.trim_end_matches(|character: char| character.is_ascii_digit());
            if without_digits.len() < lowered.len() {
                lookup(without_digits)
            } else {
                None
            }
        })
    })
}

fn lookup(word: &str) -> Option<(&'static str, &'static str)> {
    ABBREVIATIONS
        .iter()
        .find(|(abbreviation, _)| *abbreviation == word)
        .copied()
}

/// A name's words: split at `_` in snake_case and SCREAMING_CASE, and at each
/// capital in CamelCase (a run of capitals is one word: `HTTPServer` is
/// `HTTP`, `Server`).
fn words(name: &str) -> Vec<String> {
    let mut words = Vec::new();
    for part in name.split('_').filter(|part| !part.is_empty()) {
        let is_mixed_case = part.chars().any(|character| character.is_ascii_lowercase())
            && part.chars().any(|character| character.is_ascii_uppercase());
        if !is_mixed_case {
            words.push(part.to_owned());
            continue;
        }
        let characters: Vec<char> = part.chars().collect();
        let mut current = String::new();
        for (index, &character) in characters.iter().enumerate() {
            let starts_word = character.is_ascii_uppercase()
                && !current.is_empty()
                && (characters[index - 1].is_ascii_lowercase()
                    || characters[index - 1].is_ascii_digit()
                    || characters
                        .get(index + 1)
                        .is_some_and(|next| next.is_ascii_lowercase()));
            if starts_word {
                words.push(std::mem::take(&mut current));
            }
            current.push(character);
        }
        if !current.is_empty() {
            words.push(current);
        }
    }
    words
}

struct Finder {
    findings: Vec<Finding>,
    /// Inside `impl Trait for Type`: the items' names are the trait's.
    in_trait_impl: bool,
}

impl Finder {
    fn check(&mut self, identifier: &syn::Ident) {
        let name = identifier.to_string();
        let name = name.strip_prefix("r#").unwrap_or(&name);
        if name.chars().count() < 2 {
            return;
        }
        if let Some((word, instead)) = abbreviation_in(name) {
            let start = identifier.span().start();
            self.findings.push(Finding {
                line: start.line,
                column: start.column + 1,
                name: name.to_owned(),
                word,
                instead,
            });
        }
    }
}

impl<'ast> Visit<'ast> for Finder {
    fn visit_item_fn(&mut self, node: &'ast syn::ItemFn) {
        self.check(&node.sig.ident);
        syn::visit::visit_item_fn(self, node);
    }

    fn visit_item_impl(&mut self, node: &'ast syn::ItemImpl) {
        let outer = self.in_trait_impl;
        self.in_trait_impl = node.trait_.is_some();
        syn::visit::visit_item_impl(self, node);
        self.in_trait_impl = outer;
    }

    fn visit_impl_item_fn(&mut self, node: &'ast syn::ImplItemFn) {
        if !self.in_trait_impl {
            self.check(&node.sig.ident);
        }
        syn::visit::visit_impl_item_fn(self, node);
    }

    fn visit_impl_item_const(&mut self, node: &'ast syn::ImplItemConst) {
        if !self.in_trait_impl {
            self.check(&node.ident);
        }
        syn::visit::visit_impl_item_const(self, node);
    }

    fn visit_impl_item_type(&mut self, node: &'ast syn::ImplItemType) {
        if !self.in_trait_impl {
            self.check(&node.ident);
        }
        syn::visit::visit_impl_item_type(self, node);
    }

    fn visit_item_trait(&mut self, node: &'ast syn::ItemTrait) {
        self.check(&node.ident);
        syn::visit::visit_item_trait(self, node);
    }

    fn visit_trait_item_fn(&mut self, node: &'ast syn::TraitItemFn) {
        self.check(&node.sig.ident);
        syn::visit::visit_trait_item_fn(self, node);
    }

    fn visit_trait_item_const(&mut self, node: &'ast syn::TraitItemConst) {
        self.check(&node.ident);
        syn::visit::visit_trait_item_const(self, node);
    }

    fn visit_trait_item_type(&mut self, node: &'ast syn::TraitItemType) {
        self.check(&node.ident);
        syn::visit::visit_trait_item_type(self, node);
    }

    fn visit_item_struct(&mut self, node: &'ast syn::ItemStruct) {
        self.check(&node.ident);
        syn::visit::visit_item_struct(self, node);
    }

    fn visit_item_enum(&mut self, node: &'ast syn::ItemEnum) {
        self.check(&node.ident);
        syn::visit::visit_item_enum(self, node);
    }

    fn visit_item_union(&mut self, node: &'ast syn::ItemUnion) {
        self.check(&node.ident);
        syn::visit::visit_item_union(self, node);
    }

    fn visit_item_type(&mut self, node: &'ast syn::ItemType) {
        self.check(&node.ident);
        syn::visit::visit_item_type(self, node);
    }

    fn visit_item_const(&mut self, node: &'ast syn::ItemConst) {
        self.check(&node.ident);
        syn::visit::visit_item_const(self, node);
    }

    fn visit_item_static(&mut self, node: &'ast syn::ItemStatic) {
        self.check(&node.ident);
        syn::visit::visit_item_static(self, node);
    }

    fn visit_field(&mut self, node: &'ast syn::Field) {
        if let Some(identifier) = &node.ident {
            self.check(identifier);
        }
        syn::visit::visit_field(self, node);
    }

    fn visit_variant(&mut self, node: &'ast syn::Variant) {
        self.check(&node.ident);
        syn::visit::visit_variant(self, node);
    }

    /// Every binding: `let`, `for`, `match` and `if let` patterns, parameters
    /// of functions and closures.
    fn visit_pat_ident(&mut self, node: &'ast syn::PatIdent) {
        self.check(&node.ident);
        syn::visit::visit_pat_ident(self, node);
    }

    fn visit_use_rename(&mut self, node: &'ast syn::UseRename) {
        self.check(&node.rename);
        syn::visit::visit_use_rename(self, node);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names(source: &str) -> Vec<String> {
        findings_in(source)
            .expect("parses")
            .into_iter()
            .map(|finding| finding.name)
            .collect()
    }

    /// A binding is a name the code defines: `let`, `for`, `match`, closure.
    ///
    /// Bug-catch: drop `visit_pat_ident` and bindings are never read.
    #[test]
    fn a_binding_with_an_abbreviation_is_found() {
        let found = names(
            "fn run() {
                let txn = 1;
                for msg in [1] {}
                match Some(2) { Some(cfg) => {}, None => {} }
                let _ = |ctx: u8| ctx;
            }",
        );
        assert_eq!(found, ["txn", "msg", "cfg", "ctx"]);
    }

    /// Functions, parameters, fields, variants, types, constants and aliases.
    ///
    /// Bug-catch: split CamelCase as one word and `TxnLog`, `MsgKind` and
    /// `ReadErr` are missed.
    #[test]
    fn items_fields_and_parameters_with_an_abbreviation_are_found() {
        let found = names(
            "use std::fmt::Result as FmtErr;
            const MAX_SIZE: u8 = 1;
            struct TxnLog { entry_id: u8 }
            enum MsgKind { ReadErr, Done }
            fn load_cfg(dir: &str) {}
            impl TxnLog { fn len(&self) -> u8 { 0 } }",
        );
        assert_eq!(
            found,
            [
                "FmtErr", "MAX_SIZE", "TxnLog", "entry_id", "MsgKind", "ReadErr", "load_cfg",
                "dir", "len"
            ]
        );
    }

    /// A number after an abbreviation does not hide it.
    ///
    /// Bug-catch: drop the digit-stripping lookup and `txn3` passes.
    #[test]
    fn a_number_after_an_abbreviation_still_counts() {
        assert_eq!(
            names("fn run() { let txn3 = 1; let version_3 = 2; }"),
            ["txn3"]
        );
    }

    /// The items of a trait impl are named by the trait (`fn cmp` in `Ord`):
    /// they are not checked, while an inherent `fn cmp` and the trait impl's
    /// own parameters are.
    ///
    /// Bug-catch: drop the `in_trait_impl` check and `impl Ord`'s `cmp` fails.
    #[test]
    fn a_trait_impl_keeps_the_trait_names() {
        let found = names(
            "impl Ord for Amount { fn cmp(&self, other_val: &Self) -> Ordering { todo!() } }
            impl Amount { fn cmp(&self) {} }",
        );
        assert_eq!(found, ["other_val", "cmp"]);
    }

    /// Generic parameters, lifetimes, modules, strings and comments are not
    /// names this check reads; acronyms and full words pass.
    #[test]
    fn generics_modules_strings_comments_and_acronyms_pass() {
        let found = names(
            "mod config;
            // a txn in a comment
            fn spawn<Fut: Future>(future: Fut) -> &'static str { \"txn\" }
            fn fetch_url(json_body: &str, identifier: u8) {}",
        );
        assert!(found.is_empty(), "{found:?}");
    }

    /// Code behind a `#[cfg]` that this machine does not build is read too:
    /// 012 found Linux-only and Windows-only code its Mac build never saw.
    #[test]
    fn code_behind_any_conditional_compilation_is_read() {
        let found = names("#[cfg(target_os = \"windows\")] fn run() { let tmp_dir = 1; }");
        assert_eq!(found, ["tmp_dir"]);
    }

    #[test]
    fn words_split_each_style() {
        assert_eq!(words("load_ledger_dir"), ["load", "ledger", "dir"]);
        assert_eq!(words("MAX_RECORD_BYTES"), ["MAX", "RECORD", "BYTES"]);
        assert_eq!(words("TransactionId"), ["Transaction", "Id"]);
        assert_eq!(words("HTTPServer"), ["HTTP", "Server"]);
        assert_eq!(words("Ipv4Address"), ["Ipv4", "Address"]);
    }
}
