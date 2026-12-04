//! Adding up the sizes of the folders and apps listed, so sorting by size puts them in order too.

use std::{
    collections::{HashMap, HashSet},
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering::Relaxed},
    },
    time::{Duration, Instant},
};

use gpui_kit::*;

use super::Browser;
use crate::{fs, settings::SortKey};

/// How often the listing sorts again as sizes come in, rather than for each, as a folder of many
/// small ones would sort thousands of times, with its rows jumping about.
const SORT_EVERY: Duration = Duration::from_millis(150);

/// The folders' and apps' sizes added up so far, for the folder shown, while it's sorted by size.
#[derive(Default)]
pub(super) struct Sizes {
    pub(super) known: HashMap<PathBuf, u64>,
    /// Those with something in them changed since, added up again while the old size stands.
    outdated: HashSet<PathBuf>,
    /// The one being added up, which a change partway through has added up again.
    adding: Option<PathBuf>,
    adding_up: Option<Task<()>>,
}

impl Sizes {
    /// Those at `changed`, or with something in them at `changed`, are added up again.
    pub(super) fn changed<'a>(&mut self, changed: impl IntoIterator<Item = &'a PathBuf>) {
        let dirs = changed.into_iter().flat_map(|path| path.ancestors());
        let outdated: Vec<PathBuf> = dirs
            .filter(|dir| self.known.contains_key(*dir) || self.adding.as_deref() == Some(dir))
            .map(Path::to_path_buf)
            .collect();
        self.outdated.extend(outdated);
    }
}

impl Browser {
    /// While it's sorted by size, adds up the size of each folder and app that shows and isn't
    /// yet, one at a time, sorting again as they come in.
    pub(super) fn add_up_sizes(&mut self, cx: &mut Context<Self>) {
        if self.listing.sort != SortKey::Size {
            // Sorted otherwise, they'd go out of date.
            self.sizes = Sizes::default();
            return;
        }
        // One underway takes on what's listed since as it goes, rather than starting over, as a
        // folder that keeps changing would never get to the end of a big one. Until the folder
        // gone to is listed, what shows is the one before.
        let underway = self.sizes.adding_up.as_ref().is_some_and(|task| !task.is_ready());
        if underway || self.loading || self.next_to_add_up().is_none() {
            return;
        }
        self.sizes.adding_up = Some(cx.spawn(async move |this, cx| {
            let mut sorted = Instant::now();
            loop {
                let next = this.update(cx, |this, cx| {
                    let next = this.next_to_add_up();
                    if next.is_none() || sorted.elapsed() >= SORT_EVERY {
                        this.listing.sort(&this.sizes.known);
                        this.update_visible(cx);
                        sorted = Instant::now();
                    }
                    if let Some(dir) = &next {
                        this.sizes.outdated.remove(dir);
                        this.sizes.adding = Some(dir.clone());
                    }
                    next
                });
                let Ok(Some(dir)) = next else { break };
                // The walk stops once this is dropped, with the task.
                let total = Arc::new(AtomicU64::new(0));
                cx.background_spawn({
                    let (dir, total) = (dir.clone(), Arc::downgrade(&total));
                    async move { fs::folder_size(&dir, &total) }
                })
                .await;
                let bytes = total.load(Relaxed);
                let added = this.update(cx, |this, _| {
                    this.sizes.adding = None;
                    this.sizes.known.insert(dir, bytes);
                });
                if added.is_err() {
                    break;
                }
            }
        }));
    }

    /// The next folder or app that shows to add up the size of, in the order they show in.
    fn next_to_add_up(&self) -> Option<PathBuf> {
        let sizes = &self.sizes;
        (self.listing.iter().map(|item| &item.entry))
            // Links and other disks aren't in the folder, and reading what's only in iCloud would
            // download it.
            .filter(|e| (e.folder || e.package) && !e.is_link && !e.mounted && !e.cloud_only)
            .find(|e| !sizes.known.contains_key(&e.path) || sizes.outdated.contains(&e.path))
            .map(|e| e.path.clone())
    }
}
