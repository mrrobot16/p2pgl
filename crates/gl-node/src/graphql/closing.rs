//! Closed periods (`docs/build-log/023-closed-periods`): the company's
//! closing date, every move of it, and `setClosingDate`, which moves it.

use std::sync::Arc;

use async_graphql::{ComplexObject, Context, Result, SimpleObject};
use ledger::cleared_record::{MARKED_AT, MAXIMUM_ORDER};
use ledger::closing_record::{
    body, may_close_through, ClosingChange, CLOSING_EVENT_TYPE, CLOSING_ORDER,
};
use ledger::model::Metadata;
use security::signing::{SignableMessage, SignatureProvider};

use super::cleared::caller_name;
use super::mutation::{gossip_after_unlock, service_error_to_graphql};
use super::plaid::{ledger, refused};
use super::reconciliation::user_of;
use super::scalars::DateScalar;
use super::types::name_of;
use crate::ledger_commit::{
    acquire_write_permit, commit_pending, prepare_or_recover, refuse_if_local_write_cannot_fit,
    LocalWrite,
};

/// One move of the company's closing date (023).
#[derive(SimpleObject, Clone, Debug, Default)]
#[graphql(complex)]
pub struct ClosingDateChange {
    /// The date this move closed the books through. Null: it took the
    /// closing date off, and every period was open.
    pub closing_date: Option<DateScalar>,
    /// The closing date before it. Null: every period was open. Earlier
    /// than `closingDate`: moved forward; later: reopened.
    pub previous: Option<DateScalar>,
    /// The user id of who made it. Null: a node's operator key, or a
    /// record that doesn't say.
    pub by: Option<String>,
    /// When, in UTC, by the clock of the server it was made on. Null: a
    /// record typed into the `.bean` without it.
    pub at: Option<String>,
}

#[ComplexObject]
impl ClosingDateChange {
    /// The name of who made it, as the company's access list has it now.
    /// Null with `by`.
    async fn by_name(&self, context: &Context<'_>) -> Option<String> {
        name_of(context, self.by.as_ref()?).await
    }
}

/// A move as the API says it.
fn change_of(listed: &ClosingChange<'_>) -> ClosingDateChange {
    let change = listed.change;
    ClosingDateChange {
        closing_date: change.closed_through.map(DateScalar),
        previous: listed.previous.map(DateScalar),
        by: user_of(change.by.as_ref()),
        at: change.at.clone().filter(|at| !at.is_empty()),
    }
}

/// `closingDate`: the date the books are closed through; none, every
/// period open.
pub(super) async fn closing_date(context: &Context<'_>) -> Result<Option<DateScalar>> {
    let ledger = ledger(context)?;
    let service = ledger.read().await;
    Ok(service.read_model().closing_date().map(DateScalar))
}

/// `closingDateHistory`: every move of the closing date, the latest first.
pub(super) async fn closing_date_history(context: &Context<'_>) -> Result<Vec<ClosingDateChange>> {
    let ledger = ledger(context)?;
    let service = ledger.read().await;
    let history = service.read_model().closing_dates().history();
    Ok(history.iter().map(change_of).collect())
}

/// `setClosingDate`: the books closed through `date`, or every period
/// opened with none, in one record; the move made. The date already in
/// force writes nothing and answers the last move.
pub(super) async fn set_closing_date(
    context: &Context<'_>,
    date: Option<DateScalar>,
) -> Result<ClosingDateChange> {
    let today = chrono::Utc::now().date_naive();
    let closed_through = date.map(|date| date.0);
    if let Some(through) = closed_through {
        if !may_close_through(today, through) {
            let message = format!(
                "a closing date of {through} is in the future; today is {today}, by the server's clock in UTC"
            );
            return Err(refused("CLOSING_DATE_IN_THE_FUTURE", message));
        }
    }
    let ledger = ledger(context)?;
    let by = caller_name(context)?;
    let signer = context.data::<Arc<dyn SignatureProvider>>().ok().cloned();

    let permit = acquire_write_permit(ledger).await;
    let mut service = ledger.write().await;
    let last = |service: &ledger::service::LedgerService| {
        let history = service.read_model().closing_dates().history();
        history.first().map(change_of).unwrap_or_default()
    };
    if service.read_model().closing_date() == closed_through {
        return Ok(last(&service));
    }
    let at = chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, true);
    let mut fields = Metadata::new();
    fields.insert(ledger::reconciliation_record::BY.to_owned(), by);
    fields.insert(MARKED_AT.to_owned(), at);
    fields.insert(
        ledger::access_record::ACCESS_RECORD_NONCE.to_owned(),
        crate::access_list::new_record_nonce(),
    );
    // T77 / L-71: see `append_transaction`; the order at its widest.
    let (description, mut sized) = body(closed_through);
    sized.insert(CLOSING_ORDER.to_owned(), MAXIMUM_ORDER.to_string());
    sized.extend(fields.clone());
    refuse_if_local_write_cannot_fit(
        &service,
        LocalWrite::Event {
            date: today,
            event_type: CLOSING_EVENT_TYPE,
            description: &description,
            fields: &sized,
        },
        None,
        signer.as_deref(),
    )
    .map_err(service_error_to_graphql)?;
    let content_identifier = service
        .record_closing_date_staged(
            today,
            closed_through,
            fields,
            |identifier, parents, lamport| {
                signer.as_ref().and_then(|provider| {
                    provider.sign(&SignableMessage {
                        content_identifier: identifier,
                        is_transaction: false,
                        parents,
                        lamport,
                    })
                })
            },
        )
        .map_err(service_error_to_graphql)?;
    // M-39: see `append_transaction`.
    let (service, pending, permit) = prepare_or_recover(ledger, service, false, permit)
        .await
        .map_err(service_error_to_graphql)?;
    let written = service.get_directive(&content_identifier).cloned();
    let answer = last(&service);
    drop(service);
    commit_pending(ledger, pending, permit)
        .await
        .map_err(service_error_to_graphql)?;
    tracing::info!(closed_through = ?closed_through, "the closing date moved");
    // L-18: gossip after the lock is dropped, as every mutation does.
    gossip_after_unlock(context, written).await;
    Ok(answer)
}

/// With `PERIOD_CLOSED`, the date the books are closed through, for an
/// item of a batch's answer.
pub(super) fn closing_date_of(
    refusal: Option<&ledger::service::ServiceError>,
) -> Option<DateScalar> {
    match refusal {
        Some(ledger::service::ServiceError::PeriodClosed { closing_date, .. }) => {
            Some(DateScalar(*closing_date))
        }
        _ => None,
    }
}

/// With `PERIOD_CLOSED`, the date the books are closed through, from a
/// refusal's extensions ([`super::mutation::service_error_to_graphql`]).
pub(super) fn closing_date_in(error: &async_graphql::Error) -> Option<DateScalar> {
    let extensions = error.extensions.as_ref()?;
    match extensions.get("closingDate")? {
        async_graphql::Value::String(date) => {
            let date = chrono::NaiveDate::parse_from_str(date, "%Y-%m-%d").ok()?;
            Some(DateScalar(date))
        }
        _ => None,
    }
}
