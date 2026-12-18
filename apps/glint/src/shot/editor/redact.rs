//! The redact tool: opaque masks over sensitive text. Choosing it has the host read the shot's
//! text (off the UI thread) and hands the editor what it found; each suggestion becomes a mask
//! that a click turns off and on again, in one undo step. Finishing while a read is out waits
//! for it, so what is shared is never missing masks it was about to get.

use std::time::{Duration, Instant};

use glint_core::geom::rect::Rect;
#[cfg(windows)]
use glint_core::text::sensitive::{Kind, Match, summary};

use super::marks::Mark;
#[cfg(windows)]
use super::native::{Painter, Surface as Dib};
use super::{Editor, Event, Output};

/// How long what the tool found stays in the pill.
const TOLD: Duration = Duration::from_millis(4500);

/// How long a read may take before it counts as lost.
#[cfg(windows)]
const READ_TIME: Duration = Duration::from_secs(30);

/// A suggestion covered this much by a mask already isn't suggested again.
#[cfg(windows)]
const COVERED: f32 = 0.5;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Read {
    #[default]
    Idle,
    /// The tool was just chosen: the host reads the shot.
    Wanted,
    /// Being read: the request's number, the client rect the pixels came from, and when it is
    /// given up on.
    #[cfg_attr(not(windows), allow(dead_code))]
    Reading { id: u64, rect: Rect, due: Instant },
}

#[derive(Default)]
pub(super) struct Redact {
    read: Read,
    #[cfg_attr(not(windows), allow(dead_code))]
    next: u64,
    told: Option<(String, Instant)>,
    /// What to finish with once the read is in.
    then: Option<Output>,
}

/// What the host reads text in: the shot's pixels as they are now, and where they sit.
#[cfg(windows)]
pub(crate) struct Reading {
    pub(crate) id: u64,
    pub(crate) pixels: Vec<u32>,
    pub(crate) rect: Rect,
}

#[cfg(windows)]
fn area(r: Rect) -> f32 {
    r.w as f32 * r.h as f32
}

impl Editor {
    /// The tool was chosen: read the shot again, unless a read of the same part is out already.
    pub(super) fn start_reading(&mut self) {
        self.redact.told = None;
        let part = self.output_rect().intersect(&self.sel).unwrap_or(self.sel);
        match self.redact.read {
            Read::Wanted => {}
            Read::Reading { rect, .. } if rect == part => {}
            _ => self.redact.read = Read::Wanted,
        }
    }

    fn reading_now(&self) -> bool {
        matches!(self.redact.read, Read::Wanted | Read::Reading { .. })
    }

    /// The tool is waiting for the host to take the shot.
    #[cfg(windows)]
    pub(crate) fn wants_redact_read(&self) -> bool {
        self.redact.read == Read::Wanted
    }

    /// Whether the tool just asked for the shot's text; the host then reads `Reading::pixels` and
    /// answers with [`Editor::set_redaction`].
    #[cfg(windows)]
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
                self.redact.read = Read::Reading { id, rect, due: Instant::now() + READ_TIME };
                Some(Reading { id, pixels, rect })
            }
            _ => {
                self.fail("nothing to read here");
                None
            }
        }
    }

    /// The host can't read text: the tool still masks by hand.
    pub(crate) fn decline_redaction(&mut self, reason: &str) {
        if self.redact.read == Read::Wanted {
            self.fail(reason);
        }
    }

    /// No read came of it: say why, and a finish waiting for it doesn't happen.
    fn fail(&mut self, reason: &str) {
        self.redact.read = Read::Idle;
        let held = self.redact.then.take().is_some();
        let next = if held { "not finished, drag to hide something" } else { "drag to hide something" };
        self.tell(&format!("{reason} · {next}"));
    }

    /// What reading `id` found, in the shot's pixels (`Err`: why it couldn't read).
    #[cfg(windows)]
    pub(crate) fn set_redaction(&mut self, id: u64, found: Result<Vec<Match>, String>) -> Event {
        let Read::Reading { id: current, rect: from, .. } = self.redact.read else { return Event::None };
        if current != id {
            return Event::None;
        }
        let found = match found {
            Ok(found) => found,
            Err(reason) => {
                self.fail(&reason);
                return Event::Repaint;
            }
        };
        self.redact.read = Read::Idle;
        let fresh: Vec<(Kind, Rect)> = found
            .iter()
            .filter_map(|m| Some((m.kind, m.rect.offset(from.x, from.y).intersect(&from)?)))
            .filter(|(_, r)| !self.masked(*r))
            .collect();
        if fresh.is_empty() {
            let none = if found.is_empty() { "nothing sensitive found" } else { "nothing new to hide" };
            self.tell(&format!("{none} · drag to hide something"));
        } else {
            self.remember();
            let kinds: Vec<_> = fresh.iter().map(|(k, _)| *k).collect();
            self.marks.extend(fresh.into_iter().map(|(kind, rect)| Mark::Mask { rect, kind: Some(kind), off: false }));
            self.picked = None;
            self.touch();
            self.tell(&format!("hid {} · click one to keep it", summary(&kinds)));
        }

        self.redact.then.take().map_or(Event::Repaint, Event::Finish)
    }

    /// Finishes with `output`, once what the tool is reading has been masked.
    pub(super) fn finish_with(&mut self, output: Output) -> Event {
        if self.reading_now() {
            self.redact.then = Some(output);
            return Event::Repaint;
        }

        Event::Finish(output)
    }

    #[cfg(windows)]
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
        if self.reading_now() {
            return Some("reading text…".into());
        }

        self.redact.told.as_ref().map(|(text, _)| text.clone())
    }

    pub(super) fn redact_due(&self) -> Option<Duration> {
        let told = self.redact.told.as_ref().map(|(_, at)| TOLD.saturating_sub(at.elapsed()));
        let lost = match self.redact.read {
            Read::Reading { due, .. } => Some(due.saturating_duration_since(Instant::now())),
            _ => None,
        };

        told.into_iter().chain(lost).min()
    }

    #[cfg(all(test, windows))]
    pub(super) fn give_up_waiting(&mut self) {
        if let Read::Reading { id, rect, .. } = self.redact.read {
            self.redact.read = Read::Reading { id, rect, due: Instant::now() - Duration::from_secs(1) };
        }
    }

    pub(super) fn redact_tick(&mut self) {
        if let Read::Reading { due, .. } = self.redact.read
            && Instant::now() >= due
        {
            self.fail("couldn't read the text");
        }
        if self.redact.told.as_ref().is_some_and(|(_, at)| at.elapsed() >= TOLD) {
            self.redact.told = None;
        }
    }
}
