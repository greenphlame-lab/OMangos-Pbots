//! A bounded, in-memory history of one bot's brain frames, with a pause/scrub cursor.
//!
//! The UI feeds every accepted [`BotBrainSnapshot`] in through [`Timeline::push`] alongside a
//! monotonic timestamp (a `Duration` since app start — injected rather than read here so the buffer
//! logic stays deterministic and testable). The timeline is *live* by default: [`Timeline::current`]
//! returns the latest frame and the view follows it. Pausing freezes the view at a chosen frame so a
//! developer can step back a few seconds and read behaviour that streamed by too fast — frames keep
//! arriving and buffering in the background, so resuming jumps back to the newest one.
//!
//! The history is per-bot: the owner calls [`Timeline::clear`] on every bot switch so a new bot
//! starts a fresh timeline.

use std::collections::VecDeque;
use std::time::Duration;

use admin_proto::v1::BotBrainSnapshot;

/// Max frames retained. Bounds memory regardless of how long the window stays open; at the server's
/// ~2 frames/second this is several minutes of scrub-back, far more than the "couple of seconds"
/// the feature is for. Older frames fall off the front.
const CAPACITY: usize = 512;

/// One retained frame: the snapshot plus its offset from the first frame of this timeline (used only
/// for the scrub labels).
struct Frame {
    snapshot: BotBrainSnapshot,
    offset: Duration,
}

/// A bounded ring of a single bot's brain frames with a pause/scrub cursor.
#[derive(Default)]
pub struct Timeline {
    frames: VecDeque<Frame>,
    /// The timestamp of the first retained frame; offsets are measured from it.
    base: Option<Duration>,
    /// `None` while live (the view follows the latest frame); `Some(i)` while paused at frame `i`.
    cursor: Option<usize>,
}

impl Timeline {
    /// Appends a frame captured at monotonic time `now`. Pruning the front keeps a paused cursor
    /// pointing at the same logical frame (it shifts down with the buffer, clamped at 0).
    pub fn push(&mut self, snapshot: BotBrainSnapshot, now: Duration) {
        let base = *self.base.get_or_insert(now);
        let offset = now.saturating_sub(base);
        self.frames.push_back(Frame { snapshot, offset });
        while self.frames.len() > CAPACITY {
            self.frames.pop_front();
            if let Some(cursor) = self.cursor.as_mut() {
                *cursor = cursor.saturating_sub(1);
            }
        }
    }

    /// Discards all history and returns to the live state. Called on every bot switch.
    pub fn clear(&mut self) {
        self.frames.clear();
        self.base = None;
        self.cursor = None;
    }

    /// Number of retained frames.
    pub fn len(&self) -> usize {
        self.frames.len()
    }

    /// Whether any frame has been recorded yet.
    pub fn is_empty(&self) -> bool {
        self.frames.is_empty()
    }

    /// Whether the view is paused (frozen at the cursor) rather than following the latest frame.
    pub fn paused(&self) -> bool {
        self.cursor.is_some()
    }

    /// The index of the frame currently shown — the cursor when paused, else the latest frame.
    pub fn view_index(&self) -> usize {
        self.cursor.unwrap_or(self.frames.len().saturating_sub(1))
    }

    /// The frame currently shown (latest when live, the cursor frame when paused).
    pub fn current(&self) -> Option<&BotBrainSnapshot> {
        self.frames.get(self.view_index()).map(|f| &f.snapshot)
    }

    /// The snapshot at retained index `i`, or `None` when out of range. Indices are stable only
    /// between pushes (the front prunes), which is all the event/derive walk and the change
    /// highlighter need.
    pub fn snapshot_at(&self, i: usize) -> Option<&BotBrainSnapshot> {
        self.frames.get(i).map(|f| &f.snapshot)
    }

    /// The frame immediately before the one currently shown (`view_index - 1`), or `None` at the
    /// very first frame. Used to diff the viewed frame against its predecessor (e.g. blackboard
    /// change highlighting).
    pub fn previous(&self) -> Option<&BotBrainSnapshot> {
        self.view_index()
            .checked_sub(1)
            .and_then(|i| self.snapshot_at(i))
    }

    /// How far behind the newest frame the viewed frame is — `0` when live or viewing the latest.
    pub fn behind_latest(&self) -> Duration {
        match (self.frames.get(self.view_index()), self.frames.back()) {
            (Some(viewed), Some(latest)) => latest.offset.saturating_sub(viewed.offset),
            _ => Duration::ZERO,
        }
    }

    /// Pauses at the latest frame (a no-op if already paused).
    pub fn pause(&mut self) {
        if self.cursor.is_none() {
            self.cursor = Some(self.frames.len().saturating_sub(1));
        }
    }

    /// Resumes following the latest frame.
    pub fn resume(&mut self) {
        self.cursor = None;
    }

    /// Toggles between paused and live.
    pub fn toggle_pause(&mut self) {
        if self.paused() {
            self.resume();
        } else {
            self.pause();
        }
    }

    /// Jumps the (paused) view to `index`, clamped into range. Implies a pause.
    pub fn seek(&mut self, index: usize) {
        if self.frames.is_empty() {
            return;
        }
        self.cursor = Some(index.min(self.frames.len() - 1));
    }

    /// Steps the (paused) view by `delta` frames (negative = back), clamped into range. Implies a
    /// pause.
    pub fn step(&mut self, delta: i64) {
        if self.frames.is_empty() {
            return;
        }
        let last = self.frames.len() - 1;
        let current = self.view_index();
        let target = if delta >= 0 {
            current
                .saturating_add(usize::try_from(delta).unwrap_or(usize::MAX))
                .min(last)
        } else {
            current.saturating_sub(usize::try_from(delta.unsigned_abs()).unwrap_or(usize::MAX))
        };
        self.cursor = Some(target);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A snapshot tagged only by its handle, enough to assert which frame the cursor resolves to.
    fn frame(tag: u64) -> BotBrainSnapshot {
        BotBrainSnapshot {
            handle: tag,
            ..Default::default()
        }
    }

    fn ms(n: u64) -> Duration {
        Duration::from_millis(n)
    }

    #[test]
    fn live_view_follows_the_latest_frame() {
        let mut tl = Timeline::default();
        assert!(tl.current().is_none());
        tl.push(frame(1), ms(0));
        tl.push(frame(2), ms(500));
        assert!(!tl.paused());
        assert_eq!(tl.current().map(|s| s.handle), Some(2));
        assert_eq!(tl.behind_latest(), Duration::ZERO);
    }

    #[test]
    fn pause_freezes_the_view_while_frames_keep_arriving() {
        let mut tl = Timeline::default();
        tl.push(frame(1), ms(0));
        tl.push(frame(2), ms(500));
        tl.pause();
        tl.step(-1); // view the first frame
        assert_eq!(tl.current().map(|s| s.handle), Some(1));
        // New frames buffer in the background but the frozen view does not move.
        tl.push(frame(3), ms(1000));
        assert_eq!(tl.current().map(|s| s.handle), Some(1));
        assert_eq!(tl.behind_latest(), ms(1000));
        // Resuming snaps back to the newest frame.
        tl.resume();
        assert_eq!(tl.current().map(|s| s.handle), Some(3));
    }

    #[test]
    fn seek_and_step_clamp_into_range() {
        let mut tl = Timeline::default();
        for i in 0..5 {
            tl.push(frame(i), ms(i * 100));
        }
        tl.seek(99);
        assert_eq!(tl.view_index(), 4);
        tl.step(-10);
        assert_eq!(tl.view_index(), 0);
        assert_eq!(tl.current().map(|s| s.handle), Some(0));
        tl.step(2);
        assert_eq!(tl.current().map(|s| s.handle), Some(2));
    }

    #[test]
    fn pruning_keeps_the_cursor_on_its_frame() {
        let mut tl = Timeline::default();
        for i in 0..CAPACITY as u64 {
            tl.push(frame(i), ms(i));
        }
        tl.seek(10); // pinned to handle 10
        assert_eq!(tl.current().map(|s| s.handle), Some(10));
        // Overflow by one: the front frame drops and the cursor shifts down to stay on handle 10.
        tl.push(frame(9999), ms(CAPACITY as u64));
        assert_eq!(tl.len(), CAPACITY);
        assert_eq!(tl.view_index(), 9);
        assert_eq!(tl.current().map(|s| s.handle), Some(10));
    }

    #[test]
    fn snapshot_at_and_previous_track_the_view() {
        let mut tl = Timeline::default();
        assert!(tl.snapshot_at(0).is_none());
        assert!(tl.previous().is_none());
        for i in 0..4 {
            tl.push(frame(i), ms(i * 100));
        }
        // Indexed access is absolute.
        assert_eq!(tl.snapshot_at(2).map(|s| s.handle), Some(2));
        assert!(tl.snapshot_at(4).is_none());
        // Live view: previous is the frame before the latest.
        assert_eq!(tl.previous().map(|s| s.handle), Some(2));
        // Paused at the first frame: no predecessor.
        tl.seek(0);
        assert!(tl.previous().is_none());
        tl.seek(2);
        assert_eq!(tl.previous().map(|s| s.handle), Some(1));
    }

    #[test]
    fn clear_resets_to_live_for_a_new_bot() {
        let mut tl = Timeline::default();
        tl.push(frame(1), ms(0));
        tl.pause();
        tl.clear();
        assert!(tl.is_empty());
        assert!(!tl.paused());
        assert!(tl.current().is_none());
    }
}
