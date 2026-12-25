use super::*;
use crate::remote::{UploadQuestion, ask_overwrite, browser::TransferStatus};
use s3::UploadItem;
use std::collections::{HashMap, HashSet, VecDeque};
use tokio::sync::mpsc;

// Each dropped path has one progress row, but nested files are confirmed individually.
#[derive(Default)]
struct Progress {
    remaining: usize,
    total: u64,
    sent: u64,
    skipped: bool,
    failed: bool,
}

pub(super) async fn run(
    storage: &Storage,
    destination: &Location,
    listing: Option<Arc<Vec<Entry>>>,
    paths: Vec<PathBuf>,
    transfer: &Transfer,
    prompts: mpsc::UnboundedSender<UploadQuestion>,
) -> Option<String> {
    let listing = match listing {
        Some(entries) => entries,
        None => Arc::new(storage.list(destination).await.unwrap_or_default()),
    };
    // Listings are only a preflight optimization. Unlisted keys still use If-None-Match.
    let folders: HashMap<_, _> = listing
        .iter()
        .filter(|entry| entry.kind == Kind::Folder)
        .map(|entry| (entry.name.as_str(), entry))
        .collect();
    let mut existing: HashSet<_> = listing
        .iter()
        .filter(|entry| entry.kind == Kind::Object)
        .map(|entry| entry.key.clone())
        .collect();
    let mut fresh = Vec::new();
    let mut conflicts = Vec::new();
    let mut progress = Vec::new();
    let mut first_error = None;
    for (index, path) in paths.into_iter().enumerate() {
        let row = &transfer.items[index];
        progress.push(Progress::default());
        let items = match s3::prepare_upload(destination, &path).await {
            Ok(items) => items,
            Err(error) => {
                row.finish(TransferStatus::Failed);
                first_error.get_or_insert(error);
                continue;
            }
        };
        if let Some(name) = path.file_name().and_then(|name| name.to_str())
            && let Some(folder) = folders.get(name)
            && items
                .first()
                .is_some_and(|item| item.key().starts_with(&folder.key))
            && let Ok(objects) = storage.list_download_folder(destination, folder).await
        {
            existing.extend(objects.into_iter().map(|object| object.key));
        }
        let total = items
            .iter()
            .map(UploadItem::size)
            .fold(0, u64::saturating_add);
        row.set_total(total);
        progress[index].total = total;
        progress[index].remaining = items.len();
        for item in items {
            if matches!(item, UploadItem::File { .. }) && existing.contains(item.key()) {
                conflicts.push((index, item));
            } else {
                fresh.push((index, item));
            }
        }
    }

    let ask = |items: &[(usize, UploadItem)]| {
        ask_overwrite(
            &prompts,
            items.iter().map(|(_, file)| (file.key().to_owned(), false)),
        )
    };
    let mut decision = ask(&conflicts);
    let mut batches = VecDeque::from([(fresh, false), (conflicts, true)]);
    while let Some((batch, replace)) = batches.pop_front() {
        if batch.is_empty() {
            continue;
        }
        let selected = if replace {
            match decision.take().or_else(|| ask(&batch)) {
                Some(answer) => answer.await.unwrap_or_default(),
                None => Vec::new(),
            }
        } else {
            Vec::new()
        };
        let mut late = Vec::new();
        for (index, (root, file)) in batch.into_iter().enumerate() {
            let row = &transfer.items[root];
            let state = &mut progress[root];
            if replace && !selected.get(index).copied().unwrap_or(false) {
                state.skipped = true;
            } else {
                let report = row.clone();
                let sent = state.sent;
                let total = state.total;
                let result = storage
                    .upload_item(&destination.bucket, &file, replace, move |bytes| {
                        report.update_bytes(sent.saturating_add(bytes), Some(total));
                    })
                    .await;
                match result {
                    Ok(()) => state.sent = sent.saturating_add(file.size()),
                    // A stale or incomplete listing must never authorize an unconditional PUT.
                    Err(error) if !replace && error == "s3.objectExists" => {
                        late.push((root, file));
                        continue;
                    }
                    Err(error) => {
                        state.failed = true;
                        first_error.get_or_insert(error);
                    }
                }
            }
            state.remaining -= 1;
            if state.remaining == 0 {
                row.finish(if state.failed {
                    TransferStatus::Failed
                } else if state.skipped {
                    TransferStatus::Cancelled
                } else {
                    TransferStatus::Done
                });
            }
        }
        if !late.is_empty() {
            batches.push_back((late, true));
        }
    }
    first_error
}
