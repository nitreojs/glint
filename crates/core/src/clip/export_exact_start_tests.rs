use super::tests::{edit, index, info, src};
use super::{Edit, Job, MB, Reencode, SECOND, Settings, Video, plan_why};

fn exact() -> Settings {
    Settings {
        exact_start: true,
        ..Settings::default()
    }
}

#[test]
fn exact_start_is_local_to_this_export() {
    let saved = serde_json::to_value(exact()).unwrap();
    let restored: Settings = serde_json::from_value(saved.clone()).unwrap();

    assert!(saved.get("exact_start").is_none());
    assert!(!restored.exact_start);
}

#[test]
fn exact_start_keeps_the_budget_and_the_requested_range() {
    let info = info(1);
    let idx = index(1);
    let source = src(&info, Some(&idx));
    let settings = Settings {
        target_mb: Some(25),
        ..exact()
    };

    let (job, why) = plan_why(&edit(1), &settings, &source);

    assert_eq!(why, [Reencode::ExactStart]);
    assert_eq!(job.len(), 12 * SECOND);
    let Job::Video(video) = job else { panic!() };

    assert_eq!(video.target, Some(25 * MB));
    assert_eq!(video.early(), 0);
    assert!(matches!(video.video, Video::Encode { qp: None, .. }));
}

#[test]
fn exact_start_also_applies_after_a_removed_section() {
    let info = info(1);
    let idx = index(1);
    let source = src(&info, Some(&idx));
    let mut edit = Edit::new(info.duration, 1);
    assert!(edit.split(7 * SECOND, 1));
    assert!(edit.split(9 * SECOND, 1));
    assert!(edit.toggle_removed(1));

    let (copy, _) = plan_why(&edit, &Settings::default(), &source);
    let (job, why) = plan_why(&edit, &exact(), &source);

    let Job::Video(copy) = copy else { panic!() };
    let Job::Video(video) = job else { panic!() };

    assert_eq!(copy.early(), 0);
    assert!(copy.needs_exact_start(&source));
    assert_eq!(why, [Reencode::ExactStart]);
    assert!(matches!(video.video, Video::Encode { .. }));
    assert_eq!(video.pieces[1].lead, 9 * SECOND);
}

#[test]
fn exact_start_leaves_smart_cuts_aligned_copies_and_other_encodes_alone() {
    let mut info = info(1);
    let idx = index(1);
    let mut edit = edit(1);
    let unchanged = |edit: &Edit, info: &super::Info, settings: Settings| {
        let source = src(info, Some(&idx));
        let requested = Settings {
            exact_start: true,
            ..settings
        };

        let expected = plan_why(edit, &settings, &source);
        let actual = plan_why(edit, &requested, &source);

        assert_eq!(actual, expected);
    };

    unchanged(
        &edit,
        &info,
        Settings {
            target_mb: Some(10),
            ..Settings::default()
        },
    );
    unchanged(
        &edit,
        &info,
        Settings {
            height: Some(720),
            ..Settings::default()
        },
    );
    edit.range.start = 4 * SECOND;
    unchanged(&edit, &info, Settings::default());
    info.snap = None;
    edit.range.start += SECOND / 60;
    unchanged(&edit, &info, Settings::default());
    edit.range.start = 3 * SECOND;
    unchanged(&edit, &info, Settings::default());
}
