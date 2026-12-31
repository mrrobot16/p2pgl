//! Who is calling, the company's label and its fiscal year start
//! (`docs/build-log/011-web-ui-on-gl-node`, units 2 and 7a): the `me` query a
//! UI signs in with, `setLabel` and `setFiscalYearStart`.
//!
//! `me` names the company, says what the caller's key is — a person's role,
//! or the node's operator key — and lists every root field the key may run
//! here: the ones its role allows ([`crate::access_control::field_role`], the
//! rule the role check enforces) less the ones this node's settings refuse
//! (the people fields without an access list and their changes off
//! `auth.adminNodes`, the bank feed's where this node does not hold it, the
//! sandbox tools off the sandbox, the webhook tools without a webhook URL).
//! A UI hides what is not listed, so the list must never offer what the node
//! then refuses. The role rule covers a field added later by itself; the
//! settings' lists below do not: a field a setting refuses joins its list
//! (and `a_field_left_out_for_a_setting_is_one_the_node_refuses`).

use std::sync::{Arc, LazyLock};

use async_graphql::parser::types::{TypeKind, TypeSystemDefinition};
use async_graphql::{Context, Enum, ErrorExtensions, Result, SimpleObject};
use ledger::model::Metadata;
use ledger::service::ServiceError;
use security::signing::{SignableMessage, SignatureProvider};

use super::mutation::{gossip_after_unlock, service_error_to_graphql};
use super::scalars::DateScalar;
use super::SharedLedger;
use crate::access_control::{Caller, CallerIdentifier, Role};
use crate::auth::AccessSource;
use crate::ledger_commit::{
    acquire_write_permit, commit_pending, prepare_or_recover, refuse_if_local_write_cannot_fit,
    LocalWrite,
};

/// The name a ledger's schema serves under: `default`, or the `<name>` of
/// `/ledgers/<name>/graphql`. Schema data, for `me`.
#[derive(Clone, Debug)]
pub struct LedgerName(pub String);

/// What a key is on this company.
#[derive(Enum, Copy, Clone, Debug, PartialEq, Eq)]
pub enum CallerRole {
    Read,
    Write,
    Admin,
    /// The node's own key: everything, on every company of this node.
    Operator,
}

/// Who is calling, and what they may do here.
#[derive(SimpleObject, Debug)]
pub struct Me {
    /// The company's name: the one in the URL.
    pub ledger: String,
    /// The company's display label; none until one is set (show `ledger`).
    pub label: Option<String>,
    /// The company's fiscal year start, `MM-DD`; none until an admin sets
    /// one (011 unit 7a).
    pub fiscal_year_start: Option<String>,
    pub role: CallerRole,
    /// The person's user id; none for the operator key.
    #[graphql(name = "userId")]
    pub user_identifier: Option<String>,
    /// The person's name; none for the operator key.
    pub name: Option<String>,
    /// The last day the key works, in UTC; none when it does not expire.
    pub expires: Option<DateScalar>,
    /// Every root query and mutation of this endpoint the key may run here,
    /// by field name, sorted: left out are those its role forbids and those
    /// this node's settings refuse (the bank connections' fields where Plaid
    /// is off for this company on this node, though not the bank inbox's,
    /// which such a node answers with nothing; the sandbox tools unless
    /// Plaid is in
    /// sandbox, `updateBankWebhooks` and `fireSandboxWebhook` without a
    /// `plaid.webhookUrl`, the people
    /// fields without an access list and their changes off
    /// `auth.adminNodes`). A field listed can still fail on its arguments or
    /// on Plaid itself.
    pub allowed_fields: Vec<String>,
    /// Whether this node holds the company's bank connections (017 unit 4):
    /// Plaid is on for it here. Where it is false, `connectedBanks` and the
    /// bank inbox answer with nothing, and connecting a bank is refused
    /// (`PLAID_NOT_ENABLED`).
    pub bank_feed: bool,
}

/// One root field of a ledger's schema.
struct RootField {
    name: String,
    is_mutation: bool,
}

/// Every query and mutation root field a ledger serves, read once from the
/// schema itself, so a field added later is judged by its role like the rest
/// without anyone remembering it here. Subscriptions are left
/// out: no endpoint serves them.
static ROOT_FIELDS: LazyLock<Vec<RootField>> = LazyLock::new(|| {
    let document = async_graphql::parser::parse_schema(super::schema_builder(true).finish().sdl())
        .expect("the schema's own SDL parses");
    let mut query = "Query".to_owned();
    let mut mutation = "Mutation".to_owned();
    for definition in &document.definitions {
        if let TypeSystemDefinition::Schema(schema) = definition {
            if let Some(name) = &schema.node.query {
                query = name.node.to_string();
            }
            if let Some(name) = &schema.node.mutation {
                mutation = name.node.to_string();
            }
        }
    }
    let mut fields = Vec::new();
    for definition in &document.definitions {
        let TypeSystemDefinition::Type(definition) = definition else {
            continue;
        };
        let type_name = definition.node.name.node.as_str();
        let is_mutation = match type_name {
            name if name == query => false,
            name if name == mutation => true,
            _ => continue,
        };
        if let TypeKind::Object(object) = &definition.node.kind {
            fields.extend(object.fields.iter().map(|field| RootField {
                name: field.node.name.node.to_string(),
                is_mutation,
            }));
        }
    }
    fields
});

/// The people fields (`super::access`, and 013's `super::logins`): refused, `NO_ACCESS_LIST`, by a
/// node without an access list (signing off, or auth off).
pub(crate) const PEOPLE_FIELDS: &[&str] = &[
    "grantAccess",
    "revokeAccess",
    "renameUser",
    "accessList",
    "setUpLogin",
    "removeLogin",
    "logins",
    "setSessionLimit",
    "sessionLimit",
];

/// The people fields that write an access record: refused,
/// `NOT_AN_ADMIN_NODE`, by a node outside `auth.adminNodes`.
pub(crate) const PEOPLE_CHANGE_FIELDS: &[&str] = &["grantAccess", "revokeAccess", "renameUser"];

/// The bank feed's fields (`super::plaid`, `super::bank_inbox`): refused,
/// `PLAID_NOT_ENABLED`, by every node but the one holding this company's
/// bank connections (`plaid.enabled` in its config). Not among them (017
/// unit 4): the inbox's own fields and `connectedBanks`, which such a node
/// answers with nothing (`INBOX_FIELDS`, which the tests list).
pub(crate) const BANK_FEED_FIELDS: &[&str] = &[
    "createPlaidLinkToken",
    "connectBank",
    "disconnectBank",
    "mapBankAccount",
    "refreshBankAccounts",
    "unmapBankAccount",
    "connectSandboxBank",
    "updateBankWebhooks",
    "fireSandboxWebhook",
    "resetSandboxLogin",
    "fetchBankTransactions",
    "syncBank",
];

/// The bank inbox's fields, and the list of banks: every node answers them,
/// one without the company's bank connections with nothing (017 unit 4).
#[cfg(test)]
pub(crate) const INBOX_FIELDS: &[&str] = &[
    "connectedBanks",
    "bankInbox",
    "ignoredBankTransactions",
    "classifyBankTransactions",
    "matchBankTransactions",
    "ignoreBankTransactions",
    "restoreBankTransactions",
];

/// Plaid's sandbox helpers: refused, `PLAID_SANDBOX_ONLY`, unless
/// `plaid.environment` is `sandbox`.
pub(crate) const SANDBOX_FIELDS: &[&str] = &[
    "connectSandboxBank",
    "fireSandboxWebhook",
    "resetSandboxLogin",
];

/// The bank-feed fields that need a `plaid.webhookUrl`: refused,
/// `PLAID_NO_WEBHOOK_URL`, without one.
pub(crate) const WEBHOOK_FIELDS: &[&str] = &["updateBankWebhooks", "fireSandboxWebhook"];

/// What this node's settings refuse, whatever the key.
#[derive(Debug, Clone, Copy)]
struct Settings {
    /// An access list is kept: the people fields work.
    access_list: bool,
    /// This node may write access records (`auth.adminNodes`).
    admin_node: bool,
    /// This node holds the company's bank feed.
    bank_feed: bool,
    /// ... on Plaid's sandbox.
    sandbox: bool,
    /// ... with a `plaid.webhookUrl`.
    webhook_url: bool,
}

/// The root fields `role` may run under `settings`, sorted.
fn allowed_fields(role: Role, settings: Settings) -> Vec<String> {
    let refused = |name: &str| {
        (!settings.access_list && PEOPLE_FIELDS.contains(&name))
            || (!settings.admin_node && PEOPLE_CHANGE_FIELDS.contains(&name))
            || (!settings.bank_feed && BANK_FEED_FIELDS.contains(&name))
            || (!settings.sandbox && SANDBOX_FIELDS.contains(&name))
            || (!settings.webhook_url && WEBHOOK_FIELDS.contains(&name))
    };
    let mut allowed: Vec<String> = ROOT_FIELDS
        .iter()
        .filter(|field| crate::access_control::field_role(&field.name, field.is_mutation) <= role)
        .filter(|field| !refused(&field.name))
        .map(|field| field.name.clone())
        .collect();
    allowed.sort();
    allowed
}

fn refusal(code: &'static str, message: String) -> async_graphql::Error {
    async_graphql::Error::new(message).extend_with(|_, extension| extension.set("code", code))
}

fn ledger_of<'a>(context: &Context<'a>) -> Result<&'a SharedLedger> {
    context
        .data::<SharedLedger>()
        .map_err(|_| refusal("INTERNAL", "Ledger service not initialized".to_owned()))
}

/// `me`: see the module doc.
pub(super) async fn me(context: &Context<'_>) -> Result<Me> {
    let caller = context.data::<Caller>().map_err(|_| {
        refusal(
            "FORBIDDEN",
            "no authenticated caller for this request".to_owned(),
        )
    })?;
    let (label, fiscal_year_start, author) = {
        let service = ledger_of(context)?.read().await;
        (
            crate::company_label::current(service.dag().label_records()),
            crate::fiscal_year::current(service.dag().fiscal_year_records()),
            service.author_identifier().to_owned(),
        )
    };
    let access = context.data_opt::<AccessSource>();
    let plaid = context.data_opt::<Arc<crate::plaid::PlaidService>>();
    let settings = Settings {
        access_list: access.is_some(),
        admin_node: access
            .and_then(|source| source.admin_nodes.as_ref())
            .is_none_or(|nodes| nodes.contains(&author)),
        bank_feed: plaid.is_some(),
        sandbox: plaid.is_some_and(|service| service.is_sandbox()),
        webhook_url: plaid.is_some_and(|service| service.has_webhook_url()),
    };
    let (role, user_identifier, name, expires) = match &caller.who {
        CallerIdentifier::Operator => (CallerRole::Operator, None, None, None),
        CallerIdentifier::User(user_identifier) => {
            let entry = match access {
                Some(source) => source.current().await.users.get(user_identifier).cloned(),
                None => None,
            };
            let role = match caller.role {
                Role::Read => CallerRole::Read,
                Role::Write => CallerRole::Write,
                Role::Admin => CallerRole::Admin,
            };
            (
                role,
                Some(user_identifier.clone()),
                entry.as_ref().map(|entry| entry.name.clone()),
                entry.and_then(|entry| entry.expires).map(DateScalar),
            )
        }
    };
    Ok(Me {
        ledger: context.data_opt::<LedgerName>().map_or_else(
            || crate::config::DEFAULT_LEDGER.to_owned(),
            |name| name.0.clone(),
        ),
        label,
        fiscal_year_start,
        role,
        user_identifier,
        name,
        expires,
        allowed_fields: allowed_fields(caller.role, settings),
        bank_feed: plaid.is_some(),
    })
}

/// `setLabel`: write a label record, as `super::access::change_access`
/// writes an access record — the single-writer permit and the write lock
/// while it is judged and staged, the durable write off the lock, then
/// gossip. The caller is judged again under the lock: an admin revoked or
/// demoted while the request waited sets nothing.
pub(super) async fn set_label(context: &Context<'_>, label: String) -> Result<String> {
    let label = crate::company_label::checked(&label)
        .map_err(|message| service_error_to_graphql(ServiceError::InvalidInput { message }))?;
    write_admin_record(context, AdminRecord::Label, label).await
}

/// `setFiscalYearStart` (011 unit 7a): the company's fiscal year start, as
/// `setLabel` sets the label. Admin only.
pub(super) async fn set_fiscal_year_start(context: &Context<'_>, start: String) -> Result<String> {
    let start = crate::fiscal_year::checked(&start)
        .map_err(|message| service_error_to_graphql(ServiceError::InvalidInput { message }))?;
    write_admin_record(context, AdminRecord::FiscalYear, start).await
}

/// One of the node's records an admin sets (011 units 2 and 7a).
#[derive(Clone, Copy)]
enum AdminRecord {
    Label,
    FiscalYear,
}

impl AdminRecord {
    fn event_type(self) -> &'static str {
        match self {
            AdminRecord::Label => ledger::label_record::LABEL_EVENT_TYPE,
            AdminRecord::FiscalYear => ledger::fiscal_year_record::FISCAL_YEAR_EVENT_TYPE,
        }
    }
}

/// The write path `setLabel` and `setFiscalYearStart` share: `description`,
/// already checked, as a record of `kind`, dated today, by the caller, judged
/// again under the lock (a person must still be an admin then), with a fresh
/// `record` value. Returns `description`.
async fn write_admin_record(
    context: &Context<'_>,
    kind: AdminRecord,
    description: String,
) -> Result<String> {
    let ledger = ledger_of(context)?;
    let by = match context.data::<Caller>().map(|caller| &caller.who) {
        Ok(CallerIdentifier::Operator) => "operator".to_owned(),
        Ok(CallerIdentifier::User(user_identifier)) => user_identifier.clone(),
        Err(_) => {
            return Err(refusal(
                "FORBIDDEN",
                "no authenticated caller for this request".to_owned(),
            ))
        }
    };
    let today = chrono::Utc::now().date_naive();
    let signer = context.data::<Arc<dyn SignatureProvider>>().ok().cloned();
    let access = context.data_opt::<AccessSource>();

    let permit = acquire_write_permit(ledger).await;
    let service = ledger.write().await;
    if by != "operator" {
        let still_admin = match access {
            Some(source) => crate::access_list::AccessList::fold(
                service.dag().access_records(),
                source.admin_nodes.as_deref(),
            )
            .users
            .get(&by)
            .is_some_and(|entry| {
                entry.role == Role::Admin && !entry.expires.is_some_and(|last| today > last)
            }),
            None => false,
        };
        if !still_admin {
            return Err(refusal(
                "FORBIDDEN",
                "this key is no longer an admin's: its access changed while the request waited"
                    .to_owned(),
            ));
        }
    }
    let mut fields = Metadata::new();
    fields.insert("by".to_owned(), by);
    fields.insert(
        ledger::access_record::ACCESS_RECORD_NONCE.to_owned(),
        crate::access_list::new_record_nonce(),
    );
    let mut service = service;
    // T77 / L-71: see `append_transaction`.
    refuse_if_local_write_cannot_fit(
        &service,
        LocalWrite::Event {
            date: today,
            event_type: kind.event_type(),
            description: &description,
            fields: &fields,
        },
        None,
        signer.as_deref(),
    )
    .map_err(service_error_to_graphql)?;
    let sign = |identifier: &str, parents: &str, lamport: &str| {
        signer.as_ref().and_then(|provider| {
            provider.sign(&SignableMessage {
                content_identifier: identifier,
                is_transaction: false,
                parents,
                lamport,
            })
        })
    };
    let content_identifier = match kind {
        AdminRecord::Label => service.record_label_event_staged(today, &description, fields, sign),
        AdminRecord::FiscalYear => {
            service.record_fiscal_year_event_staged(today, &description, fields, sign)
        }
    }
    .map_err(service_error_to_graphql)?;
    // M-39: see `append_transaction`.
    let (service, pending, permit) = prepare_or_recover(ledger, service, false, permit)
        .await
        .map_err(service_error_to_graphql)?;
    // L-18: gossip after the lock is dropped, as every mutation does.
    let to_gossip = service.get_directive(&content_identifier).cloned();
    drop(service);
    commit_pending(ledger, pending, permit)
        .await
        .map_err(service_error_to_graphql)?;
    gossip_after_unlock(context, to_gossip).await;
    Ok(description)
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use axum::http::StatusCode;
    use serde_json::{json, Value};

    use super::*;
    use crate::graphql::access::test_node::{node, TestNode, OPERATOR};

    const ME: &str = "{ me { ledger label role userId name expires allowedFields } }";
    const SET_LABEL: &str = "mutation($label: String!) { setLabel(label: $label) }";
    const GRANT: &str = "mutation($name: String, $role: AccessRole!, $expires: Date) \
        { grantAccess(name: $name, role: $role, expires: $expires) { userId key } }";

    fn code(body: &Value) -> Option<&str> {
        body["errors"][0]["extensions"]["code"].as_str()
    }

    fn listed(me: &Value) -> BTreeSet<String> {
        me["allowedFields"]
            .as_array()
            .expect("a list")
            .iter()
            .map(|field| field.as_str().expect("a name").to_owned())
            .collect()
    }

    /// `me` as `key`: the answer's `me`.
    async fn me_as(node: &TestNode, key: &str) -> Value {
        let (status, body) = node.post(key, json!({ "query": ME })).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert!(body["errors"].is_null(), "{body}");
        body["data"]["me"].clone()
    }

    /// A person granted `role` by the operator: (user id, key).
    async fn person(
        node: &TestNode,
        name: &str,
        role: &str,
        expires: Option<&str>,
    ) -> (String, String) {
        let (_, body) = node
            .post(
                OPERATOR,
                json!({ "query": GRANT, "variables": { "name": name, "role": role, "expires": expires } }),
            )
            .await;
        let granted = &body["data"]["grantAccess"];
        (
            granted["userId"].as_str().expect("{body}").to_owned(),
            granted["key"].as_str().expect("{body}").to_owned(),
        )
    }

    /// What `allowedFields` lists is what the role check lets through: for
    /// every root field the schema has, the role `field_role` gives it is the
    /// role a request of that field alone needs. No name is both a query and
    /// a mutation, so a bare name says which it is; subscriptions are not
    /// listed.
    ///
    /// Bug-catch: list the fields by a rule of their own — leave out
    /// `WRITE_QUERY_FIELDS` — and a read key is offered the bank inbox the
    /// node then refuses it.
    #[test]
    fn every_root_field_is_listed_by_the_rule_the_role_check_enforces() {
        let mut names = BTreeSet::new();
        for field in ROOT_FIELDS.iter() {
            assert!(
                names.insert(field.name.as_str()),
                "{} is both a query and a mutation",
                field.name
            );
            let request = if field.is_mutation {
                format!("mutation {{ {} }}", field.name)
            } else {
                format!("{{ {} }}", field.name)
            };
            let document = async_graphql::parser::parse_query(&request).expect("parses");
            assert_eq!(
                crate::access_control::field_role(&field.name, field.is_mutation),
                crate::access_control::required_role(&document),
                "{}",
                field.name
            );
        }
        for expected in [
            "me",
            "accounts",
            "appendTransaction",
            "setLabel",
            "bankInbox",
            "grantAccess",
        ] {
            assert!(names.contains(expected), "{expected} is a root field");
        }
        assert!(
            !names.contains("transactionAppended"),
            "subscriptions are not listed"
        );
        for name in PEOPLE_FIELDS
            .iter()
            .chain(BANK_FEED_FIELDS)
            .chain(SANDBOX_FIELDS)
        {
            assert!(
                names.contains(name),
                "{name}, left out by a setting, is a root field"
            );
        }
    }

    /// `me` end to end, through the real router and auth: the operator key is
    /// `OPERATOR` with no person and every field this node serves; a person
    /// is their role, id, name and expiry, and is offered exactly the fields
    /// their role may run. On a node without Plaid, no key is offered what
    /// makes or uses a bank connection.
    ///
    /// Bug-catch: report the operator key as an admin and a UI cannot tell
    /// the node's key from a person's; list fields by role alone and every
    /// key is offered the Banks screens on a node that refuses them.
    #[tokio::test]
    async fn me_says_who_is_calling_and_what_they_may_run() {
        let node = node(true, None);
        let operator = me_as(&node, OPERATOR).await;
        assert_eq!(operator["ledger"], "default");
        assert_eq!(operator["label"], Value::Null);
        assert_eq!(operator["role"], "OPERATOR");
        assert_eq!(operator["userId"], Value::Null);
        assert_eq!(operator["name"], Value::Null);
        assert_eq!(operator["expires"], Value::Null);
        let everything = listed(&operator);
        for field in [
            "me",
            "accounts",
            "appendTransaction",
            "grantAccess",
            "accessList",
            "setLabel",
        ] {
            assert!(everything.contains(field), "{field}: {everything:?}");
        }
        for field in BANK_FEED_FIELDS {
            assert!(!everything.contains(*field), "Plaid is off: {field}");
        }
        let sorted: Vec<&String> = everything.iter().collect();
        let as_given: Vec<String> = operator["allowedFields"]
            .as_array()
            .expect("a list")
            .iter()
            .map(|field| field.as_str().expect("a name").to_owned())
            .collect();
        assert_eq!(as_given.iter().collect::<Vec<_>>(), sorted, "sorted");

        for (role, expected) in [
            ("READ", Role::Read),
            ("WRITE", Role::Write),
            ("ADMIN", Role::Admin),
        ] {
            let (user, key) = person(&node, "Ana Ruiz", role, Some("2099-12-31")).await;
            let me = me_as(&node, &key).await;
            assert_eq!(me["role"], role);
            assert_eq!(me["userId"], user.as_str());
            assert_eq!(me["name"], "Ana Ruiz");
            assert_eq!(me["expires"], "2099-12-31");
            let fields = listed(&me);
            let wanted: BTreeSet<String> = everything
                .iter()
                .filter(|name| {
                    let field = ROOT_FIELDS
                        .iter()
                        .find(|field| field.name == **name)
                        .expect("a root field");
                    crate::access_control::field_role(&field.name, field.is_mutation) <= expected
                })
                .cloned()
                .collect();
            assert_eq!(fields, wanted, "{role}");
        }
        let (_, reader) = person(&node, "Bea", "READ", None).await;
        let reader_fields = listed(&me_as(&node, &reader).await);
        assert!(reader_fields.contains("journal") && reader_fields.contains("me"));
        assert!(
            !reader_fields.contains("appendTransaction") && !reader_fields.contains("setLabel")
        );
        assert_eq!(me_as(&node, &reader).await["expires"], Value::Null);
    }

    /// Every field `me` leaves out for a setting is one the node refuses for
    /// it: without an access list the people fields (`NO_ACCESS_LIST`), off
    /// `auth.adminNodes` the people changes (`NOT_AN_ADMIN_NODE`), without
    /// Plaid every field that needs a bank connection (`PLAID_NOT_ENABLED`;
    /// the inbox's own fields and the list of banks are listed there, and
    /// answer with nothing, and `bankFeed` says which it is: 017 unit 4,
    /// IM-R56 to IM-R59 and IM-R65 to IM-R68), on Plaid's
    /// production the sandbox helpers (`PLAID_SANDBOX_ONLY`), without a
    /// `plaid.webhookUrl` `updateBankWebhooks` and `fireSandboxWebhook`
    /// (`PLAID_NO_WEBHOOK_URL`, nothing sent; 0.6.0, the UI's item 16) — and
    /// with Plaid in sandbox and a webhook URL every one of them is listed.
    ///
    /// Bug-catch: drop a field from `BANK_FEED_FIELDS` and a UI shows a
    /// Banks action on a server that cannot run it; leave the sandbox helpers
    /// listed off the sandbox and a production UI offers test-bank buttons;
    /// list `updateBankWebhooks` or `fireSandboxWebhook` without a webhook URL
    /// and the UI offers a button that can only fail (WU-R108, WU-R109);
    /// WU-R110 (on production, the fire said no URL rather than sandbox only).
    #[tokio::test]
    async fn a_field_left_out_for_a_setting_is_one_the_node_refuses() {
        use crate::graphql::plaid::tests::{fixture_with, run};

        let no_access = node(false, None);
        let operator = listed(&me_as(&no_access, OPERATOR).await);
        for field in PEOPLE_FIELDS {
            assert!(!operator.contains(*field), "{field}");
        }
        assert!(
            operator.contains("setLabel"),
            "a label needs no access list"
        );
        for request in [
            r#"mutation { grantAccess(name: "A", role: READ) { key } }"#,
            r#"mutation { revokeAccess(userId: "u_0000000000000001") }"#,
            r#"mutation { renameUser(userId: "u_0000000000000001", name: "A") }"#,
            "{ accessList { userId } }",
        ] {
            let (_, body) = no_access.post(OPERATOR, json!({ "query": request })).await;
            assert_eq!(code(&body), Some("NO_ACCESS_LIST"), "{request}: {body}");
        }

        let elsewhere = node(true, Some(&["another-node"]));
        let operator = listed(&me_as(&elsewhere, OPERATOR).await);
        for field in PEOPLE_CHANGE_FIELDS {
            assert!(!operator.contains(*field), "{field}");
        }
        assert!(operator.contains("accessList"), "the list is still read");
        for request in [
            r#"mutation { grantAccess(name: "A", role: READ) { key } }"#,
            r#"mutation { revokeAccess(userId: "u_0000000000000001") }"#,
            r#"mutation { renameUser(userId: "u_0000000000000001", name: "A") }"#,
        ] {
            let (_, body) = elsewhere.post(OPERATOR, json!({ "query": request })).await;
            assert_eq!(code(&body), Some("NOT_AN_ADMIN_NODE"), "{request}: {body}");
        }

        let bank_feed: [(&str, &str); 19] = [
            ("connectedBanks", "{ connectedBanks { itemId } }"),
            ("bankInbox", "{ bankInbox { total } }"),
            (
                "ignoredBankTransactions",
                "{ ignoredBankTransactions { total } }",
            ),
            (
                "createPlaidLinkToken",
                "mutation { createPlaidLinkToken { linkToken } }",
            ),
            (
                "connectBank",
                r#"mutation { connectBank(publicToken: "public-x") { itemId } }"#,
            ),
            (
                "disconnectBank",
                r#"mutation { disconnectBank(itemId: "item") }"#,
            ),
            (
                "mapBankAccount",
                r#"mutation { mapBankAccount(itemId: "item", accountId: "a", ledgerAccount: "Assets:Bank") { itemId } }"#,
            ),
            (
                "refreshBankAccounts",
                r#"mutation { refreshBankAccounts(itemId: "item") { itemId } }"#,
            ),
            (
                "unmapBankAccount",
                r#"mutation { unmapBankAccount(itemId: "item", accountId: "a") { itemId } }"#,
            ),
            (
                "connectSandboxBank",
                "mutation { connectSandboxBank { itemId } }",
            ),
            ("updateBankWebhooks", "mutation { updateBankWebhooks }"),
            (
                "fireSandboxWebhook",
                r#"mutation { fireSandboxWebhook(itemId: "item") }"#,
            ),
            (
                "resetSandboxLogin",
                r#"mutation { resetSandboxLogin(itemId: "item") }"#,
            ),
            (
                "classifyBankTransactions",
                r#"mutation { classifyBankTransactions(items: [{ transactionId: "t", account: "Expenses:Office" }]) { ok } }"#,
            ),
            (
                "matchBankTransactions",
                r#"mutation { matchBankTransactions(items: [{ transactionId: "t", txid: "0000000000000000000000000000000000000000000000000000000000000000" }]) { ok } }"#,
            ),
            (
                "ignoreBankTransactions",
                r#"mutation { ignoreBankTransactions(items: [{ transactionId: "t" }]) { ok } }"#,
            ),
            (
                "restoreBankTransactions",
                r#"mutation { restoreBankTransactions(transactionIds: ["t"]) { ok } }"#,
            ),
            (
                "fetchBankTransactions",
                r#"mutation { fetchBankTransactions(itemId: "item") { added } }"#,
            ),
            (
                "syncBank",
                r#"mutation { syncBank(itemId: "item") { imported } }"#,
            ),
        ];
        let every = BANK_FEED_FIELDS.iter().chain(INBOX_FIELDS).copied();
        assert_eq!(
            bank_feed
                .iter()
                .map(|(field, _)| *field)
                .collect::<BTreeSet<_>>(),
            every.collect::<BTreeSet<_>>(),
            "one request per bank-feed field"
        );
        let me_of = |body: Value| -> BTreeSet<String> { listed(&body["data"]["me"]) };

        // Without Plaid: what needs a bank connection is left out and
        // refused; the inbox's own fields and the list of banks are listed,
        // and answer with nothing (017 unit 4).
        let off = fixture_with(None).await;
        let body = run(
            &off.schema,
            Role::Admin,
            "{ me { allowedFields bankFeed } }",
        )
        .await;
        assert_eq!(body["data"]["me"]["bankFeed"], false, "{body}");
        let fields = me_of(body);
        for (field, request) in bank_feed {
            let body = run(&off.schema, Role::Admin, request).await;
            if INBOX_FIELDS.contains(&field) {
                assert!(fields.contains(field), "Plaid off: {field}");
                assert!(body["errors"].is_null(), "{field}: {body}");
            } else {
                assert!(!fields.contains(field), "Plaid off: {field}");
                assert_eq!(code(&body), Some("PLAID_NOT_ENABLED"), "{field}: {body}");
            }
        }
        let empty = "{ connectedBanks { itemId } \
            bankInbox(ledgerAccount: \"Assets:Bank\") { total transactions { transactionId } \
            waitingByAccount { waiting } bankChanged } \
            ignoredBankTransactions { total transactions { transactionId } } }";
        let body = run(&off.schema, Role::Admin, empty).await;
        let nothing = json!({ "connectedBanks": [],
            "bankInbox": { "total": 0, "transactions": [], "waitingByAccount": [],
                "bankChanged": 0 },
            "ignoredBankTransactions": { "total": 0, "transactions": [] } });
        assert_eq!(body["data"], nothing, "{body}");
        let refused = "mutation { \
            booked: classifyBankTransactions(items: [{ transactionId: \"t\", \
                account: \"Expenses:Office\" }]) { transactionId ok code } \
            ignored: ignoreBankTransactions(items: [{ transactionId: \"t\" }]) { ok code } \
            restored: restoreBankTransactions(transactionIds: [\"t\"]) { ok code } }";
        let body = run(&off.schema, Role::Admin, refused).await;
        let each = json!({
            "booked": [{ "transactionId": "t", "ok": false, "code": "NOT_IN_INBOX" }],
            "ignored": [{ "ok": false, "code": "NOT_IN_INBOX" }],
            "restored": [{ "ok": false, "code": "NOT_IGNORED" }] });
        assert_eq!(body["data"], each, "{body}");

        let production = fixture_with(Some(crate::config::PlaidConfiguration {
            environment: crate::config::PlaidEnvironment::Production,
            ..crate::plaid::tests::enabled()
        }))
        .await;
        let fields = me_of(run(&production.schema, Role::Admin, "{ me { allowedFields } }").await);
        for (field, request) in bank_feed {
            if SANDBOX_FIELDS.contains(&field) {
                assert!(!fields.contains(field), "production: {field}");
                let body = run(&production.schema, Role::Admin, request).await;
                assert_eq!(code(&body), Some("PLAID_SANDBOX_ONLY"), "{field}: {body}");
            } else {
                assert_eq!(
                    fields.contains(field),
                    !WEBHOOK_FIELDS.contains(&field),
                    "production, no webhook URL: {field}"
                );
            }
        }

        // No `plaid.webhookUrl` (the mock's default): `updateBankWebhooks`
        // and `fireSandboxWebhook` (0.6.0, the UI's api-gaps item 16) are
        // left out, and refused with nothing sent to Plaid.
        let sandbox = fixture_with(Some(crate::plaid::tests::enabled())).await;
        let body = run(
            &sandbox.schema,
            Role::Admin,
            "{ me { allowedFields bankFeed } }",
        )
        .await;
        assert_eq!(body["data"]["me"]["bankFeed"], true, "{body}");
        let fields = me_of(body);
        // By what the node does, not by `WEBHOOK_FIELDS`, the list `me`
        // reads (checked against itself, dropping a field from it went
        // unnoticed): a field listed is not refused for want of a URL, one
        // left out is.
        for (field, request) in bank_feed {
            let body = run(&sandbox.schema, Role::Admin, request).await;
            assert_eq!(
                code(&body) == Some("PLAID_NO_WEBHOOK_URL"),
                !fields.contains(field),
                "sandbox without a webhook URL, {field}: {body}"
            );
        }
        for path in ["/item/webhook/update", "/sandbox/item/fire_webhook"] {
            assert!(sandbox.mock.body_of(path).is_none(), "{path} sent");
        }

        let with_webhooks = fixture_with(Some(crate::config::PlaidConfiguration {
            webhook_url: Some("https://node.example/ledgers/acme/plaid/webhook".to_owned()),
            ..crate::plaid::tests::enabled()
        }))
        .await;
        let fields = me_of(
            run(
                &with_webhooks.schema,
                Role::Admin,
                "{ me { allowedFields } }",
            )
            .await,
        );
        for field in BANK_FEED_FIELDS.iter().chain(INBOX_FIELDS) {
            assert!(
                fields.contains(*field),
                "sandbox with a webhook URL: {field}"
            );
        }
    }

    /// An admin sets the label; every `me` shows it, trimmed, and the last
    /// one set wins; it is a record in the books, so a reboot shows it too.
    /// A write key may not set it, and a label a person's name could not be
    /// is refused, `INVALID_INPUT`, with nothing written.
    ///
    /// Bug-catch: leave `setLabel` out of `ADMIN_FIELDS` and a bookkeeper can
    /// rename the company for everyone.
    #[tokio::test]
    async fn an_admin_sets_the_label_and_me_shows_it() {
        let node = node(true, None);
        let (_, admin) = person(&node, "Ana", "ADMIN", None).await;
        let (_, writer) = person(&node, "Bea", "WRITE", None).await;
        let set = |key: String, label: &'static str| {
            let node = &node;
            async move {
                node.post(
                    &key,
                    json!({ "query": SET_LABEL, "variables": { "label": label } }),
                )
                .await
                .1
            }
        };
        let body = set(admin.clone(), "  Acme  ").await;
        assert_eq!(body["data"]["setLabel"], "Acme", "{body}");
        assert_eq!(me_as(&node, &writer).await["label"], "Acme");
        let body = set(admin.clone(), "Acme Plumbing LLC").await;
        assert!(body["errors"].is_null(), "{body}");
        assert_eq!(me_as(&node, OPERATOR).await["label"], "Acme Plumbing LLC");

        let body = set(writer.clone(), "Mine now").await;
        assert_eq!(code(&body), Some("FORBIDDEN"), "{body}");
        assert!(
            body["errors"][0]["message"]
                .as_str()
                .is_some_and(|message| message.contains("needs admin")),
            "refused by the role check, before anything runs: {body}"
        );
        assert!(
            !listed(&me_as(&node, &writer).await).contains("setLabel"),
            "a write key is not offered it"
        );
        for refused in ["", "  ", "Acme\u{202E}", "Acme\nPlumbing"] {
            let (_, body) = node
                .post(
                    &admin,
                    json!({ "query": SET_LABEL, "variables": { "label": refused } }),
                )
                .await;
            assert_eq!(code(&body), Some("INVALID_INPUT"), "{refused:?}: {body}");
        }
        let (_, body) = node
            .post(
                &admin,
                json!({ "query": SET_LABEL, "variables": { "label": "a".repeat(101) } }),
            )
            .await;
        assert_eq!(code(&body), Some("INVALID_INPUT"), "{body}");
        assert_eq!(me_as(&node, OPERATOR).await["label"], "Acme Plumbing LLC");
        assert_eq!(
            node.ledger.read().await.dag().label_records().count(),
            2,
            "only the two set"
        );

        let rebooted = ledger::service::LedgerService::boot(
            node.directory.path().join("access.bean"),
            "test-node".to_owned(),
        )
        .expect("reboot");
        assert_eq!(
            crate::company_label::current(rebooted.dag().label_records()).as_deref(),
            Some("Acme Plumbing LLC")
        );
    }

    /// An admin revoked while their `setLabel` waited sets nothing: the role
    /// check passed when the request was parsed, and the resolver judges the
    /// caller again against the access list under the write lock.
    ///
    /// Bug-catch: trust the role judged at parse time and a revoked admin's
    /// queued request still renames the company.
    #[tokio::test]
    async fn an_admin_revoked_while_waiting_sets_no_label() {
        let node = node(true, None);
        let (user, _) = person(&node, "Ana", "ADMIN", None).await;
        let (_, body) = node
            .post(
                OPERATOR,
                json!({ "query": format!(r#"mutation {{ revokeAccess(userId: "{user}") }}"#) }),
            )
            .await;
        assert!(body["errors"].is_null(), "{body}");
        let caller = Caller {
            who: CallerIdentifier::User(user),
            role: Role::Admin,
        };
        let response = node
            .schema
            .execute(
                async_graphql::Request::new(r#"mutation { setLabel(label: "Mine") }"#).data(caller),
            )
            .await;
        let body = serde_json::to_value(&response).expect("json");
        assert_eq!(code(&body), Some("FORBIDDEN"), "{body}");
        assert_eq!(node.ledger.read().await.dag().label_records().count(), 0);
    }
}
