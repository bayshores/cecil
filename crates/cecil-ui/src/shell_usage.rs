//! The Usage page: opening it, its clicks, and the numbers it asks for.

use cecil_agent::usage_report::Ask;

use super::*;
use crate::live_bridge::UsageRead;
use crate::settings_usage::{UsageEvent, week};

impl CecilWorkspaceView {
    /// `/usage`: of this video, or of all when none is open.
    pub(super) fn open_usage(&mut self, cx: &mut Context<Self>) {
        let on_video = self.state.screen == AppScreen::YourVideo
            && self.state.stage_mode != StageMode::NewVideo;
        self.show_usage(Ask {
            project: on_video.then(|| self.state.project.id.clone()),
            ..week()
        });
        self.state.usage.from_video = on_video;
        self.sync_ambient_player(cx);
    }

    fn show_usage(&mut self, ask: Ask) {
        let usage = &mut self.state.usage;
        // Another video or period: the old numbers are not about it. A day keeps them in place.
        let same = usage.ask.project == ask.project && usage.ask.days == ask.days;
        if !same {
            usage.shown = None;
            usage.app = None;
        }
        usage.ask = ask;
        self.state.screen = AppScreen::Settings(SettingsSection::Usage);
        self.watch_usage();
    }

    pub(super) fn show_usage_read(&mut self, read: UsageRead) {
        self.state.usage.week = Some(read.week);
        // An answer to an earlier click is late: the right one follows.
        if self.state.usage.ask == read.ask {
            self.state.usage.shown = Some(read.shown);
        }
    }

    /// Reads the numbers, and again each time there are more.
    pub(super) fn watch_usage(&mut self) {
        let ask = self.state.usage.ask.clone();
        self.send_bridge_cmd(UiCommand::WatchUsage(Some(ask)));
    }

    /// The button and Escape go back one step: to all videos, to Settings, or to the video.
    pub(super) fn close_usage(&mut self, cx: &mut Context<Self>) {
        if self.state.usage.from_video {
            self.state.usage.from_video = false;
            self.state.usage.ask = week();
            self.state.screen = AppScreen::YourVideo;
            self.sync_ambient_player(cx);
        } else if self.state.usage.ask.project.is_some() {
            let days = self.state.usage.ask.days;
            self.show_usage(Ask { days, ..week() });
        } else {
            self.state.screen = AppScreen::Settings(SettingsSection::General);
        }
    }

    pub(super) fn handle_usage_event(&mut self, event: UsageEvent, cx: &mut Context<Self>) {
        let ask = self.state.usage.ask.clone();
        match event {
            UsageEvent::Open => self.show_usage(week()),
            UsageEvent::Close => self.close_usage(cx),
            UsageEvent::Days(days) => self.show_usage(Ask {
                days,
                day: None,
                ..ask
            }),
            UsageEvent::Day(day) => {
                let day = (ask.day.as_ref() != Some(&day)).then_some(day);
                self.show_usage(Ask { day, ..ask });
            }
            UsageEvent::App(app) => {
                let open = &mut self.state.usage.app;
                *open = (*open != Some(app)).then_some(app);
            }
            UsageEvent::Video(project) => self.show_usage(Ask {
                days: ask.days,
                project: Some(project),
                day: None,
            }),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::shell::home::tests::editor;

    #[gpui::test]
    fn escape_takes_one_step_back_from_the_usage_page(cx: &mut gpui::TestAppContext) {
        let (view, cx) = editor(cx);
        view.update_in(cx, |v, window, cx| {
            let on_page = AppScreen::Settings(SettingsSection::Usage);
            let video = v.state.project.id.clone();
            // `/usage` in a video: this video, and back to it.
            v.open_usage(cx);
            assert_eq!(v.state.screen, on_page);
            assert_eq!(v.state.usage.ask.project.as_ref(), Some(&video));
            v.on_close_overlay(&CloseOverlay, window, cx);
            assert_eq!(v.state.screen, AppScreen::YourVideo);
            // From Settings: one video, all videos, Settings.
            v.handle_usage_event(UsageEvent::Open, cx);
            v.handle_usage_event(UsageEvent::Video(video), cx);
            v.on_close_overlay(&CloseOverlay, window, cx);
            assert_eq!(v.state.screen, on_page);
            assert_eq!(v.state.usage.ask, week());
            v.on_close_overlay(&CloseOverlay, window, cx);
            let settings = AppScreen::Settings(SettingsSection::General);
            assert_eq!(v.state.screen, settings);
        });
    }
}
