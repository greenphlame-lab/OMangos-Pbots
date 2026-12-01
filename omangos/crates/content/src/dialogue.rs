//! A reusable timed multi-step dialogue sequence — the Rust port of `ScriptDevAI`'s `DialogueHelper`.
//!
//! A boss or instance script holds a [`DialogueHelper`] over a `'static` array of [`DialogueStep`]s,
//! kicks it off with [`start`](DialogueHelper::start), and pumps [`update`](DialogueHelper::update)
//! from its own tick. Each call that fires a step returns it, so the caller performs the say (a
//! `broadcast_text` for a positive id, a `script_texts` line for a negative one) and any per-step
//! side-effect (a summon, an emote, a teleport) itself — keeping this helper a pure state machine
//! with no engine handle. Pair-driven multi-actor cinematics drive several speakers by switching on
//! the fired step's [`speaker`](DialogueStep::speaker).
//!
//! upstream: `DialogueHelper` (`StartNextDialogueText` / `DialogueUpdate` / `DoNextDialogueStep`) in
//! `src/game/AI/ScriptDevAI/include/sc_instance.{h,cpp}`.

/// One line of a [`DialogueHelper`] sequence. upstream: `DialogueEntry`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DialogueStep {
    /// What to say: a `broadcast_text` id when positive, a `script_texts` id when negative. A step
    /// may also be a pure marker the caller recognises to run a side-effect (a summon/emote) without
    /// any text. upstream: `DialogueEntry::textEntry`.
    pub text: i32,
    /// The entry of the creature that says it (0 for a marker with no speaker). upstream: `sayerEntry`.
    pub speaker: u32,
    /// Delay until the next step fires; 0 ends the sequence. upstream: `DialogueEntry::timer`.
    pub timer_ms: u32,
}

/// Walks a static dialogue array on a timer, one step at a time. upstream: `DialogueHelper`.
#[derive(Debug, Clone)]
pub struct DialogueHelper {
    /// The dialogue script. upstream: `m_dialogueArray`.
    steps: &'static [DialogueStep],
    /// Index of the step `do_step` fires next; `None` once idle/finished. upstream: `m_currentEntry`.
    cursor: Option<usize>,
    /// Time left until the next step (0 = stopped). upstream: `m_timer`.
    timer_ms: u32,
}

impl DialogueHelper {
    /// Binds a dialogue array, idle until [`start`](Self::start). upstream: the `DialogueHelper`
    /// constructor.
    #[must_use]
    pub fn new(steps: &'static [DialogueStep]) -> Self {
        DialogueHelper {
            steps,
            cursor: None,
            timer_ms: 0,
        }
    }

    /// Jumps to the step whose `text` matches `text` and fires it now, returning it (so the caller
    /// says it). A `text` not in the array is a no-op. upstream: `StartNextDialogueText`.
    pub fn start(&mut self, text: i32) -> Option<DialogueStep> {
        let idx = self.steps.iter().position(|step| step.text == text)?;
        self.cursor = Some(idx);
        self.do_step()
    }

    /// Advances the timer; when it elapses, fires and returns the next step. Returns `None` while a
    /// step's delay is still counting down or once the sequence has stopped. upstream:
    /// `DialogueUpdate`.
    pub fn update(&mut self, diff: u32) -> Option<DialogueStep> {
        if self.timer_ms == 0 {
            return None;
        }
        if self.timer_ms <= diff {
            self.do_step()
        } else {
            self.timer_ms -= diff;
            None
        }
    }

    /// Stops the sequence (a wipe/reset cutting a cinematic short). upstream: `DisableDialogue`.
    pub fn disable(&mut self) {
        self.timer_ms = 0;
        self.cursor = None;
    }

    /// Fires the current step: arms the timer to its delay, advances the cursor, and returns it (a
    /// `timer_ms` of 0 leaves the sequence stopped). upstream: `DoNextDialogueStep`.
    fn do_step(&mut self) -> Option<DialogueStep> {
        let idx = self.cursor?;
        let step = *self.steps.get(idx)?;
        self.timer_ms = step.timer_ms;
        self.cursor = Some(idx + 1);
        Some(step)
    }
}

#[cfg(test)]
mod tests {
    use super::{DialogueHelper, DialogueStep};

    const SCRIPT: [DialogueStep; 3] = [
        DialogueStep {
            text: 100,
            speaker: 1,
            timer_ms: 5_000,
        },
        DialogueStep {
            text: 200,
            speaker: 1,
            timer_ms: 3_000,
        },
        DialogueStep {
            text: 300,
            speaker: 2,
            timer_ms: 0,
        },
    ];

    #[test]
    fn start_fires_the_matching_step_immediately_then_the_timer_walks_the_rest() {
        // Arrange / Act: start at the first line.
        let mut dialogue = DialogueHelper::new(&SCRIPT);
        let first = dialogue.start(100);

        // Assert: the first line fires now and arms its 5 s delay.
        assert_eq!(first.map(|s| s.text), Some(100));

        // A tick short of the delay fires nothing.
        assert_eq!(dialogue.update(4_000), None);
        // Crossing it fires the second line (and arms its 3 s delay).
        assert_eq!(dialogue.update(1_000).map(|s| s.text), Some(200));
        // The third line fires after its delay; its 0 timer stops the sequence.
        assert_eq!(dialogue.update(3_000).map(|s| s.speaker), Some(2));
        assert_eq!(dialogue.update(10_000), None);
    }

    #[test]
    fn start_can_jump_into_the_middle_of_the_array() {
        let mut dialogue = DialogueHelper::new(&SCRIPT);
        assert_eq!(dialogue.start(200).map(|s| s.text), Some(200));
        assert_eq!(dialogue.update(3_000).map(|s| s.text), Some(300));
    }

    #[test]
    fn start_with_an_unknown_text_is_a_no_op() {
        let mut dialogue = DialogueHelper::new(&SCRIPT);
        assert_eq!(dialogue.start(999), None);
        assert_eq!(dialogue.update(60_000), None);
    }
}
