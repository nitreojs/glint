use std::collections::HashSet;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use super::Project;
use crate::clip::edit::{Edit, MAX_VOLUME, Speed};
use crate::clip::export::{self, Settings};
use crate::clip::info::Info;
use crate::clip::math::{GIF_FPS, Range, SECOND};
use crate::record::keys::KeyLabel;

const VERSION: u32 = 1;
pub(super) const MAX_TIME: i64 = 365 * 24 * 60 * 60 * SECOND;
pub const MAX_BYTES: usize = 16 * 1024 * 1024;

#[derive(Serialize, Deserialize)]
pub struct Source {
    pub path: PathBuf,
    pub bytes: u64,
}

#[derive(Serialize, Deserialize)]
pub struct Document {
    version: u32,
    pub sources: Vec<Source>,
    pub project: Project,
    pub current: u32,
    pub pos: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project_pos: Option<i64>,
    pub export: Settings,
}

impl Document {
    pub fn new(
        project: Project,
        sources: Vec<Source>,
        current: u32,
        pos: i64,
        export: Settings,
    ) -> Self {
        Self {
            version: VERSION,
            sources,
            project,
            current,
            pos,
            project_pos: None,
            export,
        }
    }

    pub fn encode(&self, media: &[&Info]) -> Result<Vec<u8>, String> {
        self.validate(media)?;
        let bytes = serde_json::to_vec(self).map_err(|e| e.to_string())?;
        if bytes.len() > MAX_BYTES {
            return Err("project exceeds 16 mb".into());
        }

        Ok(bytes)
    }

    pub fn decode(bytes: &[u8]) -> Result<Self, String> {
        if bytes.len() > MAX_BYTES {
            return Err("project exceeds 16 mb".into());
        }

        let mut file: Self = serde_json::from_slice(bytes).map_err(|_| "invalid glint project")?;
        if file.version != VERSION {
            return Err("unsupported project version".into());
        }

        if file.project.tracks.iter().all(|t| t.number == 0) {
            for (i, track) in file.project.tracks.iter_mut().enumerate() {
                track.number = i as u32 + 1;
            }
        }

        file.check_layout()?;
        file.project.next_key = file.project.all_clips().map(|c| c.key).max().unwrap_or(0) + 1;

        Ok(file)
    }

    fn check_layout(&self) -> Result<(), String> {
        let project = &self.project;
        let mut numbers = HashSet::new();
        if !(1..=256).contains(&self.sources.len())
            || self
                .sources
                .iter()
                .any(|s| s.path.as_os_str().len() > 32767)
            || project.tracks.len() > 128
            || project.tracks.iter().any(|t| {
                !(1..=u32::MAX / 2).contains(&t.number)
                    || !numbers.insert(t.number)
                    || t.clips.is_empty()
                    || !t.clips.is_sorted_by_key(|c| c.at)
            })
        {
            return Err("invalid project tracks".into());
        }

        let mut rows = HashSet::new();
        if project.sound_order.len() > 4096
            || project
                .sound_order
                .iter()
                .any(|name| name.len() > 1024 || !rows.insert(name))
        {
            return Err("invalid sound order".into());
        }

        let mut keys = HashSet::new();
        let mut used = HashSet::from([0]);
        for c in project.all_clips() {
            if !(1..=u32::MAX / 2).contains(&c.key)
                || !keys.insert(c.key)
                || c.source >= self.sources.len()
                || !(0..MAX_TIME).contains(&c.at)
            {
                return Err("invalid project clip".into());
            }
            used.insert(c.source);
        }

        if keys.len() > 4096
            || project.find(self.current).is_none()
            || used.len() != self.sources.len()
        {
            return Err("invalid project sources".into());
        }

        Ok(())
    }

    pub fn validate(&self, media: &[&Info]) -> Result<(), String> {
        self.check_layout()?;
        if media.len() != self.sources.len() || media[0].size.0 == 0 || media[0].size.1 == 0 {
            return Err("missing project media".into());
        }

        for c in self.project.all_clips() {
            let info = media[c.source];
            if !valid_edit(&c.edit, info)
                || (c.key == self.current && !(0..=info.duration).contains(&self.pos))
                || c.is_empty()
                || c.end() > MAX_TIME
            {
                return Err("project edits don't match the media".into());
            }
        }

        if self
            .project_pos
            .is_some_and(|t| !self.project.is_multi() || !(0..self.project.duration()).contains(&t))
        {
            return Err("invalid project playhead".into());
        }

        if self
            .project
            .clips()
            .any(|(_, clip)| media[clip.source].is_audio_only() || clip.sound_fades != (0, 0))
        {
            return Err("a video track needs a video".into());
        }

        for clip in &self.project.sounds {
            let info = media[clip.source];
            let edit = &clip.edit;
            let fade_range = 0..=clip.len();
            if !info.is_audio_only()
                || info.tracks.len() != 1
                || edit.lanes.len() != 1
                || edit.lanes[0].source != Some(0)
                || edit.crop.is_some()
                || edit.clicks.is_some()
                || edit.keys.is_some()
                || edit.segments.len() != 1
                || edit.segments[0].speed != Speed::NORMAL
                || !fade_range.contains(&clip.sound_fades.0)
                || !fade_range.contains(&clip.sound_fades.1)
                || !self
                    .project
                    .sound_fits(clip, |source| &media[source].tracks)
            {
                return Err("invalid imported sound".into());
            }
        }

        let s = &self.export;
        if !GIF_FPS.contains(&s.gif_fps)
            || s.height.is_some_and(|h| !export::HEIGHTS.contains(&h))
            || s.fps.is_some_and(|f| !export::VIDEO_FPS.contains(&f))
            || s.kbps.is_some_and(|k| !export::KBPS.contains(&k))
            || s.target_mb == Some(0)
            || [
                s.target_mb.is_some(),
                s.kbps.is_some(),
                s.compress.is_some(),
            ]
            .into_iter()
            .filter(|v| *v)
            .count()
                > 1
        {
            return Err("invalid project export settings".into());
        }

        Ok(())
    }
}

fn valid_edit(edit: &Edit, info: &Info) -> bool {
    let len = info.duration;
    let valid = |r: Range| r.start >= 0 && r.start < r.end && r.end <= len;
    let mut previous = 0;
    if !(1..=MAX_TIME).contains(&len) || !valid(edit.range) {
        return false;
    }

    for s in &edit.segments {
        if s.start != previous || s.end <= s.start || s.speed != Speed::from_milli(s.speed.milli())
        {
            return false;
        }
        previous = s.end;
    }

    if previous != len
        || edit.lanes.len() > 128
        || edit.markers.len() > 4096
        || edit.segments.len() > 4096
        || !edit.markers.is_sorted_by(|a, b| a < b)
        || edit.markers.iter().any(|t| !(0..=len).contains(t))
        || edit.crop.is_some_and(|c| {
            c.w == 0
                || c.h == 0
                || c.x.checked_add(c.w).is_none_or(|x| x > info.size.0)
                || c.y.checked_add(c.h).is_none_or(|y| y > info.size.1)
        })
    {
        return false;
    }

    let mut streams = HashSet::new();
    for lane in &edit.lanes {
        if lane.volume > MAX_VOLUME
            || !(0..=MAX_TIME).contains(&lane.fades.0)
            || !(0..=MAX_TIME).contains(&lane.fades.1)
            || (lane.fades != (0, 0) && (lane.source.is_none() || info.is_audio_only()))
            || lane
                .source
                .is_some_and(|i| i >= info.tracks.len() || !streams.insert(i))
            || lane.name.as_ref().is_some_and(|n| n.len() > 1024)
            || !lane.cuts.is_sorted_by(|a, b| a < b)
            || lane.cuts.iter().any(|t| !(1..len).contains(t))
            || lane
                .gains
                .iter()
                .any(|g| !valid(g.range) || g.volume > MAX_VOLUME)
            || lane
                .gains
                .windows(2)
                .any(|g| g[0].range.end > g[1].range.start)
        {
            return false;
        }
    }

    let valid_press = |at, end: Option<i64>| {
        (0..=MAX_TIME).contains(&at) && end.is_none_or(|t| (at..=MAX_TIME).contains(&t))
    };

    if let Some(clicks) = &edit.clicks
        && (!(0.1..=16.0).contains(&clicks.scale)
            || clicks.list.iter().any(|c| {
                !valid_press(c.down, c.up)
                    || !(0.0..=info.size.0 as f32).contains(&c.x)
                    || !(0.0..=info.size.1 as f32).contains(&c.y)
            }))
    {
        return false;
    }

    if let Some(keys) = &edit.keys
        && (!(0.1..=16.0).contains(&keys.scale)
            || keys.list.iter().any(|k| {
                !valid_press(k.at, k.hold)
                    || matches!(&k.main, KeyLabel::Text(text) if text.len() > 256)
            }))
    {
        return false;
    }

    true
}

#[cfg(test)]
mod tests;
