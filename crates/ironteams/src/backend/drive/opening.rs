use super::*;

impl Engine {
    /// A "For you" card was clicked: open its file like a row of the list.
    pub(super) async fn drive_card_open(self: &Arc<Self>, id: &str) -> anyhow::Result<()> {
        let item = {
            let d = self.drive.lock().unwrap();
            d.s.cards
                .iter()
                .find(|c| c.id == id)
                .map(|c| c.item.clone())
        };
        match item {
            Some(item) => self.drive_open_item(item).await,
            None => Ok(()),
        }
    }

    pub(super) async fn drive_open_row(self: &Arc<Self>, id: &str) -> anyhow::Result<()> {
        let item = self.drive.lock().unwrap().s.item(id).cloned();
        let Some(item) = item else {
            return Ok(());
        };
        let section = self.drive.lock().unwrap().s.section.clone();
        match section {
            // Deleted items cannot be opened; Restore is the way back.
            Section::Bin => return Ok(()),
            Section::People => return self.drive_go(Section::Person(item.name)).await,
            _ => {}
        }
        self.drive_open_item(item).await
    }

    /// A folder opens in the list, a file in IronTeams's viewer, the browser or the desktop app
    /// (Settings > Files and links).
    pub(super) async fn drive_open_item(self: &Arc<Self>, item: DriveItem) -> anyhow::Result<()> {
        if item.is_folder {
            let g = {
                let mut d = self.drive.lock().unwrap();
                if d.s.section.is_browsable() {
                    d.s.open_folder(&item)
                } else {
                    // A folder from Home, Shared, Libraries ...: browse it as its own root.
                    d.s.open_foreign_folder(&item)
                }
            };
            self.drive_push();
            return self.drive_load(g).await;
        }
        let preview = with_files_pref(
            super::super::settings::files_prefs().open_office_in,
            Preview::of(&item),
            FileKind::of(&item),
        );
        match preview {
            Preview::Image
            | Preview::Text
            | Preview::Markdown
            | Preview::Pages
            | Preview::Sheet
            | Preview::Json => {
                self.file_viewer_open(item, None).await;
            }
            Preview::Player => self.drive_open_external(item).await?,
            Preview::Browser => self.drive_open_browser_preview(&item).await?,
        }
        Ok(())
    }

    /// Office files and PDFs: the preview URL in the browser, else the web address.
    pub(super) async fn drive_open_browser_preview(&self, item: &DriveItem) -> anyhow::Result<()> {
        if self.drive_offline() {
            self.drive_open_web(item);
            return Ok(());
        }
        match ops::preview_url(&self.client, &ItemRef::from(item)).await {
            Ok(url) if url.starts_with("https://") => {
                let _ = crate::external::open(&url);
                Ok(())
            }
            _ => {
                self.drive_open_web(item);
                Ok(())
            }
        }
    }

    pub(super) fn drive_open_web(&self, item: &DriveItem) {
        if item.web_url.starts_with("https://") {
            drive_open_web_url(&item.web_url);
        } else {
            self.drive_status("This item has no web address");
        }
    }

    /// Downloads to the cache and hands the file to the desktop (`xdg-open`).
    pub(super) async fn drive_open_external(
        self: &Arc<Self>,
        item: DriveItem,
    ) -> anyhow::Result<()> {
        if item.is_folder || self.drive_offline() {
            self.drive_open_web(&item);
            return Ok(());
        }
        if item.size > MAX_OPEN_BYTES {
            self.drive_open_web(&item);
            return Ok(());
        }
        self.drive_status(format!("Downloading {}...", item.name));
        let bytes = ops::download(&self.client, &item).await?;
        let dir = crate::backend::cache::current_account_dir()
            .ok_or_else(|| anyhow::anyhow!("no cache directory"))?
            .join("drive-open");
        let name = sanitize_file_name(&item.name);
        let path = tokio::task::spawn_blocking(move || -> anyhow::Result<std::path::PathBuf> {
            std::fs::create_dir_all(&dir)?;
            let path = dir.join(name);
            std::fs::write(&path, bytes)?;
            Ok(path)
        })
        .await??;
        self.drive_status("");
        let _ = crate::external::open(path);
        Ok(())
    }

    /// Goes to the folder that holds the item. Own files are browsed natively; items of other
    /// drives open the folder in the browser.
    pub(super) async fn drive_open_location(
        self: &Arc<Self>,
        item: DriveItem,
    ) -> anyhow::Result<()> {
        if self.drive_offline() {
            return self.drive_go(Section::MyFiles).await;
        }
        let mine = self.drive_my_drive_id().await;
        if item.parent_path.is_empty() || mine.as_deref() != Some(item.drive_id.as_str()) {
            if let Some((parent, _)) = item.web_url.rsplit_once('/') {
                let _ = crate::external::open(parent);
            }
            return Ok(());
        }
        let g = self.drive.lock().unwrap().s.go(Section::MyFiles);
        for path in path_prefixes(&item.parent_path) {
            let folder = browse::item_at(&self.client, &path).await?;
            self.drive.lock().unwrap().s.trail.push(Crumb {
                name: folder.name,
                drive_id: folder.drive_id,
                item_id: folder.id,
            });
        }
        self.drive_push();
        self.drive_load(g).await
    }

    pub(super) async fn drive_my_drive_id(&self) -> Option<String> {
        if let Some(id) = self.drive.lock().unwrap().my_drive_id.clone() {
            return Some(id);
        }
        let id = browse::my_drive(&self.client).await.ok()?.id;
        self.drive.lock().unwrap().my_drive_id = Some(id.clone());
        Some(id)
    }

    /// Where new files and folders go: the open folder, else the root of My files.
    pub(super) fn drive_target(&self) -> ItemRef {
        let d = self.drive.lock().unwrap();
        match d.s.folder() {
            Some(c) => ItemRef::new(&c.drive_id, &c.item_id),
            None => ItemRef::my_root(),
        }
    }

    /// Reloads the open list after a change and selects `select` when it is there.
    pub(super) async fn drive_refresh_select(
        self: &Arc<Self>,
        select: Option<String>,
    ) -> anyhow::Result<()> {
        let g = {
            let mut d = self.drive.lock().unwrap();
            d.s.generation += 1;
            d.s.generation
        };
        self.drive_load(g).await?;
        if let Some(id) = select {
            self.drive_edit(|s| s.select_only(&id));
        }
        Ok(())
    }

    pub(super) fn demo_note(&self) -> bool {
        if self.drive_offline() {
            self.drive_status("Demo mode: nothing is saved");
            return true;
        }
        false
    }
}
