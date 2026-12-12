use super::{Clip, Project, VideoTrack};
use crate::clip::info::Track;

impl Clip {
    pub fn sound_name<'a, 'b: 'a>(
        &'a self,
        tracks: impl FnOnce(usize) -> &'b [Track],
    ) -> Option<&'a str> {
        let [lane] = self.edit.lanes.as_slice() else {
            return None;
        };

        Some(lane.name(tracks(self.source)))
    }

    pub fn trim_sound(&mut self, start: bool, to: i64, duration: i64, min_len: i64) {
        let Some(last) = self.edit.segments.last() else { return };
        let min_len = min_len.max(1).min(self.len());
        let range = &mut self.edit.range;
        let zero = self.at - range.start;
        if start {
            range.set_start(to.max(0) - zero, min_len);
            self.at = zero + range.start;
        } else {
            range.set_end(to.min(duration) - zero, last.end, min_len);
        }

        let (near, far) = if start {
            (&mut self.sound_fades.0, &mut self.sound_fades.1)
        } else {
            (&mut self.sound_fades.1, &mut self.sound_fades.0)
        };
        *far = (*far).min(range.len());
        *near = (*near).min(range.len() - *far);
    }
}

impl Project {
    pub fn sound(&self, key: u32) -> Option<&Clip> {
        self.sounds.iter().find(|sound| sound.key == key)
    }

    pub fn sound_fits<'a>(
        &self,
        clip: &Clip,
        tracks: impl Fn(usize) -> &'a [Track] + Copy,
    ) -> bool {
        let Some(name) = clip.sound_name(tracks) else {
            return false;
        };
        let others = self.sounds.iter().filter(|other| {
            other.key != clip.key && other.sound_name(tracks) == Some(name)
        });

        clip.at >= 0
            && !clip.is_empty()
            && (clip.end() <= self.duration()
                || self.sound(clip.key).is_some_and(|previous| clip.end() <= previous.end()))
            && VideoTrack::fits_among(clip.span(), others)
    }

    pub fn split_sound<'a>(
        &mut self,
        key: u32,
        at: i64,
        min_len: i64,
        tracks: impl Fn(usize) -> &'a [Track] + Copy,
    ) -> Option<u32> {
        let index = self.sounds.iter().position(|c| c.key == key)?;
        let clip = &self.sounds[index];
        let time = clip.source_at(at)?;
        if at - clip.at < min_len || clip.end() - at < min_len {
            return None;
        }

        let mut left = clip.clone();
        let mut right = clip.clone();
        left.edit.range.end = time;
        right.edit.range.start = time;
        right.at = at;
        left.sound_fades = (clip.sound_fades.0.min(left.edit.range.len()), 0);
        right.sound_fades = (0, clip.sound_fades.1.min(right.edit.range.len()));
        if !self.sound_fits(&left, tracks) || !self.sound_fits(&right, tracks) {
            return None;
        }

        let right = self.keyed(right);
        let key = right.key;
        self.sounds[index] = left;
        self.sounds.insert(index + 1, right);

        Some(key)
    }

    pub fn duplicate_sound<'a>(
        &mut self,
        key: u32,
        tracks: impl Fn(usize) -> &'a [Track] + Copy,
    ) -> Option<u32> {
        let original = self.sound(key)?;
        let name = original.sound_name(tracks)?;
        let mut copy = original.clone();
        copy.at = original.end();

        let occupied = self.sounds.iter().any(|other| {
            other.sound_name(tracks) == Some(name)
                && other.at < copy.end()
                && copy.at < other.end()
        });
        if occupied || copy.end() > self.duration() {
            let names: Vec<_> = self.all_clips().flat_map(|clip| {
                let source = tracks(clip.source);
                clip.edit.lanes.iter().map(move |lane| lane.name(source))
            }).collect();
            let free = (2..).map(|i| format!("{name} {i}")).find(|s| !names.contains(&s.as_str()))?;
            copy.at = original.at;
            copy.edit.rename(0, &free, tracks(copy.source));
        }

        if !self.sound_fits(&copy, tracks) {
            return None;
        }

        let copy = self.keyed(copy);
        let key = copy.key;
        self.sounds.push(copy);

        Some(key)
    }
}
