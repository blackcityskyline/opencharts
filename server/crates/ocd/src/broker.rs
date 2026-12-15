//! Persistence for the paper broker (docs/ROADMAP.md → 36.1).
//!
//! `PaperBroker` is plain data, so sqlite keeps it as one JSON row per account.
//! Loading it restores positions, working orders and the idempotency table: a
//! restart must not let a client's retry open the trade twice.

use oc_core::broker::PaperBroker;
use sqlx::SqlitePool;

use crate::now_seconds;

pub struct BrokerStore {
    pub(crate) pool: SqlitePool,
}

impl BrokerStore {
    pub fn new(pool: SqlitePool) -> Self {
        BrokerStore { pool }
    }

    /// The stored broker, or `None` before the first save.
    pub async fn load(&self, id: &str) -> Result<Option<PaperBroker>, sqlx::Error> {
        let row: Option<(String,)> = sqlx::query_as("SELECT state FROM paper_broker WHERE id = ?")
            .bind(id)
            .fetch_optional(&self.pool)
            .await?;
        row.map(|(state,)| {
            serde_json::from_str(&state).map_err(|error| sqlx::Error::Decode(Box::new(error)))
        })
        .transpose()
    }

    pub async fn save(&self, id: &str, broker: &PaperBroker) -> Result<(), sqlx::Error> {
        let mut tx = self.pool.begin().await?;
        self.save_in(&mut tx, id, broker).await?;
        tx.commit().await
    }

    /// The same write inside a caller's transaction, so a balance operation and
    /// its equity row cannot land one without the other (52.2).
    pub async fn save_in(
        &self,
        tx: &mut sqlx::Transaction<'_, sqlx::Sqlite>,
        id: &str,
        broker: &PaperBroker,
    ) -> Result<(), sqlx::Error> {
        let state =
            serde_json::to_string(broker).map_err(|error| sqlx::Error::Encode(Box::new(error)))?;
        let user_id: Option<i64> = sqlx::query_scalar("SELECT user_id FROM accounts WHERE id = ?")
            .bind(id)
            .fetch_optional(&mut **tx)
            .await?
            .flatten();
        sqlx::query(
            "INSERT INTO paper_broker (id, state, updated_at, user_id) VALUES (?, ?, ?, ?) \
             ON CONFLICT(id) DO UPDATE SET state = excluded.state, updated_at = excluded.updated_at",
        )
        .bind(id)
        .bind(state)
        .bind(now_seconds())
        .bind(user_id)
        .execute(&mut **tx)
        .await?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use oc_core::broker::{BrokerAdapter, OrderIntent, OrderType, PaperBroker, PartClose, Side};

    use super::*;
    use crate::db;

    fn intent(side: Side, lots: f64) -> OrderIntent {
        OrderIntent {
            symbol: "EURUSD".to_owned(),
            side,
            kind: OrderType::Market,
            lots,
            price: None,
            stop: None,
            take: None,
        }
    }

    #[tokio::test]
    async fn a_restart_keeps_positions_and_does_not_duplicate_a_retry() {
        let pool = db::open_memory().await.expect("memory db");
        let store = BrokerStore::new(pool);
        assert!(store.load("demo").await.expect("load").is_none());

        let mut broker = PaperBroker::netting("demo", "Demo", 10_000.0);
        broker.on_tick("EURUSD", 1.1000, 1.1002);
        broker
            .place("demo", &intent(Side::Buy, 1.0), "key-1")
            .expect("accepted");
        store.save("demo", &broker).await.expect("save");

        let mut restored = store.load("demo").await.expect("load").expect("a row");
        assert_eq!(restored.positions("demo").len(), 1);
        assert_eq!(restored.positions("demo")[0].lots, 1.0);

        // The retry the client sends after the restart is the same order.
        let replay = restored
            .place("demo", &intent(Side::Buy, 1.0), "key-1")
            .expect("a replay is an answer");
        assert_eq!(replay.order_id, "o1");
        assert_eq!(restored.positions("demo")[0].lots, 1.0);

        restored.on_tick("EURUSD", 1.1010, 1.1012);
        restored
            .close(
                "demo",
                &PartClose {
                    position_id: restored.positions("demo")[0].id.clone(),
                    lots: 0.4,
                },
            )
            .expect("partial close");
        store.save("demo", &restored).await.expect("save");

        let again = store.load("demo").await.expect("load").expect("a row");
        assert!((again.positions("demo")[0].lots - 0.6).abs() < 1e-9);
        assert_eq!(again.orders("demo")[0].idempotency_key, "key-1");
    }
}
