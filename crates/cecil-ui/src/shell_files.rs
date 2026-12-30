//! Files a person brings in: the Mac's own file chooser, and what happens to what they chose.

use std::path::PathBuf;

use gpui::{Context, PathPromptOptions};

use super::CecilWorkspaceView;
use crate::live_bridge::{FilesFor, UiCommand};

impl CecilWorkspaceView {
    /// Asks for files or folders in the Mac's own window; `then` gets what was chosen. A script
    /// gives its own instead (`drive`).
    pub(crate) fn choose_paths(
        &mut self,
        wanted: PathPromptOptions,
        cx: &mut Context<Self>,
        then: impl FnOnce(&mut Self, Vec<PathBuf>) + 'static,
    ) {
        if let Some(given) = crate::drive::given_files() {
            then(self, given);
            return cx.notify();
        }
        let chosen = cx.prompt_for_paths(wanted);
        cx.spawn(async move |weak, cx| {
            if let Ok(Ok(Some(paths))) = chosen.await
                && !paths.is_empty()
            {
                let _ = weak.update(cx, |this, cx| {
                    then(this, paths);
                    cx.notify();
                });
            }
        })
        .detach();
    }

    pub(super) fn open_native_attach_dialog(&mut self, cx: &mut Context<Self>) {
        let wanted = PathPromptOptions {
            files: true,
            directories: false,
            multiple: true,
            prompt: Some("Attach footage or files to your video".into()),
        };
        self.choose_paths(wanted, cx, |this, paths| {
            for path in paths {
                let path = path.display().to_string();
                if !this.state.new_video_attachments.contains(&path) {
                    this.state.new_video_attachments.push(path);
                }
            }
        });
    }

    pub(super) fn add_files(&mut self, paths: Vec<PathBuf>, wanted: FilesFor) {
        if let Some(bridge) = &self.live_bridge {
            bridge.import_files(paths, wanted);
            self.state.status_flash = Some("Adding files.".to_string());
        }
    }

    /// "Yes, I'll add it": the question goes once they chose the file.
    pub(super) fn choose_material(&mut self, cx: &mut Context<Self>) {
        if let Some(asked) = &self.state.decision {
            self.choose_files(FilesFor::Question(asked.target.clone()), cx);
        }
    }

    pub(super) fn choose_files(&mut self, wanted: FilesFor, cx: &mut Context<Self>) {
        let files = PathPromptOptions {
            files: true,
            directories: false,
            multiple: true,
            prompt: Some("Add footage, audio, or assets to this video".into()),
        };
        self.choose_paths(files, cx, |this, paths| this.add_files(paths, wanted));
    }

    pub(super) fn open_native_pack_folder_dialog(&mut self, cx: &mut Context<Self>) {
        let folder = PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some("Choose a Home background folder containing manifest.json".into()),
        };
        self.choose_paths(folder, cx, |this, paths| {
            if let Some(folder) = paths.first() {
                let path = folder.display().to_string();
                this.pack_path_draft = path.clone();
                this.send_bridge_cmd(UiCommand::InstallStageThemeFolder { path });
                this.state.status_flash = Some("Installing background pack...".to_string());
            }
        });
    }
}
