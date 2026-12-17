//! Reading a Beancount file to import it
//! (`docs/build-log/017-imports`, unit 2).
//!
//! An import takes a file's transactions and `open`s, and leaves the rest
//! out, counted: balance assertions, prices, notes, closes, options. So the
//! file is read block by block, and only those two kinds are handed to
//! [`crate::parse::parse_file`], which reads each as it reads the node's own
//! file. A block it can't read is an error with its line in the whole file.

use std::collections::{BTreeMap, HashMap};

use crate::error::{ParseError, ParseErrorKind};
use crate::model::{Directive, Open, Transaction};
use crate::parse::{parse_file, strip_byte_order_mark};

/// The dated directives an import leaves out.
const LEFT_OUT_DATED: [&str; 10] = [
    "close",
    "balance",
    "pad",
    "note",
    "price",
    "event",
    "commodity",
    "document",
    "custom",
    "query",
];

/// The undated lines an import leaves out.
const LEFT_OUT_UNDATED: [&str; 8] = [
    "option", "plugin", "include", "pushtag", "poptag", "pushmeta", "popmeta", "query",
];

/// What a Beancount file holds for an import.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ReadFile {
    /// Its transactions, in the file's order, each with the line it starts
    /// on, from 1.
    pub entries: Vec<(usize, Transaction)>,
    /// Its `open`s, likewise: one an account, the earliest.
    pub opens: Vec<(usize, Open)>,
    /// How many of each kind were left out, by the directive's word.
    pub left_out: BTreeMap<String, usize>,
    /// The first of the blocks that couldn't be read, in the file's order.
    pub errors: Vec<ParseError>,
    /// How many couldn't be read in all.
    pub error_total: usize,
    /// The file has more transactions than the most asked for: the reading
    /// stopped there, and `entries` holds that many.
    pub too_many: bool,
}

impl ReadFile {
    /// Keep one `open` an account: the earliest, and of two on a date the
    /// first in the file. The books open an account once.
    fn keep_the_earliest_opens(&mut self) {
        let mut places: HashMap<String, usize> = HashMap::new();
        let mut kept: Vec<(usize, Open)> = Vec::with_capacity(self.opens.len());
        for (line, open) in std::mem::take(&mut self.opens) {
            match places.get(&open.account) {
                Some(&place) if open.date < kept[place].1.date => kept[place] = (line, open),
                Some(_) => {}
                None => {
                    places.insert(open.account.clone(), kept.len());
                    kept.push((line, open));
                }
            }
        }
        self.opens = kept;
    }

    fn refuse(&mut self, maximum_errors: usize, line: usize, message: String) {
        self.error_total += 1;
        if self.errors.len() < maximum_errors {
            self.errors.push(ParseError {
                line,
                column: 1,
                message,
                kind: ParseErrorKind::UnexpectedToken,
            });
        }
    }
}

/// Read `text` for an import, keeping at most `maximum_errors` errors, and
/// stopping at a transaction past `maximum_entries`.
pub fn read_bean(text: &str, maximum_errors: usize, maximum_entries: usize) -> ReadFile {
    let mut read = ReadFile::default();
    let lines: Vec<&str> = strip_byte_order_mark(text).lines().collect();
    let mut at = 0;
    while at < lines.len() {
        let header = lines[at];
        let starts_a_block = header
            .chars()
            .next()
            .is_some_and(|first| !first.is_whitespace() && !";#*%".contains(first));
        if !starts_a_block {
            // An indented line under no header, after a blank line or a
            // comment at the margin, say: a posting that would be lost.
            let said = header.trim();
            if header.starts_with([' ', '\t']) && !said.is_empty() && !said.starts_with(';') {
                let message = "An indented line that belongs to no entry: a blank line or a \
                    comment at the margin ends the entry above it";
                read.refuse(maximum_errors, at + 1, message.to_owned());
            }
            at += 1;
            continue;
        }
        // A block is its header and the indented lines under it.
        let mut end = at + 1;
        while end < lines.len() && lines[end].starts_with([' ', '\t']) {
            end += 1;
        }
        let mut words = header.split_whitespace();
        let (first, second) = (words.next().unwrap_or_default(), words.next());
        let dated = first.len() == 10 && first.as_bytes()[0].is_ascii_digit();
        let left_out = if dated {
            second.filter(|word| LEFT_OUT_DATED.contains(word))
        } else {
            Some(first).filter(|word| LEFT_OUT_UNDATED.contains(word))
        };
        if let Some(kind) = left_out {
            *read.left_out.entry(kind.to_owned()).or_default() += 1;
        } else if dated {
            match parse_file(&lines[at..end].join("\n")) {
                Ok(directives) => {
                    for directive in directives {
                        match directive {
                            Directive::Transaction(_) if read.entries.len() >= maximum_entries => {
                                read.too_many = true;
                                return read;
                            }
                            Directive::Transaction(entry) => read.entries.push((at + 1, entry)),
                            Directive::Open(open) => read.opens.push((at + 1, open)),
                            _ => {}
                        }
                    }
                }
                Err(errors) => {
                    read.error_total += errors.len();
                    let room = maximum_errors.saturating_sub(read.errors.len());
                    let kept = errors.into_iter().take(room);
                    read.errors.extend(kept.map(|error| ParseError {
                        line: error.line + at,
                        ..error
                    }));
                }
            }
        } else {
            let message = format!("Not a line an import can read: starts with '{first}'");
            read.refuse(maximum_errors, at + 1, message);
        }
        at = end;
    }
    read.keep_the_earliest_opens();
    read
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::serialize::economic_canonical_serialize;

    const FILE: &str = "\u{feff}option \"title\" \"Acme\"\n\
        ; a comment\n\
        2024-01-01 open Assets:Bank USD\n\
        2024-01-01 open Expenses:Food\n\
        \n\
        2024-01-15 * \"Corner Shop\" \"Lunch\" #trip\n\
        \x20 ui-id: \"e1\"\n\
        \x20 Expenses:Food  12.50 USD\n\
        \x20 Assets:Bank\n\
        2024-01-31 balance Assets:Bank  -12.50 USD\n\
        2024-02-01 price USD 0.9 EUR\n\
        2024-02-02 ! \"Dinner\"\n\
        \x20 Expenses:Food  20 USD\n\
        \x20 Assets:Bank  -20 USD\n";

    /// A file's transactions and opens are read with their lines, the rest is
    /// counted and left out, and a block that can't be read is an error with
    /// its line in the whole file, the others still read. What is read is
    /// what the node writes back and reads again.
    ///
    /// Bug-catch: IM-R1 (a balance assertion imported), IM-R2 (an error's line
    /// counted within its block), IM-R3 (an option line refuses the file).
    #[test]
    fn a_file_is_read_for_its_entries_and_opens() {
        let read = read_bean(FILE, 10, 10);
        assert_eq!(read.errors, []);
        let lines: Vec<usize> = read.entries.iter().map(|(line, _)| *line).collect();
        assert_eq!(lines, [6, 12]);
        let opened: Vec<(usize, &str)> = read
            .opens
            .iter()
            .map(|(line, open)| (*line, open.account.as_str()))
            .collect();
        assert_eq!(opened, [(3, "Assets:Bank"), (4, "Expenses:Food")]);
        let left_out: Vec<(&str, usize)> = read
            .left_out
            .iter()
            .map(|(kind, count)| (kind.as_str(), *count))
            .collect();
        assert_eq!(left_out, [("balance", 1), ("option", 1), ("price", 1)]);
        let lunch = &read.entries[0].1;
        assert_eq!(lunch.metadata.get("ui-id").map(String::as_str), Some("e1"));
        assert_eq!(lunch.tags, ["trip"]);
        // Written and read again, an entry is itself.
        for (_, entry) in &read.entries {
            let written = economic_canonical_serialize(&Directive::Transaction(entry.clone()));
            let again = parse_file(&written).expect("reads its own writing");
            assert_eq!(again, [Directive::Transaction(entry.clone())]);
        }

        let broken =
            format!("{FILE}2024-02-03 * \"Broken\"\n  Expenses:Food  twelve USD\nnonsense here\n");
        let read = read_bean(&broken, 1, 10);
        assert_eq!(read.entries.len(), 2);
        assert_eq!(read.error_total, 2);
        assert_eq!(read.errors.len(), 1);
        assert_eq!(read.errors[0].line, 16);
    }

    /// A blank line, or a comment at the margin, ends an entry, as in the
    /// node's own file: an indented line after it belongs to no entry, and is
    /// an error with its line, not a posting dropped without a word. An
    /// indented comment or a line of spaces is nothing. Reading stops at a
    /// transaction past the most asked for, and says so.
    ///
    /// An account the file opens twice is opened once, on the earliest date.
    ///
    /// Bug-catch: IM-R19 (a stray indented line passed over), IM-R20 (no end
    /// to how many entries are read), IM-R21 (an account opened twice kept
    /// twice).
    #[test]
    fn a_line_under_no_entry_is_an_error_and_reading_stops_at_the_most() {
        let split = "2024-01-15 * \"Split\"\n\
            \x20 Expenses:Food  10 USD\n\
            \x20 Assets:Bank  -10 USD\n\
            ; the rest\n\
            \x20 Expenses:Food  5 USD\n\
            \n\
            \x20 Assets:Bank  -5 USD\n\
            \x20 ; an indented comment\n\
            \x20 \n\
            2024-01-16 * \"Whole\"\n\
            \x20 Expenses:Food  1 USD\n\
            \x20 ; a comment within\n\
            \x20 Assets:Bank  -1 USD\n";
        let read = read_bean(split, 10, 10);
        let lines: Vec<usize> = read.errors.iter().map(|error| error.line).collect();
        assert_eq!((lines, read.error_total), (vec![5, 7], 2));
        assert_eq!(read.entries.len(), 2);
        assert_eq!(read.entries[1].1.postings.len(), 2);
        assert!(!read.too_many);

        let read = read_bean(FILE, 10, 1);
        assert!(read.too_many);
        assert_eq!(read.entries.len(), 1);
        assert!(!read_bean(FILE, 10, 2).too_many);

        // An account opened twice, as a node's own file has one opened
        // earlier since: the earliest is kept, in the first one's place.
        let twice = "2024-03-01 open Assets:Bank USD\n\
            2024-01-01 open Expenses:Food\n\
            2024-02-01 open Assets:Bank\n\
            2024-02-01 open Assets:Bank USD,EUR\n";
        let read = read_bean(twice, 10, 10);
        let opened: Vec<(usize, &str, usize)> = read
            .opens
            .iter()
            .map(|(line, open)| (*line, open.account.as_str(), open.currencies.len()))
            .collect();
        assert_eq!(opened, [(3, "Assets:Bank", 0), (2, "Expenses:Food", 0)]);
    }
}
