use super::*;
use glint_core::clip::math::Range;
use glint_core::clip::project::SoundFades;

#[test]
fn waveform_peaks_follow_the_equal_power_fade_including_crossfades() {
    let ctx = Context::default();
    let wave = Waveform {
        color: Color32::BLUE,
        hot: Color32::RED,
        gain: 1.0,
    };
    let span = Range { start: 0, end: 99 };
    let fades = SoundFades::new((50, 0), (0, 50), span.len());
    let mut output = ctx.run_ui(Default::default(), |ui| {
        let rect = Rect::from_min_max(pos2(0.0, 0.0), pos2(99.0, 100.0));
        wave.paint(
            ui.painter(),
            rect,
            &[255; 99],
            |x| x as i64 * BUCKET,
            &[],
            |x| fades.level(span, x.round() as i64),
        );
    });
    output.textures_delta.clear();

    let mesh = output
        .shapes
        .iter()
        .find_map(|s| match &s.shape {
            Shape::Mesh(m) if m.vertices.len() == 33 * 4 => Some(m),
            _ => None,
        })
        .unwrap();
    let height = |column: usize| {
        let bar = &mesh.vertices[column * 4..column * 4 + 4];
        let bounds = Rect::from_points(&bar.iter().map(|v| v.pos).collect::<Vec<_>>());

        bounds.height()
    };

    assert!(height(0) < 25.0 && height(32) < 25.0);
    assert!((height(8) - 80.0 * fades.level(span, 26).sqrt()).abs() < 0.01);
    assert!(height(16) > 79.0);
}
