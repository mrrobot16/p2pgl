//! A request measured before async-graphql reads it
//! (`docs/build-log/011-web-ui-on-gl-node`, unit 7c).
//!
//! async-graphql 7.2 judges a request's weight last. Before that, with a key of
//! any role, a small request could stop the node:
//!
//! * its parser recurses once a bracket, with no limit: 2 KB of `[` ran a
//!   debug build out of stack, which ends the process. Its rules do the same
//!   along a chain of fragments that no operation uses;
//! * it follows a fragment again wherever it is spread. Fragments that each
//!   spread the next ten times took ten times longer a level: 714 bytes held a
//!   thread for nine seconds (a debug build);
//! * it reports each repeated argument once for every later field of that
//!   name, puts names of any length in its errors, and copies an argument's
//!   value wherever its variable or its fragment is used.
//!
//! And the weight leaves out `__typename` and the length of an alias, which
//! are answered in every row. So a request is measured here first: its text,
//! and then each of its fragments once.

use std::collections::HashMap;
use std::sync::Arc;

use async_graphql::extensions::{
    Extension, ExtensionContext, ExtensionFactory, NextPrepareRequest,
};
use async_graphql::parser::parse_query;
use async_graphql::parser::types::{Directive, ExecutableDocument, Selection, SelectionSet};
use async_graphql::{Name, Positioned, Request, ServerError, ServerResult, Value, Variables};
use async_graphql_value::Value as WrittenValue;

use super::GRAPHQL_MAXIMUM_COMPLEXITY;

/// The longest query text, its variables aside. A client sends large data as
/// variables; an entry of 1,000 postings written into the text fits too.
const MAXIMUM_TEXT_BYTES: usize = 256 * 1024;

/// How deep brackets nest in the text, of any kind. GraphiQL's introspection
/// query nests about 15.
const MAXIMUM_BRACKETS: usize = 64;

/// How deep selections nest, fragments followed: async-graphql's own limit,
/// about. Here it also ends a fragment that spreads itself.
const MAXIMUM_NESTING: usize = 32;

/// The most `__typename`s and fragments inside one field of the root, the
/// fragments written out. They weigh nothing and are worked out in every row,
/// so they have limits of their own. A client that adds `__typename` to every
/// object uses about ten.
const MAXIMUM_UNWEIGHED_PER_ROOT_FIELD: usize = 64;

/// The most of them in a whole request, written out: as many as its fields.
const MAXIMUM_UNWEIGHED: usize = GRAPHQL_MAXIMUM_COMPLEXITY;

const MAXIMUM_OPERATIONS: usize = 32;

/// Variables one operation declares: each use of one is looked up among them.
const MAXIMUM_VARIABLES: usize = 256;

/// Arguments of one field or directive. The most any field has is under 16.
const MAXIMUM_ARGUMENTS: usize = 32;

/// Bytes in a name. The answer repeats an alias in every row, and the rules
/// put other names in their errors.
const MAXIMUM_NAME_BYTES: usize = 128;

/// Uses of variables, as written, times the operations: the rules judge each
/// use for each operation.
const MAXIMUM_VARIABLE_USES: usize = 65_536;

/// What a request's arguments may come to with its fragments written out, past
/// one use of each variable, in the units of [`size_of`]. Each unit written in
/// the text is at least a byte of it, so arguments used once always fit.
const MAXIMUM_VALUES: usize = MAXIMUM_TEXT_BYTES;

/// Refuses a request that would cost a great deal before its weight is judged.
pub(crate) struct RequestShape;

impl ExtensionFactory for RequestShape {
    fn create(&self) -> Arc<dyn Extension> {
        Arc::new(RequestShapeExtension)
    }
}

struct RequestShapeExtension;

#[async_graphql::async_trait::async_trait]
impl Extension for RequestShapeExtension {
    async fn prepare_request(
        &self,
        context: &ExtensionContext<'_>,
        request: Request,
        next: NextPrepareRequest<'_>,
    ) -> ServerResult<Request> {
        let mut request = next.run(context, request).await?;
        check_text(&request.query)?;
        let document = parse_query(&request.query)?;
        check(&document, &request.variables)?;
        request.set_parsed_query(document);
        Ok(request)
    }
}

fn refused(message: &str) -> ServerError {
    ServerError::new(message, None)
}

/// Judges the text before the parser recurses into it: its length, how deep its
/// brackets nest, and its names. A string or a comment holds neither.
fn check_text(text: &str) -> ServerResult<()> {
    if text.len() > MAXIMUM_TEXT_BYTES {
        return Err(refused(
            "The query's text is too long: send its data as variables.",
        ));
    }
    let bytes = text.as_bytes();
    let (mut at, mut open, mut name) = (0, 0_usize, 0);
    while let Some(byte) = bytes.get(at) {
        name = match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'_' => name + 1,
            _ => 0,
        };
        if name > MAXIMUM_NAME_BYTES {
            return Err(refused("A name in the query is longer than 128 bytes."));
        }
        match byte {
            b'{' | b'[' | b'(' => {
                open += 1;
                if open > MAXIMUM_BRACKETS {
                    return Err(refused("The query is nested too deep."));
                }
            }
            b'}' | b']' | b')' => open = open.saturating_sub(1),
            b'#' => {
                while !matches!(bytes.get(at), None | Some(b'\n' | b'\r')) {
                    at += 1;
                }
            }
            b'"' => {
                at = after_string(bytes, at)
                    .ok_or_else(|| refused("A string in the query has no end."))?;
                continue;
            }
            _ => {}
        }
        at += 1;
    }
    Ok(())
}

/// Where the string that starts at `start` ends, or `None` where it doesn't.
fn after_string(bytes: &[u8], start: usize) -> Option<usize> {
    const BLOCK: &[u8] = b"\"\"\"";
    let mut at = start;
    if bytes[at..].starts_with(BLOCK) {
        at += BLOCK.len();
        loop {
            let rest = bytes.get(at..).filter(|rest| !rest.is_empty())?;
            if rest.starts_with(BLOCK) {
                return Some(at + BLOCK.len());
            }
            at += if rest.starts_with(b"\\\"\"\"") { 4 } else { 1 };
        }
    }
    at += 1;
    loop {
        match bytes.get(at)? {
            b'"' => return Some(at + 1),
            b'\n' | b'\r' => return None,
            b'\\' => at += 2,
            _ => at += 1,
        }
    }
}

/// A value's size: one for each value in it, and each byte of its text.
fn size_of(value: &Value) -> usize {
    1 + match value {
        Value::String(text) => text.len(),
        Value::Enum(name) => name.len(),
        Value::Binary(bytes) => bytes.len(),
        Value::List(values) => values.iter().map(size_of).sum(),
        Value::Object(fields) => fields
            .iter()
            .map(|(name, value)| name.len() + size_of(value))
            .sum(),
        _ => 0,
    }
}

/// What a selection set holds with its fragments written out.
#[derive(Clone, Copy, Default)]
struct Size {
    /// Fields, which async-graphql weighs: one each at least.
    fields: usize,
    /// `__typename`s and fragments, which it does not.
    unweighed: usize,
    /// Those of them in one field of the root.
    unweighed_here: usize,
    /// The arguments and directives, in the units of [`size_of`].
    values: usize,
}

impl Size {
    const FIELD: Size = Size {
        fields: 1,
        unweighed: 0,
        unweighed_here: 0,
        values: 0,
    };
    const UNWEIGHED: Size = Size {
        fields: 0,
        unweighed: 1,
        unweighed_here: 1,
        values: 0,
    };

    fn add(&mut self, other: Size) -> ServerResult<()> {
        self.fields = self.fields.saturating_add(other.fields);
        self.unweighed = self.unweighed.saturating_add(other.unweighed);
        self.unweighed_here = self.unweighed_here.saturating_add(other.unweighed_here);
        self.values = self.values.saturating_add(other.values);
        if self.fields > GRAPHQL_MAXIMUM_COMPLEXITY {
            return Err(refused("Query is too complex: it selects too many fields."));
        }
        if self.unweighed > MAXIMUM_UNWEIGHED
            || self.unweighed_here > MAXIMUM_UNWEIGHED_PER_ROOT_FIELD
        {
            return Err(refused(
                "Query is too complex: it uses __typename and fragments too many times.",
            ));
        }
        Ok(())
    }
}

fn check(document: &ExecutableDocument, variables: &Variables) -> ServerResult<()> {
    let operations = document.operations.iter().count();
    if operations > MAXIMUM_OPERATIONS {
        return Err(refused("The request holds too many operations."));
    }
    let mut given: HashMap<&str, usize> = variables
        .iter()
        .map(|(name, value)| (name.as_str(), size_of(value)))
        .collect();
    for (_, operation) in document.operations.iter() {
        let definitions = &operation.node.variable_definitions;
        if definitions.len() > MAXIMUM_VARIABLES {
            return Err(refused("The operation declares too many variables."));
        }
        for definition in definitions {
            let default = definition.node.default_value.as_ref();
            let default = default.map_or(0, |value| size_of(&value.node));
            let size = given.entry(definition.node.name.node.as_str()).or_default();
            *size = default.max(*size);
        }
    }
    // Each used once is always taken, whatever its size.
    let once = given.values().sum::<usize>();
    let mut measuring = Measuring {
        document,
        given,
        variable_uses: 0,
        fragments: HashMap::new(),
    };
    let mut total = Size::default();
    for (_, operation) in document.operations.iter() {
        let operation = &operation.node;
        total.add(measuring.directives(&operation.directives)?)?;
        let mut size = measuring.selection_set(&operation.selection_set.node, 0, true)?;
        size.unweighed_here = 0;
        total.add(size)?;
    }
    if total.values > once.saturating_add(MAXIMUM_VALUES)
        || measuring.variable_uses.saturating_mul(operations) > MAXIMUM_VARIABLE_USES
    {
        return Err(refused(
            "The request uses variables or arguments too many times.",
        ));
    }
    // The rules refuse one that isn't used too, but walk it first.
    if measuring.fragments.len() < document.fragments.len() {
        return Err(refused("The request holds a fragment it doesn't use."));
    }
    Ok(())
}

struct Measuring<'a> {
    document: &'a ExecutableDocument,
    /// Each variable's size: its value's or its default's, the larger.
    given: HashMap<&'a str, usize>,
    /// Uses of variables, as written.
    variable_uses: usize,
    /// Each fragment's size, once measured.
    fragments: HashMap<&'a str, Size>,
}

impl<'a> Measuring<'a> {
    /// `root`: the set is an operation's own, or a fragment's spread there. A
    /// fragment fits one type, so it is at the root wherever it is spread.
    fn selection_set(
        &mut self,
        set: &'a SelectionSet,
        nesting: usize,
        root: bool,
    ) -> ServerResult<Size> {
        if nesting > MAXIMUM_NESTING {
            return Err(refused("The query is nested too deep."));
        }
        let mut size = Size::default();
        for selection in &set.items {
            match &selection.node {
                Selection::Field(field) => {
                    let field = &field.node;
                    let typename = field.name.node == "__typename";
                    if typename && field.alias.is_some() {
                        return Err(refused("__typename cannot be given an alias."));
                    }
                    size.add(if typename {
                        Size::UNWEIGHED
                    } else {
                        Size::FIELD
                    })?;
                    size.add(self.arguments(&field.arguments)?)?;
                    size.add(self.directives(&field.directives)?)?;
                    let set = &field.selection_set.node;
                    let mut inside = self.selection_set(set, nesting + 1, false)?;
                    if root {
                        inside.unweighed_here = 0;
                    }
                    size.add(inside)?;
                }
                Selection::InlineFragment(fragment) => {
                    let fragment = &fragment.node;
                    size.add(Size::UNWEIGHED)?;
                    size.add(self.directives(&fragment.directives)?)?;
                    size.add(self.selection_set(
                        &fragment.selection_set.node,
                        nesting + 1,
                        root,
                    )?)?;
                }
                Selection::FragmentSpread(spread) => {
                    size.add(Size::UNWEIGHED)?;
                    size.add(self.directives(&spread.node.directives)?)?;
                    size.add(self.fragment(&spread.node.fragment_name.node, nesting + 1, root)?)?;
                }
            }
        }
        Ok(size)
    }

    /// Measured once, so the time is the request's own length, whatever its
    /// fragments come to.
    fn fragment(&mut self, name: &'a Name, nesting: usize, root: bool) -> ServerResult<Size> {
        if let Some(size) = self.fragments.get(name.as_str()) {
            return Ok(*size);
        }
        // One that isn't defined is refused by the rules.
        let Some(fragment) = self.document.fragments.get(name) else {
            return Ok(Size::default());
        };
        let mut size = self.directives(&fragment.node.directives)?;
        size.add(self.selection_set(&fragment.node.selection_set.node, nesting, root)?)?;
        self.fragments.insert(name.as_str(), size);
        Ok(size)
    }

    fn directives(&mut self, directives: &[Positioned<Directive>]) -> ServerResult<Size> {
        let mut size = Size {
            values: directives.len(),
            ..Size::default()
        };
        for directive in directives {
            size.add(self.arguments(&directive.node.arguments)?)?;
        }
        Ok(size)
    }

    fn arguments(
        &mut self,
        arguments: &[(Positioned<Name>, Positioned<WrittenValue>)],
    ) -> ServerResult<Size> {
        if arguments.len() > MAXIMUM_ARGUMENTS {
            return Err(refused("A field is given too many arguments."));
        }
        let mut values = 0_usize;
        for (_, value) in arguments {
            values = values.saturating_add(self.size_written(&value.node));
        }
        Ok(Size {
            values,
            ..Size::default()
        })
    }

    /// [`size_of`] for a value in the text, each variable in it as large as
    /// what it stands for.
    fn size_written(&mut self, value: &WrittenValue) -> usize {
        let inside = match value {
            WrittenValue::Variable(name) => {
                self.variable_uses += 1;
                self.given.get(name.as_str()).copied().unwrap_or(0)
            }
            WrittenValue::String(text) => text.len(),
            WrittenValue::List(values) => values.iter().fold(0, |size: usize, value| {
                size.saturating_add(self.size_written(value))
            }),
            WrittenValue::Object(fields) => fields.values().fold(0, |size: usize, value| {
                size.saturating_add(self.size_written(value))
            }),
            _ => 0,
        };
        inside.saturating_add(1)
    }
}

#[cfg(test)]
mod tests {
    use async_graphql::{Request, Variables};
    use serde_json::json;

    use super::{check_text, MAXIMUM_TEXT_BYTES};
    use crate::graphql::{build_schema, ExecuteAsOperator};

    /// The message `request` is refused with, or `None` where it is answered.
    async fn refusal(request: impl Into<Request>) -> Option<String> {
        let response = build_schema().execute_as_operator(request).await;
        response.errors.first().map(|error| error.message.clone())
    }

    async fn assert_refused(request: impl Into<Request>, because: &str) {
        let refused = refusal(request).await.expect(because);
        assert!(refused.contains(because), "{because}: {refused}");
    }

    /// `levels` fragments, each spreading the next twice, the last `last`.
    fn doubling(levels: usize, last: &str) -> String {
        let mut query = String::from("{ health { ...F0 } }");
        for level in 0..levels {
            let next = level + 1;
            query.push_str(&format!(
                " fragment F{level} on Health {{ ...F{next} ...F{next} }}"
            ));
        }
        query + &format!(" fragment F{levels} on Health {{ {last} }}")
    }

    /// 011 unit 7c: a short request whose fragments come to a great deal is
    /// refused in the time it takes to read it, and so is one that spreads
    /// itself, or holds a fragment nothing uses (the rules follow a chain of
    /// those until the stack runs out). Thirteen levels: 8,192 fragments, a
    /// second or so for a node that writes them out, where thirty would be
    /// days.
    ///
    /// Bug-catch: WU-R271 (no limit on what weighs nothing), WU-R285 (none
    /// in all), WU-R286 (one for each object instead), WU-R275 (none on
    /// the fields written out), WU-R276 (selections nested
    /// twice as deep), WU-R277 (an unused one left to the rules).
    #[tokio::test]
    async fn fragments_are_measured_before_they_are_written_out() {
        for last in ["__typename", "status"] {
            assert_refused(doubling(13, last), "fragments too many times").await;
        }
        let status = "status ".repeat(100);
        let spread = "health { ...F } ".repeat(50);
        let wide = format!("{{ {spread} }} fragment F on Health {{ {status} }}");
        assert_refused(wide, "too many fields").await;
        let itself = "{ health { ...F } } fragment F on Health { status ...F }";
        assert_refused(itself, "nested too deep").await;
        let chain: String = (0..40)
            .map(|link| format!("fragment F{link} on Health {{ ...F{} }} ", link + 1))
            .collect();
        let long = format!("{{ health {{ ...F0 }} }} {chain} fragment F40 on Health {{ status }}");
        assert_refused(long, "nested too deep").await;
        let unused = "{ health { status } } fragment F on Health { status }";
        assert_refused(unused, "a fragment it doesn't use").await;
        // 64 in each of 65 fields: too many in all.
        let typenames = "__typename ".repeat(64);
        let each: String = (0..65)
            .map(|alias| format!("a{alias}: health {{ {typenames} }} "))
            .collect();
        assert_refused(format!("{{ {each} }}"), "fragments too many times").await;
        // 80 in one, though only two in each object of it.
        let objects = "postings { __typename __typename } ".repeat(40);
        assert_refused(
            format!("{{ journal {{ {objects} }} }}"),
            "fragments too many times",
        )
        .await;
        assert_eq!(refusal(doubling(4, "__typename status")).await, None);
    }

    /// 011 unit 7c: `__typename` weighs nothing, so it cannot be repeated
    /// under aliases. As clients add it, once in each object and in each
    /// fragment, it is answered. The node's endpoint measures a request too.
    ///
    /// Bug-catch: WU-R272 (an alias taken, and one request repeats it in every
    /// row of a journal), WU-R274 (the node's endpoint left out).
    #[tokio::test]
    async fn typename_is_answered_but_not_under_an_alias() {
        assert_refused("{ journal { one: __typename } }", "alias").await;
        let node = crate::ledger_admin::node_schema_builder(false).finish();
        let response = node.execute("{ one: __typename }").await;
        assert!(!response.errors.is_empty(), "the node's endpoint");
        let ordinary = "{ __typename health { __typename ...Status } } \
                        fragment Status on Health { __typename status }";
        assert_eq!(refusal(ordinary).await, None);
        // A request of many objects, each with its own.
        let many: String = (0..100)
            .map(|alias| format!("a{alias}: health {{ __typename status }} "))
            .collect();
        assert_eq!(refusal(format!("{{ {many} }}")).await, None);
    }

    /// 011 unit 7c: the parser recurses once a bracket, so the text is judged
    /// first. Brackets in a string or a comment are only text, however the
    /// string is written; a string with no end is refused, since the parser
    /// could read what follows it otherwise.
    ///
    /// Bug-catch: WU-R278 (brackets not counted, and the stack runs out);
    /// WU-R279 (a string's brackets counted, and a memo is refused), WU-R283 (a
    /// name of any length), WU-R289 (text of any length).
    #[test]
    fn brackets_are_counted_outside_strings_and_comments() {
        let many = "[".repeat(65);
        for text in [
            format!("{{ a(b: {many}"),
            format!("\"\" {many}"),
            format!("\"\\\\\" {many}"),
            format!("\"\"\" \\\"\"\" \"\"\" {many}"),
            format!("# \"\n {many}"),
            format!("# \"\r {many}"),
            format!("\"{many}"),
            format!("\"{many}\n\""),
            format!("\"\"\"{many}\""),
            format!("\"\"\"{many}\\\"\"\""),
            " ".repeat(MAXIMUM_TEXT_BYTES + 1),
            "a".repeat(129),
        ] {
            let start: String = text.chars().take(20).collect();
            assert!(check_text(&text).is_err(), "{start}");
        }
        for text in [
            "[]".repeat(1_000),
            format!("\"{many}\""),
            format!("\"\\\"{many}\""),
            format!("\"\"\"{many} \" \\\"\"\" {many}\"\"\""),
            format!("# {many}"),
            format!("\"{}\"", "a".repeat(129)),
            "a".repeat(128),
        ] {
            assert!(check_text(&text).is_ok(), "{text}");
        }
    }

    /// 011 unit 7c: the parser's recursion into as many brackets as the check
    /// lets through fits half a worker thread's stack.
    ///
    /// Bug-catch: raise `MAXIMUM_BRACKETS` to 2,000 and the stack runs out.
    #[test]
    fn the_brackets_let_through_fit_the_stack() {
        let nested = |open: &str, inside: &str, close: &str, levels: usize| {
            format!("{}{inside}{}", open.repeat(levels), close.repeat(levels))
        };
        let most = super::MAXIMUM_BRACKETS;
        for text in [
            format!("{{ a(b: {}) }}", nested("[", "1", "]", most - 2)),
            format!("{{ a(b: {}) }}", nested("{a: ", "1", "}", most - 2)),
            format!("query($a: {}) {{ a }}", nested("[", "Int", "]", most - 1)),
            nested("{ a ", "", "}", most),
        ] {
            assert!(check_text(&text).is_ok(), "{text}");
            std::thread::Builder::new()
                .stack_size(1024 * 1024)
                .spawn(move || drop(async_graphql::parser::parse_query(text)))
                .expect("a thread")
                .join()
                .expect("parsed or refused");
        }
    }

    /// 011 unit 7c: what async-graphql multiplies before it weighs a request:
    /// arguments repeated, operations, a variable or a fragment's arguments used
    /// again and again.
    ///
    /// Bug-catch: WU-R280 (repeated arguments taken), WU-R281 (operations
    /// without a limit), WU-R282 (a large value copied at each use),
    /// WU-R287 (a default not counted), WU-R288 (uses judged for each
    /// operation), WU-R284 (declarations without a
    /// limit).
    #[tokio::test]
    async fn what_a_request_multiplies_is_limited() {
        let arguments = "x: 1 ".repeat(33);
        assert_refused(
            format!("{{ health({arguments}) {{ status }} }}"),
            "too many arguments",
        )
        .await;
        let operations: String = (0..33)
            .map(|number| format!("query q{number} {{ health {{ status }} }} "))
            .collect();
        assert_refused(operations, "too many operations").await;
        let declared: String = (0..257).map(|number| format!("$v{number}: Int ")).collect();
        assert_refused(
            format!("query({declared}) {{ health {{ status }} }}"),
            "too many variables",
        )
        .await;
        let directives = "@include(if: true) ".repeat(5_000);
        let spread = "health { ...F } ".repeat(64);
        assert_refused(
            format!("{{ {spread} }} fragment F on Health {{ status {directives} }}"),
            "too many times",
        )
        .await;
        let used = "$v ".repeat(40_000);
        assert_refused(
            format!(
                "query one {{ journal(tags: [{used}]) {{ txid }} }} query two {{ __typename }}"
            ),
            "too many times",
        )
        .await;
        let default = "0 ".repeat(5_000);
        let used = "$v ".repeat(1_000);
        assert_refused(
            format!("query($v: Date = [{default}]) {{ journal(tags: [{used}]) {{ txid }} }}"),
            "too many times",
        )
        .await;

        let uses = |times: usize, length: usize| {
            let names: String = (0..times)
                .map(|alias| format!("a{alias}: account(name: $name) {{ account }} "))
                .collect();
            Request::new(format!("query($name: String!) {{ {names} }}"))
                .variables(Variables::from_json(json!({ "name": "a".repeat(length) })))
        };
        assert_refused(uses(4, 100_000), "too many times").await;
        assert_eq!(refusal(uses(1, 1_000_000)).await, None, "one use, any size");
        assert_eq!(refusal(uses(100, 100)).await, None);
    }
}
