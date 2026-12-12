use std::fs::File;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};

use eframe::egui;
use glint_core::clip::export::Settings;
use glint_core::clip::glide::Glide;
use glint_core::clip::info::Info;
use glint_core::clip::math;
use glint_core::clip::project::file::{Document, MAX_BYTES, Source};

use super::{
    ClipApp, Media, Note, Opened, ProjectState, backend, is_sound, is_video, probe, project_state,
};
use crate::clip::closing::media_id;

pub(in crate::clip) fn is_project(path: &Path) -> bool {
    path.extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("glint"))
}

fn name(path: &Path) -> String {
    path.file_name()
        .unwrap_or_default()
        .to_string_lossy()
        .into_owned()
}

fn check_source(path: &Path) -> Result<(), String> {
    if !(is_video(path) || is_sound(path)) || !backend::local_file(path) {
        return Err("project media must be local files".into());
    }

    Ok(())
}

pub(in crate::clip) struct Reading {
    path: PathBuf,
    file: Document,
    sources: Vec<Media>,
}

impl Reading {
    pub(in crate::clip) fn open(path: PathBuf) -> Result<Box<Self>, String> {
        let path = std::path::absolute(path).map_err(|e| e.to_string())?;
        if !is_project(&path) || !backend::local_file(&path) {
            return Err("choose a local .glint file".into());
        }

        let mut bytes = Vec::new();
        File::open(&path)
            .and_then(|f| f.take(MAX_BYTES as u64 + 1).read_to_end(&mut bytes))
            .map_err(|e| e.to_string())?;
        let file = Document::decode(&bytes)?;

        Ok(Box::new(Self {
            path,
            file,
            sources: Vec::new(),
        }))
    }

    pub(in crate::clip) fn load(mut self: Box<Self>) -> Result<Box<Self>, String> {
        while let Some(source) = self.file.sources.get(self.sources.len()) {
            check_source(&source.path)?;
            if !std::fs::metadata(&source.path)
                .is_ok_and(|m| m.is_file() && m.len() == source.bytes)
            {
                return Ok(self);
            }

            let Opened { path, info, index } = if is_sound(&source.path) {
                Opened {
                    path: source.path.clone(),
                    info: backend::probe_sound(&source.path),
                    index: None,
                }
            } else {
                probe(source.path.clone())
            };
            let info = info.map_err(|e| format!("{} · {e}", name(&path)))?;
            self.sources
                .push(Media::of(path, info, index, source.bytes));
        }

        let media: Vec<_> = self.sources.iter().map(|m| &m.info).collect();
        self.file.validate(&media)?;
        for clip in &mut self.file.project.sounds {
            let tracks = &media[clip.source].tracks;
            let lane = &mut clip.edit.lanes[0];
            if lane.name.as_deref() == Some(lane.default_name(tracks)) {
                lane.name = None;
            }
        }

        Ok(self)
    }

    pub(in crate::clip) fn message(&self) -> String {
        let source = &self.file.sources[self.sources.len()];

        format!("{} is missing or changed · ", name(&source.path))
    }
}

impl ProjectState {
    fn snapshot(&self, pos: i64, export: Settings) -> Result<(Document, Vec<&Info>), String> {
        let mut project = self.project.clone();
        let mut indices = vec![0; self.sources.len()];
        let mut sources = Vec::new();
        let mut infos = Vec::new();
        for (i, media) in self.sources.iter().enumerate() {
            if i != 0 && !project.uses(i) {
                continue;
            }

            let path = std::path::absolute(&media.path).map_err(|e| e.to_string())?;
            check_source(&path)?;
            indices[i] = sources.len();
            sources.push(Source {
                path,
                bytes: media.bytes,
            });
            infos.push(&media.info);
        }

        for clip in project.all_clips_mut() {
            clip.source = indices[clip.source];
        }

        for clip in &mut project.sounds {
            let tracks = &infos[clip.source].tracks;
            if let Some(lane) = clip.edit.lanes.first_mut() {
                lane.name = Some(lane.name(tracks).to_owned());
            }
        }

        let mut file = Document::new(project, sources, self.current, pos, export);
        file.project_pos = self.project_pos;

        Ok((file, infos))
    }
}

fn write_project(path: &Path, bytes: &[u8]) -> Result<(), String> {
    if !is_project(path) || !backend::local_file(path) {
        return Err("choose a local .glint file".into());
    }

    let temp = math::unique_sibling(path, ".part", "glint");
    let mut file = File::create_new(&temp).map_err(|e| e.to_string())?;
    let result = file.write_all(bytes).and_then(|()| file.sync_all());
    drop(file);
    if let Err(e) = result.and_then(|()| std::fs::rename(&temp, path)) {
        let _ = std::fs::remove_file(temp);

        return Err(e.to_string());
    }

    Ok(())
}

impl ClipApp {
    pub(in crate::clip) fn project_source(&self, path: &Path) -> bool {
        let id = media_id(path);

        id == media_id(&self.path)
            || self.project_media.contains(&id)
            || self
                .project
                .as_ref()
                .is_some_and(|state| state.sources.iter().any(|m| media_id(&m.path) == id))
    }

    pub(in crate::clip) fn save_project(&mut self, ctx: &egui::Context) {
        if self.busy() || self.adding.is_some() || self.opening.is_some() {
            return self.toast(Note::Info(
                "wait for the current operation to finish".into(),
            ));
        }

        self.pause_for_project(ctx);
        let suggested = self
            .project
            .as_ref()
            .and_then(|state| state.document.clone())
            .unwrap_or_else(|| math::unique_sibling(&self.path, "", "glint"));
        let Some(path) = backend::save_dialog(self.owner(), &suggested, "glint") else {
            return;
        };

        match self.save_project_at(&path) {
            Ok(()) => self.toast(Note::Info(format!(
                "saved {} · keep the source files",
                name(&path)
            ))),
            Err(e) => self.toast(Note::Failed(format!("couldn't save project · {e}"))),
        }
    }

    fn pause_for_project(&mut self, ctx: &egui::Context) {
        self.pause();
        if let Some(t) = self.after_engine.take() {
            self.seek_project(ctx, t);
        }
    }

    fn save_project_at(&mut self, path: &Path) -> Result<(), String> {
        if self.project_source(path) {
            return Err("choose a different name to keep the source intact".into());
        }

        self.sync_edit();
        let state = self.project.as_mut().ok_or("no project")?;
        let (file, media) = state.snapshot(self.pos, self.saved.export)?;
        let bytes = file.encode(&media)?;
        write_project(path, &bytes)?;
        state.document = Some(path.to_path_buf());
        let media = file.sources.iter().map(|s| media_id(&s.path));
        self.protect_project_media(media);
        self.pristine = self.edit.clone();

        Ok(())
    }

    pub(in crate::clip) fn install_project(&mut self, ctx: &egui::Context, reading: Box<Reading>) {
        if reading.sources.len() < reading.file.sources.len() {
            return self.toast(Note::Missing(reading));
        }

        let Reading {
            path,
            file,
            sources,
        } = *reading;
        let Document {
            project,
            current,
            pos,
            project_pos,
            export,
            ..
        } = file;
        let Some(clip) = project.find(current).and_then(|id| project.clip(id)) else {
            return;
        };
        let m = &sources[clip.source];
        let opened = Opened {
            path: m.path.clone(),
            info: Ok(m.info.clone()),
            index: m.index.clone(),
        };
        self.saved.export = export;
        self.swap_in(ctx, opened, Some(clip.edit.clone()));
        self.protect_project_media(sources.iter().map(|m| media_id(&m.path)));
        self.pristine = self.edit.clone();
        self.pos = pos;
        self.playhead = Glide::new(pos);
        let mut state = project_state(project, sources, current);
        state.project_pos = project_pos;
        state.document = Some(path);
        self.project = Some(state);
        self.reconcile_project_pos();
    }

    pub(in crate::clip) fn locate_source(&mut self) {
        if self.busy() || self.adding.is_some() || self.opening.is_some() {
            return;
        }

        let Some(Note::Missing(mut reading)) = self.toast.take().map(|t| t.note) else {
            return;
        };
        self.pause();
        let missing = &reading.file.sources[reading.sources.len()].path;
        let pick = if is_sound(missing) {
            backend::open_sound_dialog
        } else {
            backend::open_dialog
        };
        let Some(path) = pick(self.owner(), reading.path.parent()) else {
            return self.toast(Note::Missing(reading));
        };

        reading.file.sources[reading.sources.len()].path = path;
        self.resume_project(reading.path.clone(), reading);
    }
}

#[cfg(test)]
mod tests;
