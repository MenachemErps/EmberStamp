//! The functions the web UI can call (`invoke("name", {...})`). They only unpack arguments and
//! hand the work to `services`; anything slow runs on a blocking worker, never the UI thread.

pub mod backup;
pub mod crops;
pub mod export;
pub mod finder;
pub mod library;
pub mod review;
pub mod settings;
pub mod spots;
pub mod teach;
pub mod work;

/// Run blocking work off the async runtime and flatten the errors.
pub async fn blocking<T, F>(f: F) -> Result<T, String>
where
    T: Send + 'static,
    F: FnOnce() -> Result<T, String> + Send + 'static,
{
    tauri::async_runtime::spawn_blocking(f).await.map_err(|e| e.to_string())?
}
