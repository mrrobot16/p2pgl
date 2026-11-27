//! The company's display label (`docs/build-log/011-web-ui-on-gl-node`,
//! unit 2): "Acme Plumbing LLC" for the ledger `acme`, what a UI shows where
//! the name in the URL would read poorly.
//!
//! A label is a ledger record (`ledger::label_record`), so every node of the
//! company's mesh holds the same ones; the current label is the latest in the
//! order the access list folds in — lamport, then content id — so every node
//! shows the same label, however the records reached it. A record whose
//! label this module would refuse to write (a peer's, or one typed into the
//! `.bean`) is passed over, as the access list passes over a malformed
//! access record.

use ledger::model::Directive;

/// The longest label, in characters: a person's name's limit.
pub const MAXIMUM_LABEL_CHARS: usize = crate::access_list::MAXIMUM_NAME_CHARS;

/// `label` as asked for, without the spaces at either end, or why a company
/// cannot carry it: the rule a person's name follows (1 to
/// [`MAXIMUM_LABEL_CHARS`] characters, no control or invisible formatting
/// character, which would let one company's label read as another's).
pub fn checked(label: &str) -> Result<String, String> {
    let label = label.trim();
    if crate::access_list::is_valid_name(label) {
        Ok(label.to_owned())
    } else {
        Err(format!(
            "a company's label must be 1 to {MAXIMUM_LABEL_CHARS} characters with no control or \
             invisible characters"
        ))
    }
}

/// The current label among `records` (content id, record): the latest well
/// formed one, in lamport then content-id order; none when there is none.
pub fn current<'a>(records: impl IntoIterator<Item = (&'a str, &'a Directive)>) -> Option<String> {
    records
        .into_iter()
        .filter_map(|(identifier, directive)| {
            let Directive::Event(event) = directive else {
                return None;
            };
            let lamport: u64 = event.metadata.get("openledger-lamport")?.parse().ok()?;
            crate::access_list::is_valid_name(&event.description).then_some((
                lamport,
                identifier,
                &event.description,
            ))
        })
        .max_by(|first, second| (first.0, first.1).cmp(&(second.0, second.1)))
        .map(|(_, _, label)| label.clone())
}

#[cfg(test)]
mod tests {
    use super::*;
    use ledger::model::{Event, Metadata};

    fn record(lamport: Option<u64>, label: &str) -> Directive {
        let mut metadata = Metadata::new();
        if let Some(lamport) = lamport {
            metadata.insert("openledger-lamport".to_owned(), lamport.to_string());
        }
        Directive::Event(Event {
            date: chrono::NaiveDate::from_ymd_opt(2026, 11, 25).expect("a date"),
            event_type: ledger::label_record::LABEL_EVENT_TYPE.to_owned(),
            description: label.to_owned(),
            metadata,
        })
    }

    /// The current label is the latest by lamport, then content id — not the
    /// last to arrive — so two nodes that received the same records in
    /// different orders show the same label. A record with no lamport, or
    /// with a label the node would refuse to write, is passed over.
    ///
    /// Bug-catch: take the last record in insertion order and a node that
    /// received an older label late shows it; compare lamports alone and a
    /// tie shows a different label on each node.
    #[test]
    fn the_latest_well_formed_label_is_current_whatever_the_order() {
        let first = record(Some(5), "Acme");
        let second = record(Some(9), "Acme Plumbing LLC");
        let tied = record(Some(9), "Acme Plumbing");
        let no_lamport = record(None, "Unordered");
        let blank = record(Some(20), " ");
        let invisible = record(Some(21), "Acme\u{202E}CLL");
        let records = [
            ("c", &second),
            ("a", &first),
            ("z", &no_lamport),
            ("y", &blank),
            ("x", &invisible),
            ("d", &tied),
        ];
        assert_eq!(current(records).as_deref(), Some("Acme Plumbing"));
        let mut reversed = records;
        reversed.reverse();
        assert_eq!(
            current(reversed).as_deref(),
            Some("Acme Plumbing"),
            "the same on every node"
        );
        assert_eq!(
            current([("a", &first), ("c", &second)]).as_deref(),
            Some("Acme Plumbing LLC")
        );
        assert_eq!(current([("z", &no_lamport)]), None);
        assert_eq!(current([]), None);
    }

    /// A label is trimmed and held to a person's name's rule.
    ///
    /// Bug-catch: skip the check and a label carrying a bidi override reads
    /// as another company's in the UI's company picker.
    #[test]
    fn a_label_follows_a_persons_name_rule() {
        assert_eq!(
            checked("  Acme Plumbing LLC ").as_deref(),
            Ok("Acme Plumbing LLC")
        );
        assert_eq!(checked(&"a".repeat(100)).map(|label| label.len()), Ok(100));
        for refused in [
            "",
            "   ",
            "Acme\nPlumbing",
            "Acme\u{200B}",
            &"a".repeat(101),
        ] {
            assert!(checked(refused).is_err(), "{refused:?}");
        }
    }
}
