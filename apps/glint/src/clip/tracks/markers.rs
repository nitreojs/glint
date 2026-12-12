use glint_core::clip::project::Project;

use super::View;

#[derive(Clone, Copy)]
pub(super) struct Marker {
    pub key: u32,
    pub source: i64,
    pub at: i64,
}

pub(super) fn visible(project: &Project, view: View) -> Vec<Marker> {
    let mut markers = Vec::new();
    let shown = view.start..=view.start + view.span;
    for (_, clip) in project.clips() {
        if clip.edit.markers.is_empty() {
            continue;
        }

        let mut pieces = clip.edit.timed().into_iter().peekable();
        let mut offset = clip.at;
        for &source in &clip.edit.markers {
            while let Some(piece) = pieces.next_if(|piece| piece.range.end <= source) {
                offset += piece.len();
            }

            let Some(piece) = pieces.peek().filter(|p| p.range.start <= source) else {
                continue;
            };

            let at = offset + piece.speed.output_delta(source - piece.range.start);
            if shown.contains(&at) {
                markers.push(Marker {
                    key: clip.key,
                    source,
                    at,
                });
            }
        }
    }

    markers
}
