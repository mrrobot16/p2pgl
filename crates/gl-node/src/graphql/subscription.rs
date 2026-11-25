use async_graphql::{Context, Subscription};
use tokio_stream::{wrappers::BroadcastStream, Stream, StreamExt};

use super::broadcast::TransactionBroadcast;
use super::types::Transaction;

/// GraphQL subscription root. Fires for all appends: local, remote, and adopted.
pub struct SubscriptionRoot;

#[Subscription]
impl SubscriptionRoot {
    /// Notified whenever a transaction is appended to the ledger.
    ///
    /// Publishes for local writes, remote gossip inserts, and adopted file-watcher entries.
    async fn transaction_appended(&self, context: &Context<'_>) -> impl Stream<Item = Transaction> {
        let broadcast = context.data_unchecked::<TransactionBroadcast>();
        let receiver = broadcast.subscribe();
        BroadcastStream::new(receiver).filter_map(|result| result.ok())
    }
}
