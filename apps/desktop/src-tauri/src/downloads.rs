use okuu_metadata::network::now_ms;
use okuu_sources::{
    CatalogLink, CatalogProvider, Job, Queue, SavedCatalog, SavedSeries, SeriesCard, SeriesFeed,
    Source,
};
use serde::Serialize;
use std::{
    path::PathBuf,
    sync::{
        Arc, Mutex,
        mpsc::{self, Receiver, RecvTimeoutError, SyncSender, TrySendError},
    },
    thread,
    time::Duration,
};
use tauri::{AppHandle, Emitter, Manager};
use uuid::Uuid;

#[cfg(test)]
mod tests;

pub(super) struct Downloads {
    path: PathBuf,
    reader: Mutex<Option<Queue>>,
    wake: SyncSender<()>,
    worker_error: Arc<Mutex<Option<String>>>,
}

#[derive(Serialize)]
pub(super) struct Snapshot {
    jobs: Vec<Job>,
    worker_error: Option<String>,
}

impl Downloads {
    pub(super) fn start(app: AppHandle, path: PathBuf) -> std::io::Result<Self> {
        let (wake, receiver) = mpsc::sync_channel(1);
        let worker_error = Arc::new(Mutex::new(None));
        let service = Self {
            path: path.clone(),
            reader: Mutex::new(None),
            wake,
            worker_error: worker_error.clone(),
        };
        thread::Builder::new()
            .name("chapter-downloader".into())
            .spawn(move || {
                work(path, receiver, worker_error, |id| {
                    let _ = app.emit("download-imported", id);
                });
            })?;
        Ok(service)
    }

    fn signal(&self) -> Result<(), String> {
        match self.wake.try_send(()) {
            Ok(()) | Err(TrySendError::Full(())) => Ok(()),
            Err(TrySendError::Disconnected(())) => {
                Err("The download worker stopped. Reopen the app to resume.".into())
            }
        }
    }
}

// Only this thread performs transfers. A wake buffered during a long transfer starts another pass.
fn work(
    path: PathBuf,
    receiver: Receiver<()>,
    error: Arc<Mutex<Option<String>>>,
    mut imported: impl FnMut(&str),
) {
    let mut queue = None;
    let mut startup = true;
    loop {
        let result = (|| {
            if queue.is_none() {
                queue = Some(Queue::open(&path)?);
            }
            queue.as_ref().unwrap().try_run(startup, &mut imported)
        })();
        let (message, delay) = match result {
            Ok(Some(jobs)) => {
                startup = false;
                let next = jobs
                    .iter()
                    .filter(|j| j.state == "paused")
                    .filter_map(|j| j.retry_at)
                    .min();
                let delay = next.map(|at| {
                    Duration::from_millis(at.saturating_sub(now_ms()).clamp(0, 86_400_000) as u64)
                });
                (None, delay)
            }
            // A CLI or another app window/process owns the filesystem lock.
            Ok(None) => (None, Some(Duration::from_secs(1))),
            Err(err) => (Some(err.to_string()), Some(Duration::from_secs(5))),
        };
        *error.lock().unwrap_or_else(|p| p.into_inner()) = message;
        let disconnected = match delay {
            Some(delay) => matches!(
                receiver.recv_timeout(delay),
                Err(RecvTimeoutError::Disconnected)
            ),
            None => receiver.recv().is_err(),
        };
        if disconnected {
            break;
        }
    }
}

async fn with_queue<T: Send + 'static>(
    app: AppHandle,
    action: impl FnOnce(&Queue, &Downloads) -> Result<T, String> + Send + 'static,
) -> Result<T, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let downloads = app.state::<Downloads>();
        let mut read = downloads
            .reader
            .lock()
            .map_err(|_| "The download queue is unavailable.")?;
        if read.is_none() {
            *read = Some(Queue::open(&downloads.path).map_err(|e| e.to_string())?);
        }
        action(read.as_ref().unwrap(), &downloads)
    })
    .await
    .map_err(|e| format!("Download task failed: {e}"))?
}

#[tauri::command]
pub(super) async fn download_snapshot(app: AppHandle) -> Result<Snapshot, String> {
    with_queue(app, |queue, service| {
        let jobs = queue.list().map_err(|e| e.to_string())?;
        let mut worker_error = service
            .worker_error
            .lock()
            .map_err(|_| "The download worker is unavailable.")?
            .clone();
        // Jobs may also arrive through the CLI while the desktop worker is asleep.
        if jobs.iter().any(|job| job.state == "queued")
            && let Err(err) = service.signal()
        {
            worker_error = Some(err);
        }
        Ok(Snapshot { jobs, worker_error })
    })
    .await
}

async fn with_catalog<T: Send + 'static>(
    app: AppHandle,
    action: impl FnOnce(&Queue) -> okuu_sources::Result<T> + Send + 'static,
) -> Result<T, String> {
    // Keep provider requests separate from the queue connection used for progress and new jobs.
    let path = app.state::<Downloads>().path.clone();
    tauri::async_runtime::spawn_blocking(move || {
        Queue::open(&path)
            .and_then(|q| action(&q))
            .map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| format!("Catalog task failed: {e}"))?
}
#[tauri::command]
pub(super) async fn download_catalog(
    app: AppHandle,
    feed: String,
) -> Result<Vec<CatalogLink>, String> {
    with_catalog(app, move |q| q.catalog(&feed)).await
}
#[tauri::command]
pub(super) async fn list_saved_catalogs(app: AppHandle) -> Result<Vec<SavedCatalog>, String> {
    with_catalog(app, |q| q.saved_catalogs()).await
}
#[tauri::command]
pub(super) async fn save_catalog(
    app: AppHandle,
    id: Option<Uuid>,
    name: String,
    provider: CatalogProvider,
    address: String,
    key: String,
) -> Result<SavedCatalog, String> {
    with_catalog(app, move |q| {
        q.save_catalog(id, &name, provider, &address, &key)
    })
    .await
}
#[tauri::command]
pub(super) async fn remove_catalog(app: AppHandle, id: Uuid) -> Result<(), String> {
    with_catalog(app, move |q| q.remove_catalog(id)).await
}
#[tauri::command]
pub(super) async fn browse_saved_catalog(
    app: AppHandle,
    id: Uuid,
    locator: String,
) -> Result<Vec<CatalogLink>, String> {
    with_catalog(app, move |q| q.browse_catalog(id, &locator)).await
}
#[tauri::command]
pub(super) async fn discover_cover(
    app: AppHandle,
    id: Uuid,
    url: String,
) -> Result<String, String> {
    use base64::{Engine, engine::general_purpose::STANDARD};
    with_catalog(app, move |q| {
        q.series_cover(id, &url)
            .map(|image| format!("data:image/jpeg;base64,{}", STANDARD.encode(image)))
    })
    .await
}
#[tauri::command]
pub(super) async fn search_discover_series(
    app: AppHandle,
    query: String,
) -> Result<Vec<SeriesCard>, String> {
    with_catalog(app, move |q| q.search_series(&query)).await
}
#[tauri::command]
pub(super) async fn discover_series_feed(
    app: AppHandle,
    id: Uuid,
    language: String,
    refresh: bool,
) -> Result<SeriesFeed, String> {
    with_catalog(app, move |q| {
        if !refresh && let Some(saved) = q.cached_series(id, &language)? {
            return Ok(saved);
        }
        q.refresh_series(id, &language)
    })
    .await
}
#[tauri::command]
pub(super) async fn saved_discover_series(app: AppHandle) -> Result<Vec<SavedSeries>, String> {
    with_queue(app, |q, _| q.saved_series().map_err(|e| e.to_string())).await
}
#[tauri::command]
pub(super) async fn save_discover_series(
    app: AppHandle,
    id: Uuid,
    language: String,
    saved: bool,
) -> Result<SeriesFeed, String> {
    with_queue(app, move |q, _| {
        q.save_series(id, &language, saved)
            .map_err(|e| e.to_string())
    })
    .await
}
#[tauri::command]
pub(super) async fn download_missing(
    app: AppHandle,
    id: Uuid,
    language: String,
    selected: Vec<Uuid>,
) -> Result<usize, String> {
    with_queue(app, move |q, service| {
        let n = q
            .download_missing(id, &language, &selected)
            .map_err(|e| e.to_string())?;
        if n > 0 {
            service.signal()?;
        }
        Ok(n)
    })
    .await
}

#[tauri::command]
pub(super) async fn refresh_chapter_credits(app: AppHandle, id: String) -> Result<Job, String> {
    let path = app.state::<Downloads>().path.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let job = Queue::open(&path)
            .and_then(|queue| queue.refresh_chapter_credits(&id))
            .map_err(|e| e.to_string())?;
        let _ = app.emit("download-imported", &id);
        Ok(job)
    })
    .await
    .map_err(|e| format!("Credit lookup failed: {e}"))?
}

#[tauri::command]
pub(super) async fn enqueue_download(
    app: AppHandle,
    source: Source,
    title: Option<String>,
) -> Result<Job, String> {
    with_queue(app, move |queue, service| {
        let job = queue
            .enqueue(source, title.as_deref())
            .map_err(|e| e.to_string())?;
        if job.state == "queued" {
            service.signal()?;
        }
        Ok(job)
    })
    .await
}

#[tauri::command]
pub(super) async fn replace_download_link(
    app: AppHandle,
    id: String,
    url: String,
) -> Result<(), String> {
    with_queue(app, move |queue, service| {
        let job = queue
            .replace_archive_link(&id, &url)
            .map_err(|e| e.to_string())?;
        if job.state == "queued" {
            service.signal()?;
        }
        Ok(())
    })
    .await
}

#[tauri::command]
pub(super) async fn retry_download(app: AppHandle, id: String) -> Result<(), String> {
    with_queue(app, move |queue, service| {
        let job = queue.retry(&id).map_err(|e| e.to_string())?;
        if job.state == "queued" {
            service.signal()?;
        }
        Ok(())
    })
    .await
}
