use std::{
    ffi::{CStr, c_char, c_void},
    os::fd::IntoRawFd,
    pin::Pin,
    ptr::NonNull,
    time::{Duration, Instant},
};

use ashpd::desktop::{
    PersistMode, ResponseError, Session,
    screencast::{CursorMode, Screencast, SourceType},
};
use futures_lite::{
    Stream, StreamExt,
    future::{block_on, poll_once},
};

use super::Frame;

struct Grant(Session<'static, Screencast<'static>>);

impl Drop for Grant {
    fn drop(&mut self) {
        let start = Instant::now();
        let _ = wait(self.0.close(), &|| {
            start.elapsed() >= Duration::from_secs(1)
        });
    }
}

// ashpd waits for the response inside Start, including time spent in the chooser.
fn wait<T>(operation: impl Future<Output = T>, cancelled: &impl Fn() -> bool) -> Option<T> {
    let mut operation = std::pin::pin!(operation);
    while !cancelled() {
        if let Some(result) = block_on(poll_once(operation.as_mut())) {
            return Some(result);
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    None
}

fn selected(streams: &[(u32, Option<SourceType>)], requested: u32) -> Result<(u32, bool), String> {
    let &[(node, Some(kind @ (SourceType::Window | SourceType::Monitor)))] = streams else {
        return Err("expected one identified window or monitor from the portal".into());
    };
    if node == 0 || node == u32::MAX || requested & kind as u32 == 0 {
        return Err("invalid screencast source".into());
    }
    Ok((node, kind == SourceType::Monitor))
}

pub(super) fn open(cursor: bool, cancelled: impl Fn() -> bool) -> Result<Option<Source>, String> {
    let operation = async {
        let portal = Screencast::new().await?;
        let types =
            portal.available_source_types().await? & (SourceType::Monitor | SourceType::Window);
        let mode = if cursor {
            CursorMode::Embedded
        } else {
            CursorMode::Hidden
        };
        if types.is_empty() || !portal.available_cursor_modes().await?.contains(mode) {
            return Ok(Err(
                "screencast portal does not support the requested source or cursor mode".into(),
            ));
        }
        let grant = Grant(portal.create_session().await?);
        // A single Closed permanently ends the grant, including subsequent refreshes.
        let mut closed = Box::pin(grant.0.receive_closed().await?.take(1));
        let choose = async {
            portal
                .select_sources(&grant.0, mode, types, false, None, PersistMode::DoNot)
                .await?
                .response()?;
            let response = portal.start(&grant.0, None).await?.response()?;
            let streams: Vec<_> = response
                .streams()
                .iter()
                .map(|s| (s.pipe_wire_node_id(), s.source_type()))
                .collect();
            let (node, monitor) = match selected(&streams, types.bits()) {
                Ok(selection) => selection,
                Err(error) => return Ok::<_, ashpd::Error>(Err(error)),
            };
            let fd = portal.open_pipe_wire_remote(&grant.0).await?;
            Ok(Ok((fd, node, monitor)))
        };
        let result = futures_lite::future::or(choose, async {
            closed.next().await;
            Ok(Err("screencast session closed during selection".into()))
        })
        .await?;
        Ok::<_, ashpd::Error>(result.and_then(|(fd, node, monitor)| {
            let clock = VideoClock::now()?;
            // The helper consumes the portal socket even on failure. Never connect to a default remote.
            let handle = NonNull::new(unsafe { glint_pw_open(fd.into_raw_fd(), node) })
                .ok_or("cannot connect to the portal's pipewire remote")?;
            Ok(Source {
                handle,
                clock,
                monitor,
                closed,
                _grant: grant,
            })
        }))
    };
    match wait(operation, &cancelled) {
        None
        | Some(Err(
            ashpd::Error::Response(ResponseError::Cancelled)
            | ashpd::Error::Portal(ashpd::PortalError::Cancelled(_)),
        )) => Ok(None),
        Some(Err(e)) => Err(format!("screencast portal failed: {e}")),
        Some(Ok(result)) => result.map(Some),
    }
}

pub(super) struct Source {
    pub monitor: bool,
    handle: NonNull<c_void>,
    clock: VideoClock,
    closed: Pin<Box<dyn Stream<Item = ()>>>,
    _grant: Grant,
}

#[repr(C)]
#[derive(Default)]
struct Plane {
    data: *const u8,
    capacity: u32,
    offset: u32,
    size: u32,
    stride: i32,
    width: u32,
    height: u32,
    fps: u32,
    rgb: bool,
    pts: i64,
}

#[derive(PartialEq, Eq)]
enum TimestampKind {
    Unknown,
    Relative,
    Absolute,
}

struct VideoClock {
    at: Instant,
    pts: i64,
    cutoff: Instant,
    kind: TimestampKind,
}

impl VideoClock {
    fn now() -> Result<Self, String> {
        // Sample Instant first so mapping a capture can never move it later.
        let at = Instant::now();
        let mut ts = libc::timespec {
            tv_sec: 0,
            tv_nsec: 0,
        };
        if unsafe { libc::clock_gettime(libc::CLOCK_MONOTONIC, &mut ts) } != 0 {
            return Err("cannot read monotonic video clock".into());
        }
        let pts = i64::try_from(i128::from(ts.tv_sec) * 1_000_000_000 + i128::from(ts.tv_nsec))
            .map_err(|_| "monotonic video clock out of range")?;
        Ok(Self {
            at,
            pts,
            cutoff: at,
            kind: TimestampKind::Unknown,
        })
    }

    fn advance(&mut self, pts: i64) -> Option<Instant> {
        // SPA permits missing and stream-relative PTS. For those sources the
        // native stream barrier establishes freshness, not the timestamp.
        let now = Instant::now();
        if self.kind == TimestampKind::Relative || pts < self.pts {
            if self.kind == TimestampKind::Absolute {
                return None;
            }
            // Relative PTS can eventually exceed uptime at open. Missing or
            // zero PTS alone must not rule out a later absolute timestamp.
            if pts > 0 {
                self.kind = TimestampKind::Relative;
            }
            self.cutoff = now;
            return Some(now);
        }
        let at = self
            .at
            .checked_add(Duration::from_nanos((pts - self.pts) as u64))?;
        if at > now {
            return None;
        }
        // A timestamp within this session identifies the clock even if the
        // first such frame arrives late, after a refresh.
        self.kind = TimestampKind::Absolute;
        if at <= self.cutoff {
            return None;
        }
        self.cutoff = at;
        Some(at)
    }
}

unsafe extern "C" {
    fn glint_pw_open(fd: i32, node: u32) -> *mut c_void;
    fn glint_pw_refresh(handle: *mut c_void) -> *const c_char;
    fn glint_pw_poll(handle: *mut c_void, ms: i32, out: *mut Plane) -> *const c_char;
    fn glint_pw_release(handle: *mut c_void);
    fn glint_pw_close(handle: *mut c_void);
}

fn check(error: *const c_char) -> Result<(), String> {
    if error.is_null() {
        Ok(())
    } else {
        // All native errors are static C strings.
        Err(unsafe { CStr::from_ptr(error) }
            .to_string_lossy()
            .into_owned())
    }
}

impl Source {
    pub(super) fn connected(&mut self) -> Result<(), String> {
        if block_on(poll_once(self.closed.next())).is_some() {
            Err("screencast session closed".into())
        } else {
            Ok(())
        }
    }

    pub(super) fn refresh(&mut self) -> Result<(), String> {
        self.connected()?;
        self.clock.cutoff = Instant::now();
        check(unsafe { glint_pw_refresh(self.handle.as_ptr()) })
    }

    pub(super) fn next(&mut self, timeout: Duration) -> Result<Option<Frame>, String> {
        let start = Instant::now();
        loop {
            self.connected()?;
            let ms = timeout.saturating_sub(start.elapsed()).as_millis().min(50) as i32;
            let mut plane = Plane::default();
            let handle = self.handle.as_ptr();
            check(unsafe { glint_pw_poll(handle, ms, &mut plane) })?;
            if !plane.data.is_null() {
                // No loop dispatch while the buffer is checked out. Copy before requeueing.
                let frame = self
                    .clock
                    .advance(plane.pts)
                    .map(|at| unsafe { plane.copy(at) });
                unsafe { glint_pw_release(handle) };
                self.connected()?;
                if let Some(frame) = frame {
                    return frame.map(Some);
                }
            }
            if start.elapsed() >= timeout {
                return Ok(None);
            }
        }
    }
}

impl Drop for Source {
    fn drop(&mut self) {
        unsafe { glint_pw_close(self.handle.as_ptr()) };
    }
}

impl Plane {
    // `data` must point at a live mapping of `capacity` bytes.
    unsafe fn copy(&self, at: Instant) -> Result<Frame, String> {
        let (width, height) = (self.width, self.height);
        let row = u64::from(width) * 4;
        if width == 0
            || height == 0
            || width > 32768
            || height > 32768
            || u64::from(width) * u64::from(height) > 40_000_000
            || i64::from(self.stride) < row as i64
            || self
                .offset
                .checked_add(self.size)
                .is_none_or(|end| end > self.capacity)
            || u64::from(height - 1) * self.stride as u64 + row > u64::from(self.size)
            || self.capacity as usize > isize::MAX as usize
        {
            return Err("invalid pipewire video buffer layout".into());
        }
        let mut bgra = Vec::with_capacity(row as usize * height as usize);
        for y in 0..height as usize {
            let offset = self.offset as usize + y * self.stride as usize;
            bgra.extend_from_slice(unsafe {
                std::slice::from_raw_parts(self.data.add(offset), row as usize)
            });
        }
        for pixel in bgra.chunks_exact_mut(4) {
            if self.rgb {
                pixel.swap(0, 2);
            }
            pixel[3] = 255;
        }
        Ok(Frame {
            width,
            height,
            bgra,
            fps: self.fps,
            at,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn absent_and_relative_timestamps_use_monotonic_delivery_after_refresh() {
        for pts in [i64::MIN, 0, 33_333_333] {
            let mut clock = VideoClock::now().unwrap();
            assert!(clock.advance(pts).is_some());
            let resume = Instant::now();
            clock.cutoff = resume;
            let first = clock.advance(pts).unwrap();
            assert!(first >= resume);
            assert!(clock.advance(pts).unwrap() >= first);
        }
    }

    #[test]
    fn relative_pts_stays_relative_past_the_uptime_at_open() {
        const HOUR_NS: i64 = 3_600_000_000_000;
        let mut clock = VideoClock::now().unwrap();
        clock.pts = HOUR_NS;
        let start = clock.at;
        assert!(clock.advance(33_333_333).is_some());
        for pts in [HOUR_NS, HOUR_NS + 33_333_333, 2 * HOUR_NS] {
            clock.at = start - Duration::from_nanos(pts as u64);
            let delivery = Instant::now();
            assert!(clock.advance(pts).unwrap() >= delivery);
        }
    }

    #[test]
    fn missing_initial_pts_does_not_hide_a_paused_absolute_frame() {
        let mut clock = VideoClock::now().unwrap();
        assert!(clock.advance(i64::MIN).is_some());
        assert!(clock.advance(0).is_some());
        let paused = VideoClock::now().unwrap().pts;
        clock.cutoff = Instant::now();
        assert_eq!(clock.advance(paused), None);
        assert_eq!(clock.advance(0), None);
    }

    #[test]
    fn delayed_paused_pixels_are_rejected_even_after_fresh_video() {
        let resume = Instant::now() - Duration::from_secs(2);
        let mut clock = VideoClock {
            at: resume,
            pts: 5_000_000_000,
            cutoff: resume,
            kind: TimestampKind::Absolute,
        };
        for pts in [i64::MIN, 0, 4_999_999_900, i64::MAX] {
            assert_eq!(clock.advance(pts), None);
        }
        assert_eq!(
            clock.advance(5_020_000_000),
            Some(resume + Duration::from_millis(20))
        );
        for pts in [4_999_999_900, 5_010_000_000, 5_020_000_000] {
            assert_eq!(clock.advance(pts), None);
        }
        assert_eq!(
            clock.advance(5_040_000_000),
            Some(resume + Duration::from_millis(40))
        );
    }

    #[test]
    fn copies_only_visible_rows_and_owns_the_pixels() {
        let mut bytes = [99, 1, 2, 3, 0, 98, 97, 96, 95, 4, 5, 6, 0];
        let mut plane = Plane {
            data: bytes.as_ptr(),
            capacity: 13,
            offset: 1,
            size: 12,
            stride: 8,
            width: 1,
            height: 2,
            fps: 60,
            rgb: true,
            pts: 0,
        };
        let at = Instant::now() - Duration::from_secs(1);
        let frame = unsafe { plane.copy(at) }.unwrap();
        assert_eq!(frame.at, at);
        plane.rgb = false;
        let blue = unsafe { plane.copy(at) }.unwrap();
        bytes.fill(0);
        assert_eq!(frame.bgra, [3, 2, 1, 255, 6, 5, 4, 255]);
        assert_eq!(blue.bgra, [1, 2, 3, 255, 4, 5, 6, 255]);
        assert_eq!(frame.fps, 60);
    }

    #[test]
    fn rejects_truncated_wrapped_and_inverted_rows() {
        let bytes = [0; 16];
        for (offset, size, stride) in [
            (0, 15, 8),
            (1, 16, 8),
            (u32::MAX, 16, 8),
            (0, 16, 7),
            (0, 16, -8),
        ] {
            let plane = Plane {
                data: bytes.as_ptr(),
                capacity: 16,
                offset,
                size,
                stride,
                width: 2,
                height: 2,
                ..Plane::default()
            };
            assert!(unsafe { plane.copy(Instant::now()) }.is_err());
        }
    }

    #[test]
    fn private_remote_distinguishes_idle_from_disconnect() {
        let (client, peer) = std::os::unix::net::UnixStream::pair().unwrap();
        let handle = unsafe { glint_pw_open(client.into_raw_fd(), 42) };
        assert!(!handle.is_null());
        let mut plane = Plane::default();
        check(unsafe { glint_pw_poll(handle, 1, &mut plane) }).unwrap();
        assert!(plane.data.is_null());
        drop(peer);
        let disconnected =
            (0..20).any(|_| !unsafe { glint_pw_poll(handle, 10, &mut plane) }.is_null());
        unsafe { glint_pw_close(handle) };
        assert!(disconnected);
    }

    #[test]
    fn cancellation_before_consent_needs_no_bus() {
        assert!(open(false, || true).unwrap().is_none());
    }

    #[test]
    fn accepts_only_a_single_authorized_node_of_a_requested_type() {
        let both = SourceType::Monitor | SourceType::Window;
        let monitor = (42, Some(SourceType::Monitor));
        let window = (21, Some(SourceType::Window));
        assert_eq!(selected(&[monitor], both.bits()).unwrap(), (42, true));
        assert_eq!(selected(&[window], both.bits()).unwrap(), (21, false));
        assert!(selected(&[monitor], SourceType::Window as u32).is_err());
        assert!(selected(&[monitor, window], both.bits()).is_err());
        assert!(selected(&[], both.bits()).is_err());
        assert!(selected(&[(u32::MAX, window.1)], both.bits()).is_err());
        assert!(selected(&[(42, None)], both.bits()).is_err());
        assert!(selected(&[(42, Some(SourceType::Virtual))], both.bits()).is_err());
    }
}
