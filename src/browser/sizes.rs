//! Adding up the sizes of the folders and apps listed, so sorting by size puts them in order too.

use std::{
    collections::{HashMap, HashSet},
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering::Relaxed},
    },
};

use gpui_kit::*;

use super::Browser;
use crate::{fs, settings::SortKey};

/// The folders' and apps' sizes added up so far, for the folder shown.
#[derive(Default)]
pub(super) struct Sizes {
    pub(super) known: HashMap<PathBuf, u64>,
    /// Those with something in them changed since, added up again while the old size stands.
    outdated: HashSet<PathBuf>,
    adding_up: Option<Task<()>>,
}

impl Sizes {
    /// Those at `changed`, or with something in them at `changed`, are added up again.
    pub(super) fn changed(&mut self, changed: &[PathBuf]) {
        let dirs = changed.iter().flat_map(|path| path.ancestors());
        let outdated: Vec<PathBuf> = dirs.filter(|dir| self.known.contains_key(*dir)).map(Path::to_path_buf).collect();
        self.outdated.extend(outdated);
    }
}

impl Browser {
    /// While it's sorted by size, adds up the size of each folder and app that shows and isn't yet,
    /// one at a time, sorting again as each comes in.
    pub(super) fn add_up_sizes(&mut self, cx: &mut Context<Self>) {
        if self.listing.sort != SortKey::Size {
            self.sizes.adding_up = None;
            return;
        }
        // One underway takes on what's listed since as it goes, rather than starting over, as a
        // folder that keeps changing would never get to the end of a big one.
        if self.sizes.adding_up.as_ref().is_some_and(|task| !task.is_ready()) || self.next_to_add_up().is_none() {
            return;
        }
        self.sizes.adding_up = Some(cx.spawn(async move |this, cx| {
            while let Ok(Some(dir)) = this.update(cx, |this, _| this.next_to_add_up()) {
                // The walk stops once this is dropped, with the task.
                let total = Arc::new(AtomicU64::new(0));
                cx.background_spawn({
                    let (dir, total) = (dir.clone(), Arc::downgrade(&total));
                    async move { fs::folder_size(&dir, &total) }
                })
                .await;
                let bytes = total.load(Relaxed);
                this.update(cx, |this, cx| {
                    this.sizes.outdated.remove(&dir);
                    this.sizes.known.insert(dir, bytes);
                    this.listing.sort(&this.sizes.known);
                    this.update_visible(cx);
                })
                .ok();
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
