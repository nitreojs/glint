use glint_core::config::Config;
#[cfg(not(target_os = "linux"))]
use glint_core::config::audio::{MAX_TRACKS, track_name};

#[cfg(not(target_os = "linux"))]
mod about;
#[cfg(any(windows, target_os = "linux"))]
pub(super) mod audio;
#[cfg(windows)]
pub(super) mod found;
#[cfg(not(target_os = "linux"))]
pub(super) mod general;
#[cfg(windows)]
pub(super) mod output;
#[cfg(not(target_os = "linux"))]
mod output_page;
mod recording;
mod screenshots;
pub(super) mod toolbar;
#[cfg(not(target_os = "linux"))]
pub(super) mod uploads;

#[derive(Clone, Copy, PartialEq)]
pub(super) enum Section {
    #[cfg(not(target_os = "linux"))]
    General,
    Recording,
    #[cfg(not(target_os = "linux"))]
    Overlays,
    Audio,
    Screenshots,
    Toolbar,
    #[cfg(not(target_os = "linux"))]
    Uploads,
    #[cfg(not(target_os = "linux"))]
    Output,
    #[cfg(windows)]
    Updates,
    #[cfg(not(target_os = "linux"))]
    About,
}

pub(super) const SECTIONS: &[Section] = &[
    #[cfg(not(target_os = "linux"))]
    Section::General,
    Section::Recording,
    #[cfg(not(target_os = "linux"))]
    Section::Overlays,
    Section::Audio,
    Section::Screenshots,
    Section::Toolbar,
    #[cfg(not(target_os = "linux"))]
    Section::Uploads,
    #[cfg(not(target_os = "linux"))]
    Section::Output,
    #[cfg(windows)]
    Section::Updates,
    #[cfg(not(target_os = "linux"))]
    Section::About,
];

impl Section {
    pub(super) fn name(self) -> &'static str {
        match self {
            #[cfg(not(target_os = "linux"))]
            Section::General => "general",
            Section::Recording => "recording",
            #[cfg(not(target_os = "linux"))]
            Section::Overlays => "overlays",
            Section::Audio => "audio",
            Section::Screenshots => "screenshots",
            Section::Toolbar => "toolbar",
            #[cfg(not(target_os = "linux"))]
            Section::Uploads => "uploads",
            #[cfg(not(target_os = "linux"))]
            Section::Output => "output",
            #[cfg(windows)]
            Section::Updates => "updates",
            #[cfg(not(target_os = "linux"))]
            Section::About => "about",
        }
    }

    /// How many of this section's settings differ between `a` and `b`.
    pub(super) fn changes(self, a: &Config, b: &Config) -> usize {
        let n = |same: bool| usize::from(!same);
        match self {
            #[cfg(not(target_os = "linux"))]
            Section::General => {
                n(a.hotkey == b.hotkey)
                    + n(a.screenshot_hotkey == b.screenshot_hotkey)
                    + n(a.fullscreen_hotkey == b.fullscreen_hotkey)
                    + n(a.monitor_hotkey == b.monitor_hotkey)
                    + n(a.pause_hotkey == b.pause_hotkey)
                    + n(a.launch_at_startup == b.launch_at_startup)
                    + n(a.explorer_menu == b.explorer_menu)
                    + n(a.freeze_screen == b.freeze_screen)
                    + n(a.ui_elements == b.ui_elements)
                    + n(a.crosshair == b.crosshair)
                    + n(a.magnifier == b.magnifier)
                    + n(a.notify_success == b.notify_success)
                    + n(a.accent_rgb() == b.accent_rgb() && a.accent_custom_rgb() == b.accent_custom_rgb())
            }
            Section::Recording => {
                #[cfg(target_os = "linux")]
                let extra = n(a.linux_encoder == b.linux_encoder);
                #[cfg(not(target_os = "linux"))]
                let extra = n(a.codec == b.codec)
                    + n(a.effort == b.effort)
                    + n(a.countdown == b.countdown)
                    + n(a.indicator_inside == b.indicator_inside)
                    + n(a.open_trimmer == b.open_trimmer)
                    + n(a.after_trim == b.after_trim);
                n(a.fps == b.fps)
                    + n(a.quality == b.quality)
                    + n(a.draw_cursor == b.draw_cursor)
                    + extra
            }
            // "in the video" is one row for both overlays' modes
            #[cfg(not(target_os = "linux"))]
            Section::Overlays => {
                n(a.click_highlights == b.click_highlights)
                    + n(a.keystrokes == b.keystrokes)
                    + n(a.keystroke_position == b.keystroke_position)
                    + n(a.clicks == b.clicks && a.keystrokes_mode == b.keystrokes_mode)
            }
            #[cfg(target_os = "linux")]
            Section::Audio => audio::changes(a, b),
            #[cfg(not(target_os = "linux"))]
            Section::Audio => {
                let (x, y) = (&a.audio_sources, &b.audio_sources);
                let named = |n| track_name(&a.audio_track_names, n) != track_name(&b.audio_track_names, n);
                x.iter().zip(y).filter(|(s, t)| s != t).count() + x.len().abs_diff(y.len()) + (1..=MAX_TRACKS).filter(|&n| named(n)).count()
            }
            Section::Screenshots => {
                #[cfg(target_os = "linux")]
                let extra = n(a.output_dir == b.output_dir);
                #[cfg(not(target_os = "linux"))]
                let extra = n(a.screenshot_style == b.screenshot_style)
                    + n(a.screenshot_cursor == b.screenshot_cursor)
                    + n(a.screenshot_upload == b.screenshot_upload)
                    + n(a.find_text == b.find_text);
                n(a.screenshot_format == b.screenshot_format)
                    + n(a.screenshot_quality == b.screenshot_quality)
                    + n(a.screenshot_copy == b.screenshot_copy)
                    + n(a.screenshot_save == b.screenshot_save)
                    + extra
            }
            Section::Toolbar => n(a.toolbar == b.toolbar) + n(a.toolbar_keys == b.toolbar_keys),
            #[cfg(not(target_os = "linux"))]
            Section::Uploads => {
                n(a.upload_destination == b.upload_destination)
                    + n(a.litterbox_expiry == b.litterbox_expiry)
                    + n(a.upload_copy_link == b.upload_copy_link)
                    + n(a.recording_upload == b.recording_upload)
                    + n(a.upload_proxy == b.upload_proxy)
            }
            #[cfg(not(target_os = "linux"))]
            Section::Output => n(a.output_dir == b.output_dir) + n(a.file_name == b.file_name),
            #[cfg(windows)]
            Section::Updates => {
                n(a.update_mode == b.update_mode)
                    + n(a.update_beta == b.update_beta)
                    + n(a.update_notifications == b.update_notifications)
            }
            #[cfg(not(target_os = "linux"))]
            Section::About => 0,
        }
    }

    /// Puts this section's settings back to their defaults.
    pub(super) fn reset(self, cfg: &mut Config) {
        let d = Config::default();
        match self {
            #[cfg(not(target_os = "linux"))]
            Section::General => {
                cfg.hotkey = d.hotkey;
                cfg.screenshot_hotkey = d.screenshot_hotkey;
                cfg.fullscreen_hotkey = d.fullscreen_hotkey;
                cfg.monitor_hotkey = d.monitor_hotkey;
                cfg.pause_hotkey = d.pause_hotkey;
                cfg.launch_at_startup = d.launch_at_startup;
                cfg.explorer_menu = d.explorer_menu;
                cfg.freeze_screen = d.freeze_screen;
                cfg.ui_elements = d.ui_elements;
                cfg.crosshair = d.crosshair;
                cfg.magnifier = d.magnifier;
                cfg.notify_success = d.notify_success;
                cfg.accent = d.accent;
                cfg.accent_custom = d.accent_custom;
            }
            Section::Recording => {
                cfg.fps = d.fps;
                cfg.quality = d.quality;
                cfg.draw_cursor = d.draw_cursor;
                #[cfg(target_os = "linux")]
                {
                    cfg.linux_encoder = d.linux_encoder;
                }
                #[cfg(not(target_os = "linux"))]
                {
                    cfg.codec = d.codec;
                    cfg.effort = d.effort;
                    cfg.countdown = d.countdown;
                    cfg.indicator_inside = d.indicator_inside;
                    cfg.open_trimmer = d.open_trimmer;
                    cfg.after_trim = d.after_trim;
                }
            }
            #[cfg(not(target_os = "linux"))]
            Section::Overlays => {
                cfg.click_highlights = d.click_highlights;
                cfg.clicks = d.clicks;
                cfg.keystrokes = d.keystrokes;
                cfg.keystroke_position = d.keystroke_position;
                cfg.keystrokes_mode = d.keystrokes_mode;
            }
            #[cfg(target_os = "linux")]
            Section::Audio => audio::reset(cfg),
            #[cfg(not(target_os = "linux"))]
            Section::Audio => {
                cfg.audio_sources = d.audio_sources;
                cfg.audio_track_names = d.audio_track_names;
            }
            Section::Screenshots => {
                cfg.screenshot_format = d.screenshot_format;
                cfg.screenshot_quality = d.screenshot_quality;
                cfg.screenshot_copy = d.screenshot_copy;
                cfg.screenshot_save = d.screenshot_save;
                #[cfg(target_os = "linux")]
                {
                    cfg.output_dir = d.output_dir;
                }
                #[cfg(not(target_os = "linux"))]
                {
                    cfg.screenshot_style = d.screenshot_style;
                    cfg.screenshot_cursor = d.screenshot_cursor;
                    cfg.screenshot_upload = d.screenshot_upload;
                    cfg.find_text = d.find_text;
                }
            }
            Section::Toolbar => {
                cfg.toolbar = d.toolbar;
                cfg.toolbar_keys = d.toolbar_keys;
            }
            #[cfg(not(target_os = "linux"))]
            Section::Uploads => {
                cfg.upload_destination = d.upload_destination;
                cfg.litterbox_expiry = d.litterbox_expiry;
                cfg.upload_copy_link = d.upload_copy_link;
                cfg.recording_upload = d.recording_upload;
                cfg.upload_proxy = d.upload_proxy;
            }
            #[cfg(not(target_os = "linux"))]
            Section::Output => {
                cfg.output_dir = d.output_dir;
                cfg.file_name = d.file_name;
            }
            #[cfg(windows)]
            Section::Updates => {
                cfg.update_mode = d.update_mode;
                cfg.update_beta = d.update_beta;
                cfg.update_notifications = d.update_notifications;
            }
            #[cfg(not(target_os = "linux"))]
            Section::About => {}
        }
    }
}
