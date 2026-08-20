use thiserror::Error;

#[derive(Error, Debug)]
pub enum DockerError {
    #[error("Docker API: {0}")]
    Api(#[from] bollard::errors::Error),
    /// Serializing an inspect response for the Inspect sub-tab.
    #[error("JSON: {0}")]
    Json(#[from] serde_json::Error),
    /// The engine accepted the stats request but its stream ended without a sample. Not an API
    /// error, so it has no source to carry.
    #[error("Stats: the engine returned no sample")]
    NoStats,
}
