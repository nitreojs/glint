use glint_core::update::{AFTERGLOW, GLINT, release};

use super::*;

struct Tray {
    updates: Updates,
    notifications: bool,
    mode: UpdateMode,
    jobs: Vec<(bool, bool)>,
    clicks: Vec<Click>,
    restarted: bool,
}

impl Host for Tray {
    fn updates(&mut self) -> &mut Updates {
        &mut self.updates
    }

    fn window(&self) -> HWND {
        HWND::default()
    }

    fn update_settings(&self) -> (UpdateMode, bool) {
        (self.mode, false)
    }

    fn update_notifications(&self) -> bool {
        self.notifications
    }

    fn update_proxy(&self) -> Result<Setting, String> {
        Ok(Setting::None)
    }

    fn idle(&self) -> bool {
        true
    }

    fn notify_update(&mut self, _: &str, _: &str, _: bool, click: Click) {
        self.clicks.push(click);
    }

    fn mark_update_ready(&mut self, _: bool) {}

    fn exit_for_update(&mut self) {
        unreachable!()
    }

    fn schedule_update_check(&self, ms: u32) {
        assert_eq!(ms, CHECK_EVERY_MS);
    }

    fn start_update_job(&mut self, download: bool, _: bool, manual: bool, _: bool) {
        self.jobs.push((download, manual));
    }

    fn restart_into_update(&mut self) {
        self.restarted = true;
    }
}

#[test]
fn muting_update_notifications_keeps_checks_and_manual_installs() {
    let releases = release::parse(include_str!(
        "../../../../core/src/update/fixtures/releases-with-afterglow.json"
    ))
    .unwrap();

    for product in [GLINT, AFTERGLOW] {
        let build = Build {
            product,
            version: "0.0.1",
        };
        let candidate = release::pick(&product, &releases, &build.current(), false).unwrap();
        let mut tray = Tray {
            updates: Updates::new(build),
            notifications: false,
            mode: UpdateMode::Auto,
            jobs: Vec::new(),
            clicks: Vec::new(),
            restarted: false,
        };

        tray.on_check_timer();
        tray.mode = UpdateMode::Notify;
        tray.on_check_timer();
        tray.mode = UpdateMode::Off;
        tray.on_check_timer();
        tray.check_now(0);

        assert_eq!(tray.jobs, [(true, false), (false, false), (false, true)]);

        tray.updates.available = Some(candidate.clone());
        tray.updates.announce = true;
        tray.when_idle();

        assert!(tray.clicks.is_empty());
        assert!(!tray.updates.announce);
        assert!(tray.updates.announced.is_none());
        assert_eq!(tray.updates.available.as_ref(), Some(&candidate));

        tray.updates.available = None;
        tray.updates.ready = Some(Staged {
            version: candidate.version,
            tag: candidate.tag,
            exe: candidate.exe.name.into(),
        });
        tray.updates.announce = true;
        tray.when_idle();

        assert!(tray.clicks.is_empty());
        assert!(tray.updates.ready_version().is_some());

        tray.notifications = true;
        tray.when_idle();
        assert!(tray.clicks.is_empty());

        tray.updates.announce = true;
        tray.when_idle();
        assert_eq!(tray.clicks, [Click::Install]);

        tray.notifications = false;
        tray.install_update();
        assert!(tray.restarted);
    }
}
