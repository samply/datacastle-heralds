//! Append-only event store in PostgreSQL.
//!
//! One table, `events`: a UUIDv7 `id` (time-ordered, so ordering by id is
//! ordering by time of append) and the event itself as `jsonb`.

use sea_orm::{
    ActiveModelTrait, ActiveValue::Set, ColumnTrait, ConnectionTrait, Database, DatabaseConnection,
    EntityTrait, QueryFilter, QueryOrder, QuerySelect,
};
use uuid::Uuid;

use crate::events::Event;

pub mod event {
    use sea_orm::entity::prelude::*;

    #[sea_orm::model]
    #[derive(Clone, Debug, PartialEq, DeriveEntityModel)]
    #[sea_orm(table_name = "events")]
    pub struct Model {
        #[sea_orm(primary_key, auto_increment = false)]
        pub id: Uuid,
        #[sea_orm(column_type = "JsonBinary")]
        pub event: Json,
    }

    impl ActiveModelBehavior for ActiveModel {}
}

const SCHEMA: &str = "CREATE TABLE IF NOT EXISTS events (
    id    uuid  PRIMARY KEY,
    event jsonb NOT NULL
)";

#[derive(Clone)]
pub struct EventStore {
    db: DatabaseConnection,
}

impl EventStore {
    /// Connects and creates the `events` table if it does not exist yet.
    /// Retries for up to 30 seconds while the database is starting up.
    pub async fn connect(database_url: &str) -> anyhow::Result<Self> {
        let mut attempt = 0;
        loop {
            attempt += 1;
            let result = async {
                let db = Database::connect(database_url).await?;
                db.execute_unprepared(SCHEMA).await?;
                anyhow::Ok(db)
            }
            .await;
            match result {
                Ok(db) => return Ok(Self { db }),
                Err(e) if attempt < 30 => {
                    eprintln!("event store not reachable yet ({e}), retrying…");
                    tokio::time::sleep(std::time::Duration::from_secs(1)).await;
                }
                Err(e) => return Err(e),
            }
        }
    }

    /// Appends an event and returns its new id.
    pub async fn append(&self, event: &Event) -> anyhow::Result<Uuid> {
        let id = Uuid::now_v7();
        event::ActiveModel { id: Set(id), event: Set(serde_json::to_value(event)?) }
            .insert(&self.db)
            .await?;
        Ok(id)
    }

    /// One event by id.
    pub async fn get(&self, id: Uuid) -> anyhow::Result<Option<event::Model>> {
        Ok(event::Entity::find_by_id(id).one(&self.db).await?)
    }

    /// Events in append order, starting after `after` (exclusive).
    pub async fn list_after(&self, after: Option<Uuid>, limit: u64) -> anyhow::Result<Vec<event::Model>> {
        let mut query = event::Entity::find().order_by_asc(event::Column::Id).limit(limit);
        if let Some(after) = after {
            query = query.filter(event::Column::Id.gt(after));
        }
        Ok(query.all(&self.db).await?)
    }
}
