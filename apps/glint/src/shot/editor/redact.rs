//! The redact tool: opaque masks over sensitive text. Choosing it has the host read the shot's
//! text (off the UI thread) and hands the editor what it found; each suggestion becomes a mask
//! that a click turns off and on again, in one undo step.

use std::time::{Duration, Instant};

use glint_core::geom::rect::Rect;
use glint_core::text::sensitive::{Match, summary};

use super::marks::Mark;
use super::native::{Painter, Surface as Dib};
use super::{Editor, Event};

/// How long what the tool found stays in the pill.
const TOLD: Duration = Duration::from_millis(4500);

/// A suggestion covered this much by a mask already isn't suggested again.
const COVERED: f32 = 0.5;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Read {
    #[default]
    Idle,
    /// The tool was just chosen: the host reads the shot.
    Wanted,
    /// Being read: the request's number and the client rect the pixels came from.
    Reading(u64, Rect),
}

#[derive(Default)]
pub(super) struct Redact {
    read: Read,
    next: u64,
    told: Option<(String, Instant)>,
}

/// What the host reads text in: the shot's pixels as they are now, and where they sit.
pub(crate) struct Reading {
    pub(crate) id: u64,
    pub(crate) pixels: Vec<u32>,
    pub(crate) rect: Rect,
}

fn area(r: Rect) -> f32 {
    r.w as f32 * r.h as f32
}

impl Editor {
    /// The tool was chosen: read the shot again.
    pub(super) fn start_reading(&mut self) {
        self.redact.read = Read::Wanted;
        self.redact.told = None;
    }

    /// Whether the tool just asked for the shot's text; the host then reads `Reading::pixels` and
    /// answers with [`Editor::set_redaction`].
    pub(crate) fn take_redact_request(&mut self, bright: &Dib, painter: &Painter) -> Option<Reading> {
        if self.redact.read != Read::Wanted {
            return None;
        }
        self.redact.read = Read::Idle;
        self.commit();
        match self.raster(bright, painter) {
            Ok((pixels, rect)) if rect.w > 0 && rect.h > 0 => {
                let id = self.redact.next;
                self.redact.next += 1;
                self.redact.read = Read::Reading(id, rect);
                Some(Reading { id, pixels, rect })
            }
            _ => {
                self.tell("nothing to read here · drag to hide something");
                None
            }
        }
    }

    /// The host can't read text: the tool still masks by hand.
    #[cfg_attr(not(target_os = "macos"), allow(dead_code))]
    pub(crate) fn decline_redaction(&mut self, reason: &str) {
        if self.redact.read == Read::Wanted {
            self.redact.read = Read::Idle;
            self.tell(&format!("{reason} · drag to hide something"));
        }
    }

    /// What reading `id` found, in the shot's pixels (`Err`: why it couldn't read).
    pub(crate) fn set_redaction(&mut self, id: u64, found: Result<Vec<Match>, String>) -> Event {
        let Read::Reading(current, from) = self.redact.read else { return Event::None };
        if current != id {
            return Event::None;
        }
        self.redact.read = Read::Idle;
        let found = match found {
            Ok(found) => found,
            Err(reason) => {
                self.tell(&format!("{reason} · drag to hide something"));
                return Event::Repaint;
            }
        };
        let fresh: Vec<(glint_core::text::sensitive::Kind, Rect)> = found
            .iter()
            .filter_map(|m| Some((m.kind, m.rect.offset(from.x, from.y).intersect(&from)?)))
            .filter(|(_, r)| !self.masked(*r))
            .collect();
        if fresh.is_empty() {
            let none = if found.is_empty() { "nothing sensitive found" } else { "nothing new to hide" };
            self.tell(&format!("{none} · drag to hide something"));
            return Event::Repaint;
        }
        self.remember();
        let kinds: Vec<_> = fresh.iter().map(|(k, _)| *k).collect();
        self.marks.extend(fresh.into_iter().map(|(kind, rect)| Mark::Mask { rect, kind: Some(kind), off: false }));
        self.picked = None;
        self.touch();
        self.tell(&format!("hid {} · click one to keep it", summary(&kinds)));

        Event::Repaint
    }

    fn masked(&self, r: Rect) -> bool {
        self.marks.iter().any(|m| match m {
            Mark::Mask { rect, .. } => rect.intersect(&r).is_some_and(|i| area(i) >= COVERED * area(r)),
            _ => false,
        })
    }

    fn tell(&mut self, text: &str) {
        self.redact.told = Some((text.to_owned(), Instant::now()));
    }

    /// A click on a mask with the tool: it leaves the picture, or comes back.
    pub(super) fn toggle_mask(&mut self, index: usize) {
        self.remember();
        if let Mark::Mask { off, .. } = &mut self.marks[index] {
            *off = !*off;
        }
        self.touch();
    }

    /// What the pill says about the tool: that it's reading, or what it found.
    pub(super) fn redact_pill(&self) -> Option<String> {
        if matches!(self.redact.read, Read::Wanted | Read::Reading(..)) {
            return Some("reading text…".into());
        }

        self.redact.told.as_ref().map(|(text, _)| text.clone())
    }

    pub(super) fn redact_due(&self) -> Option<Duration> {
        self.redact.told.as_ref().map(|(_, at)| TOLD.saturating_sub(at.elapsed()))
    }

    pub(super) fn redact_tick(&mut self) {
        if self.redact.told.as_ref().is_some_and(|(_, at)| at.elapsed() >= TOLD) {
            self.redact.told = None;
        }
    }
}
