//! Where conversations are kept.

use std::sync::Arc;

use gadk_session::{InMemorySessionService, SessionService};
use gadk_session_database::DatabaseSessionService;

use crate::error::Error;

pub fn in_memory() -> Arc<dyn SessionService> {
    Arc::new(InMemorySessionService::new())
}

/// Connects to Postgres and creates or updates the tables.
pub async fn postgres(url: &str) -> Result<Arc<dyn SessionService>, Error> {
    if !url.starts_with("postgres://") && !url.starts_with("postgresql://") {
        return Err(Error::Setup(
            "the session database URL must start with postgres://".to_owned(),
        ));
    }
    let service = DatabaseSessionService::connect(url)
        .await
        .map_err(|e| Error::Setup(format!("session database: {e}")))?;
    service
        .auto_migrate()
        .await
        .map_err(|e| Error::Setup(format!("session database migration: {e}")))?;
    Ok(Arc::new(service))
}
