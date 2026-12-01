//! The immediate-mode UI. [`BotInspectorApp`] owns all state; `logic` drains controller events into
//! that state and `ui` renders it. No `.await`, no blocking, no gRPC here — the UI only reads state
//! and pushes [`Command`]s to the controller task.

use std::time::Instant;

use admin_proto::v1::{BotBrainSnapshot, BotSection, BotSummary};
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender};

use crate::breakpoints::Breakpoints;
use crate::decisions::{self, TraceFilter};
use crate::events::{self, TimelineEvent};
use crate::timeline::Timeline;
use crate::worker::{Command, Event};

/// The detail mask the core view always needs: the macro-FSM step, and vitals. Heavier sections are
/// added on demand by the toggles.
const CORE_SECTIONS: u32 = BotSection::Fsm as u32 | BotSection::Vitals as u32;

/// The opt-in heavier sections, requested on demand via checkboxes.
struct Toggles {
    blackboard: bool,
    bt_trace: bool,
    threat: bool,
}

impl Default for Toggles {
    fn default() -> Self {
        // BT trace is on from the start: the behaviour tree changes faster than a developer can
        // reach for a checkbox, so we stream it by default (and the timeline lets them pause on it).
        Self {
            blackboard: false,
            bt_trace: true,
            threat: false,
        }
    }
}

impl Toggles {
    /// Folds the enabled toggles into their `BotSection` bits.
    fn mask(&self) -> u32 {
        let mut mask = 0;
        if self.blackboard {
            mask |= BotSection::Blackboard as u32;
        }
        if self.bt_trace {
            mask |= BotSection::BtTrace as u32;
        }
        if self.threat {
            mask |= BotSection::Threat as u32;
        }
        mask
    }
}

/// The live bot-brain inspector window.
pub struct BotInspectorApp {
    /// The endpoint label, shown read-only in the status bar.
    endpoint: String,
    /// UI -> controller commands.
    commands: UnboundedSender<Command>,
    /// Controller -> UI events.
    events: UnboundedReceiver<Event>,

    /// The current bot directory.
    bots: Vec<BotSummary>,
    /// Case-insensitive substring filter over the bot list (the search field).
    filter: String,
    /// The bot whose brain we are subscribed to (its raw guid handle).
    selected: Option<u64>,
    /// The recorded brain history for the selected bot, with the pause/scrub cursor. Reset on every
    /// bot switch.
    timeline: Timeline,
    /// Whether a subscription is currently live.
    watching: bool,

    /// Per-section toggles for the heavier (opt-in) sections.
    toggles: Toggles,
    /// Which nodes the decision-trace tree shows.
    trace_filter: TraceFilter,

    /// The conditional auto-pause ("break when…") conditions.
    breakpoints: Breakpoints,
    /// The reason the last breakpoint fired, shown as a dismissable banner until cleared.
    break_reason: Option<String>,

    /// The latest status/error line.
    status: String,
    /// Set when the server answered "built without bot-debug": its explanation, shown in place of
    /// the bot list (there are no bot brains to inspect on such a server).
    bot_debug_unavailable: Option<String>,

    /// Monotonic base for stamping incoming frames into the timeline.
    start: Instant,
}

impl BotInspectorApp {
    /// Builds the app, wiring it to an already-spawned controller task.
    pub fn new(
        endpoint: String,
        commands: UnboundedSender<Command>,
        events: UnboundedReceiver<Event>,
    ) -> Self {
        Self {
            endpoint,
            commands,
            events,
            bots: Vec::new(),
            filter: String::new(),
            selected: None,
            timeline: Timeline::default(),
            watching: false,
            toggles: Toggles::default(),
            trace_filter: TraceFilter::default(),
            breakpoints: Breakpoints::default(),
            break_reason: None,
            status: "connecting…".to_owned(),
            bot_debug_unavailable: None,
            start: Instant::now(),
        }
    }

    /// The section mask for the current toggles (the core tier plus any enabled heavier sections).
    fn sections(&self) -> u32 {
        CORE_SECTIONS | self.toggles.mask()
    }

    /// Selects a bot and opens a fresh subscription at the current detail mask.
    fn select(&mut self, guid: u64) {
        if self.selected == Some(guid) {
            return;
        }
        self.selected = Some(guid);
        // A new bot starts a fresh timeline — the previous bot's history (and any pending break
        // banner from it) is thrown away.
        self.timeline.clear();
        self.break_reason = None;
        self.subscribe();
    }

    /// (Re)opens the subscription for the selected bot — used on selection and when a toggle changes
    /// the detail mask.
    fn subscribe(&mut self) {
        if let Some(guid) = self.selected {
            let sections = self.sections();
            if self
                .commands
                .send(Command::Watch { guid, sections })
                .is_ok()
            {
                self.watching = true;
            }
        }
    }

    /// Applies one controller event to the model.
    fn apply(&mut self, event: Event) {
        match event {
            Event::Bots(bots) => {
                self.bot_debug_unavailable = None;
                self.bots = bots;
            }
            Event::Frame(frame) => {
                // Guard against stale frames from a just-aborted stream: only accept the selected
                // bot's snapshots. Stamp each with a monotonic time so the timeline can label the
                // scrub position.
                if self.selected == Some(frame.handle) {
                    // Only a LIVE view auto-pauses: a developer who already paused to read a frame
                    // should not be yanked off it by a later break condition.
                    let was_live = !self.timeline.paused();
                    self.timeline.push(*frame, self.start.elapsed());
                    if was_live && self.breakpoints.any_enabled() {
                        // Evaluate the newest pair (second-newest → newest); a match freezes the
                        // view on the newest frame so the event is read where it happened.
                        let reason = {
                            let len = self.timeline.len();
                            match len
                                .checked_sub(2)
                                .zip(len.checked_sub(1))
                                .and_then(|(a, b)| {
                                    self.timeline
                                        .snapshot_at(a)
                                        .zip(self.timeline.snapshot_at(b))
                                }) {
                                Some((prev, cur)) => self.breakpoints.evaluate(prev, cur),
                                None => None,
                            }
                        };
                        if let Some(reason) = reason {
                            let newest = self.timeline.len().saturating_sub(1);
                            self.timeline.seek(newest);
                            self.status = format!("⏸ broke on: {reason}");
                            self.break_reason = Some(reason);
                        }
                    }
                }
            }
            Event::WatchEnded { guid } => {
                if self.selected == Some(guid) {
                    self.watching = false;
                }
            }
            Event::Status(line) => self.status = line,
            Event::BotDebugUnavailable(message) => {
                "server built without bot-debug — bot brains unavailable"
                    .clone_into(&mut self.status);
                self.watching = false;
                self.bots.clear();
                self.bot_debug_unavailable = Some(message);
            }
        }
    }
}

impl eframe::App for BotInspectorApp {
    fn logic(&mut self, _ctx: &egui::Context, _frame: &mut eframe::Frame) {
        // Drain everything the controller produced since the last frame, off the painting path.
        while let Ok(event) = self.events.try_recv() {
            self.apply(event);
        }
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        // Scrubber keyboard shortcuts — only when no text field (the search box) is capturing keys.
        if !ui.ctx().egui_wants_keyboard_input() && !self.timeline.is_empty() {
            ui.input(|input| {
                if input.key_pressed(egui::Key::Space) {
                    self.timeline.toggle_pause();
                }
                if input.key_pressed(egui::Key::ArrowLeft) {
                    self.timeline.step(-1);
                }
                if input.key_pressed(egui::Key::ArrowRight) {
                    self.timeline.step(1);
                }
            });
        }

        egui::Panel::top("toolbar").show(ui, |ui| {
            ui.horizontal(|ui| {
                if ui.button("Refresh bots").clicked() {
                    let _ = self.commands.send(Command::RefreshBots);
                }
                ui.separator();
                ui.label(if self.watching { "watching" } else { "idle" });
                if self.watching && ui.button("Stop").clicked() {
                    let _ = self.commands.send(Command::StopWatch);
                    self.watching = false;
                }
            });
        });

        egui::Panel::bottom("status").show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.monospace(&self.endpoint);
                ui.separator();
                ui.label(&self.status);
            });
        });

        egui::Panel::left("bots")
            .resizable(false)
            .exact_size(240.0)
            .show(ui, |ui| {
                ui.heading("Bots");
                ui.separator();
                self.bot_list(ui);
            });

        egui::CentralPanel::default().show(ui, |ui| {
            self.brain_view(ui);
        });
    }
}

impl BotInspectorApp {
    /// The selectable directory of bots, with a name filter.
    fn bot_list(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            ui.label("🔍");
            ui.add(
                egui::TextEdit::singleline(&mut self.filter)
                    .hint_text("filter by name")
                    .desired_width(f32::INFINITY),
            );
            if !self.filter.is_empty() && ui.small_button("✕").clicked() {
                self.filter.clear();
            }
        });
        ui.separator();

        if let Some(message) = &self.bot_debug_unavailable {
            ui.colored_label(ui.visuals().warn_fg_color, "Bot brains are not available");
            ui.label(message);
            return;
        }
        if self.bots.is_empty() {
            ui.weak("(no bots — Refresh bots, or start the server with bots enabled)");
            return;
        }

        let needle = self.filter.to_ascii_lowercase();
        let mut pick: Option<u64> = None;
        let mut shown = 0usize;
        egui::ScrollArea::vertical().show(ui, |ui| {
            for bot in &self.bots {
                if !needle.is_empty() && !bot.name.to_ascii_lowercase().contains(&needle) {
                    continue;
                }
                shown += 1;
                let label = format!(
                    "{} — {} [{}]",
                    bot.name,
                    class_name(bot.class),
                    bot.active_fsm
                );
                let response = ui.selectable_label(self.selected == Some(bot.handle), label);
                let response = if bot.why.is_empty() {
                    response
                } else {
                    ui.label(egui::RichText::new(&bot.why).small().weak());
                    response.on_hover_text(&bot.why)
                };
                if response.clicked() {
                    pick = Some(bot.handle);
                }
            }
            if shown == 0 {
                ui.weak(format!("(no bot matches \"{}\")", self.filter));
            }
        });
        if let Some(guid) = pick {
            self.select(guid);
        }
    }

    /// The live brain of the selected bot, with the timeline scrubber pinned above it.
    fn brain_view(&mut self, ui: &mut egui::Ui) {
        if self.timeline.is_empty() {
            ui.centered_and_justified(|ui| {
                ui.weak(if self.selected.is_some() {
                    "waiting for the first frame…"
                } else {
                    "select a bot to watch its brain"
                });
            });
            return;
        }

        self.timeline_bar(ui);
        let timeline_events = events::derive(&self.timeline);
        self.event_track(ui, &timeline_events);
        self.breakpoints_panel(ui);
        self.break_banner(ui);
        ui.separator();

        let Some(snapshot) = self.timeline.current().cloned() else {
            return;
        };
        // Clone the predecessor's blackboard so the change highlighter can diff against it without
        // holding a borrow of the timeline across the (mutably self-borrowing) render closure.
        let prev_blackboard = self.timeline.previous().and_then(|s| s.blackboard.clone());

        egui::ScrollArea::vertical().show(ui, |ui| {
            render_identity(ui, &snapshot);
            render_core(ui, &snapshot);
            render_vitals(ui, &snapshot);

            ui.separator();
            ui.label(egui::RichText::new("Request more sections").strong());
            let mut changed = false;
            ui.horizontal(|ui| {
                changed |= ui
                    .checkbox(&mut self.toggles.blackboard, "Blackboard")
                    .changed();
                changed |= ui
                    .checkbox(&mut self.toggles.bt_trace, "BT trace")
                    .changed();
                changed |= ui.checkbox(&mut self.toggles.threat, "Threat").changed();
            });
            if changed {
                self.subscribe();
            }

            if self.toggles.blackboard
                && let Some(blackboard) = &snapshot.blackboard
            {
                render_blackboard(ui, blackboard, prev_blackboard.as_ref());
            }
            if self.toggles.bt_trace
                && let Some(trace) = &snapshot.bt_trace
            {
                decisions::render(ui, trace, &mut self.trace_filter);
                render_bt_trace(ui, trace);
            }
            if self.toggles.threat
                && let Some(threat) = &snapshot.threat
            {
                render_threat(ui, threat);
            }
        });
    }

    /// The timeline scrubber: pause/resume, step, a position slider over the recorded history, and a
    /// LIVE / PAUSED-by-how-far label. Lets a developer freeze and step back through behaviour that
    /// streamed past too quickly. (Space toggles pause; ◀ ▶ step.)
    fn timeline_bar(&mut self, ui: &mut egui::Ui) {
        let len = self.timeline.len();
        ui.horizontal(|ui| {
            let paused = self.timeline.paused();
            if ui
                .button(if paused { "▶ Resume" } else { "⏸ Pause" })
                .on_hover_text("Space")
                .clicked()
            {
                self.timeline.toggle_pause();
            }
            if ui.button("◀").on_hover_text("step back (←)").clicked() {
                self.timeline.step(-1);
            }
            if ui.button("▶").on_hover_text("step forward (→)").clicked() {
                self.timeline.step(1);
            }

            if len > 1 {
                let mut index = self.timeline.view_index();
                let slider = ui.add(
                    egui::Slider::new(&mut index, 0..=len - 1)
                        .show_value(false)
                        .handle_shape(egui::style::HandleShape::Rect { aspect_ratio: 0.5 }),
                );
                if slider.changed() {
                    self.timeline.seek(index);
                }
            }

            if self.timeline.paused() {
                let behind = self.timeline.behind_latest().as_secs_f32();
                ui.monospace(
                    egui::RichText::new(format!(
                        "PAUSED  −{behind:.1}s  [{}/{len}]",
                        self.timeline.view_index() + 1
                    ))
                    .color(egui::Color32::from_rgb(0xE0, 0xA0, 0x30)),
                );
            } else {
                ui.monospace(
                    egui::RichText::new(format!("● LIVE  [{len}]"))
                        .color(egui::Color32::from_rgb(0x40, 0xC0, 0x60)),
                );
            }
        });
    }

    /// The derived event strip: prev/next-event navigation, a clickable colour-coded tick track the
    /// width of the scrubber, and a legend. Clicking the strip seeks to the nearest frame; the ticks
    /// mark every state change (FSM/combat/death/leaf/intention/target) in its kind colour.
    fn event_track(&mut self, ui: &mut egui::Ui, timeline_events: &[TimelineEvent]) {
        let len = self.timeline.len();
        if len < 2 {
            return;
        }
        let last = len - 1;

        ui.horizontal(|ui| {
            let from = self.timeline.view_index();
            if ui
                .button("⏮ prev event")
                .on_hover_text("jump to the previous change")
                .clicked()
                && let Some(index) = events::prev_event(timeline_events, from)
            {
                self.timeline.seek(index);
            }
            if ui
                .button("next event ⏭")
                .on_hover_text("jump to the next change")
                .clicked()
                && let Some(index) = events::next_event(timeline_events, from)
            {
                self.timeline.seek(index);
            }
            ui.separator();
            ui.weak(format!("{} event(s)", timeline_events.len()));
        });

        let (rect, response) =
            ui.allocate_exact_size(egui::vec2(ui.available_width(), 16.0), egui::Sense::click());
        let painter = ui.painter_at(rect);
        painter.rect_filled(rect, 2.0, ui.visuals().extreme_bg_color);

        // Position of frame `index` along the strip. All conversions are int→float (usize→u16→f32),
        // so the pedantic precision/truncation lints never fire.
        let last16 = u16::try_from(last).unwrap_or(u16::MAX);
        let x_at = |index: usize| -> f32 {
            let i = u16::try_from(index).unwrap_or(u16::MAX);
            rect.left() + rect.width() * (f32::from(i) / f32::from(last16))
        };

        for event in timeline_events {
            let x = x_at(event.index);
            painter.line_segment(
                [
                    egui::pos2(x, rect.top() + 1.0),
                    egui::pos2(x, rect.bottom() - 1.0),
                ],
                egui::Stroke::new(2.0, event.kind.color()),
            );
        }

        // The current view cursor, as a thin overlay tick.
        let cursor_x = x_at(self.timeline.view_index());
        painter.line_segment(
            [
                egui::pos2(cursor_x, rect.top()),
                egui::pos2(cursor_x, rect.bottom()),
            ],
            egui::Stroke::new(1.0, ui.visuals().strong_text_color()),
        );

        if response.clicked()
            && let Some(pos) = response.interact_pointer_pos()
        {
            // Seek to the frame whose strip position is nearest the click (no float→int cast).
            if let Some(index) = (0..=last)
                .min_by(|&a, &b| (x_at(a) - pos.x).abs().total_cmp(&(x_at(b) - pos.x).abs()))
            {
                self.timeline.seek(index);
            }
        }

        ui.horizontal_wrapped(|ui| {
            for kind in events::EventKind::ALL {
                let (swatch, _) =
                    ui.allocate_exact_size(egui::vec2(10.0, 10.0), egui::Sense::hover());
                ui.painter().rect_filled(swatch, 2.0, kind.color());
                ui.weak(kind.label());
                ui.add_space(6.0);
            }
        });
    }

    /// The "Break when…" panel: the conditional auto-pause toggles and fields. Mutating any field
    /// changes which frames will freeze the live view (see [`crate::breakpoints`]).
    fn breakpoints_panel(&mut self, ui: &mut egui::Ui) {
        egui::CollapsingHeader::new("Break when…")
            .default_open(false)
            .show(ui, |ui| {
                let bp = &mut self.breakpoints;
                ui.checkbox(&mut bp.on_death, "death");
                ui.checkbox(&mut bp.on_enter_combat, "enters combat");
                ui.checkbox(&mut bp.on_leave_combat, "leaves combat");
                ui.checkbox(&mut bp.intention_changes, "intention changes");
                ui.checkbox(&mut bp.target_changes, "target changes");

                ui.horizontal(|ui| {
                    ui.label("FSM becomes");
                    let mut fsm = bp.fsm_equals.clone().unwrap_or_default();
                    ui.add(
                        egui::TextEdit::singleline(&mut fsm)
                            .hint_text("e.g. Combat")
                            .desired_width(120.0),
                    );
                    bp.fsm_equals = if fsm.is_empty() { None } else { Some(fsm) };
                });

                ui.horizontal(|ui| {
                    let mut on = bp.hp_below_pct.is_some();
                    ui.checkbox(&mut on, "HP below");
                    let mut pct = bp.hp_below_pct.unwrap_or(20);
                    ui.add_enabled(
                        on,
                        egui::DragValue::new(&mut pct).range(1..=100).suffix("%"),
                    );
                    bp.hp_below_pct = on.then_some(pct);
                });

                ui.horizontal(|ui| {
                    ui.label("leaf contains");
                    ui.add(
                        egui::TextEdit::singleline(&mut bp.leaf_contains)
                            .hint_text("substring, e.g. flee")
                            .desired_width(120.0),
                    );
                });
            });
    }

    /// The dismissable banner shown after a breakpoint freezes the view.
    fn break_banner(&mut self, ui: &mut egui::Ui) {
        if self.break_reason.is_none() {
            return;
        }
        ui.horizontal(|ui| {
            if let Some(reason) = &self.break_reason {
                ui.label(
                    egui::RichText::new(format!("⏸ broke on: {reason}"))
                        .color(egui::Color32::from_rgb(0xF0, 0xC8, 0x60))
                        .strong(),
                );
            }
            if ui.small_button("✕").on_hover_text("dismiss").clicked() {
                self.break_reason = None;
            }
        });
    }
}

/// The bot identity header: name, class, role.
fn render_identity(ui: &mut egui::Ui, snapshot: &BotBrainSnapshot) {
    ui.heading(&snapshot.name);
    ui.horizontal(|ui| {
        ui.label(format!("class {}", class_name(snapshot.class)));
        ui.separator();
        ui.label(format!("role {}", role_label(snapshot.role)));
    });
    ui.separator();
}

/// The always-present core tier: FSM/World sub-state, current target, active BT leaf.
fn render_core(ui: &mut egui::Ui, snapshot: &BotBrainSnapshot) {
    if !snapshot.why.is_empty() {
        ui.label(egui::RichText::new(&snapshot.why).strong());
        ui.add_space(4.0);
    }
    egui::Grid::new("core")
        .num_columns(2)
        .striped(true)
        .show(ui, |ui| {
            ui.label("FSM");
            ui.monospace(if snapshot.world_sub.is_empty() {
                snapshot.active_fsm.clone()
            } else {
                format!("{} / {}", snapshot.active_fsm, snapshot.world_sub)
            });
            ui.end_row();

            ui.label("Purpose");
            ui.monospace(if snapshot.purpose.is_empty() {
                "—".to_owned()
            } else {
                snapshot.purpose.clone()
            });
            ui.end_row();

            ui.label("Target");
            ui.monospace(guid_label(snapshot.current_target));
            ui.end_row();

            ui.label("Active leaf");
            ui.monospace(if snapshot.active_leaf.is_empty() {
                "—".to_owned()
            } else {
                snapshot.active_leaf.clone()
            });
            ui.end_row();
        });
}

/// The vitals block, or a placeholder when it was not reported.
fn render_vitals(ui: &mut egui::Ui, snapshot: &BotBrainSnapshot) {
    ui.add_space(6.0);
    ui.label(egui::RichText::new("Vitals").strong());
    let Some(vitals) = &snapshot.vitals else {
        ui.weak("(not reported)");
        return;
    };
    egui::Grid::new("vitals")
        .num_columns(2)
        .striped(true)
        .show(ui, |ui| {
            ui.label("Health");
            ui.monospace(format!("{} / {}", vitals.health, vitals.max_health));
            ui.end_row();
            ui.label(power_label(vitals.power_type));
            ui.monospace(format!("{} / {}", vitals.power, vitals.max_power));
            ui.end_row();
            ui.label("Level");
            ui.monospace(vitals.level.to_string());
            ui.end_row();
            ui.label("State");
            ui.monospace(format!(
                "{}{}",
                if vitals.alive { "alive" } else { "dead" },
                if vitals.in_combat { ", in combat" } else { "" }
            ));
            ui.end_row();
            ui.label("Position");
            ui.monospace(format!("{:.1}, {:.1}, {:.1}", vitals.x, vitals.y, vitals.z));
            ui.end_row();
        });
}

/// The per-bot blackboard as an ordered key/value grid (BLACKBOARD section). Rows whose value
/// changed — or that are newly present — since `prev` (the previous frame's blackboard) are
/// highlighted in amber and prefixed with a `Δ`, so churn is visible while scrubbing.
fn render_blackboard(
    ui: &mut egui::Ui,
    blackboard: &admin_proto::v1::Blackboard,
    prev: Option<&admin_proto::v1::Blackboard>,
) {
    // Prior values keyed by entry key; absence means "newly present", a different value means
    // "changed". A missing previous blackboard (first frame, or section just enabled) highlights
    // nothing.
    let before: std::collections::HashMap<&str, &str> = prev
        .map(|bb| {
            bb.entries
                .iter()
                .map(|entry| (entry.key.as_str(), entry.value.as_str()))
                .collect()
        })
        .unwrap_or_default();
    let changed = |key: &str, value: &str| match before.get(key) {
        Some(&old) => old != value,
        None => prev.is_some(),
    };
    egui::CollapsingHeader::new(format!("Blackboard ({})", blackboard.entries.len()))
        .default_open(true)
        .show(ui, |ui| {
            egui::ScrollArea::vertical()
                .max_height(220.0)
                .id_salt("bb")
                .show(ui, |ui| {
                    egui::Grid::new("blackboard")
                        .num_columns(2)
                        .striped(true)
                        .show(ui, |ui| {
                            for entry in &blackboard.entries {
                                ui.monospace(&entry.key);
                                if changed(&entry.key, &entry.value) {
                                    ui.monospace(
                                        egui::RichText::new(format!("Δ {}", entry.value))
                                            .color(egui::Color32::from_rgb(0xE0, 0xA0, 0x30)),
                                    );
                                } else {
                                    ui.monospace(&entry.value);
                                }
                                ui.end_row();
                            }
                        });
                });
        });
}

/// The live behavior-tree trace: active leaf, the active path rendered as an indented tree, and the
/// per-tick diagnostic lines (`BT_TRACE`). Always expanded — the tree turns over faster than a
/// developer can click to open it, so it streams open and the timeline is what freezes it to read.
fn render_bt_trace(ui: &mut egui::Ui, trace: &admin_proto::v1::BtTraceView) {
    egui::CollapsingHeader::new("BT trace")
        .default_open(true)
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.label("leaf");
                ui.monospace(if trace.active_leaf.is_empty() {
                    "—"
                } else {
                    &trace.active_leaf
                });
            });

            // The path is a `>`-joined root→leaf chain; show it as an indented tree so the active
            // branch is legible at a glance rather than one long line.
            if !trace.path.is_empty() {
                ui.add_space(2.0);
                for (depth, node) in trace.path.split(" > ").enumerate() {
                    // Cap the indent so a deep path can't run off the panel; `u8` keeps the
                    // `f32` conversion lossless (no pedantic precision-loss cast).
                    let indent = u8::try_from(depth.min(24)).unwrap_or(24);
                    ui.horizontal(|ui| {
                        ui.add_space(f32::from(indent) * 14.0);
                        ui.monospace(if depth == 0 {
                            node.to_owned()
                        } else {
                            format!("└ {node}")
                        });
                    });
                }
            }

            // Utility-selector child scores on the active path (winner flagged), highest first —
            // the "why this branch" rationale. Empty today (no UtilitySelector is on a live tree);
            // the capture is wired so any future one shows up here.
            if !trace.utility_scores.is_empty() {
                ui.add_space(2.0);
                ui.weak("utility scores");
                let mut ranked: Vec<&admin_proto::v1::NodeScore> =
                    trace.utility_scores.iter().collect();
                ranked.sort_by(|a, b| b.score.total_cmp(&a.score));
                egui::Grid::new("bt_utility")
                    .num_columns(2)
                    .striped(true)
                    .show(ui, |ui| {
                        for score in ranked {
                            let node = if score.chosen {
                                egui::RichText::new(format!("▶ {}", score.node))
                                    .color(egui::Color32::from_rgb(0x40, 0xC0, 0x60))
                                    .strong()
                            } else {
                                egui::RichText::new(&score.node).weak()
                            };
                            ui.label(node);
                            ui.monospace(format!("{:.3}", score.score));
                            ui.end_row();
                        }
                    });
            }

            if !trace.lines.is_empty() {
                ui.add_space(2.0);
                egui::ScrollArea::vertical()
                    .max_height(220.0)
                    .id_salt("bt")
                    .show(ui, |ui| {
                        for line in &trace.lines {
                            ui.monospace(line);
                        }
                    });
            }
        });
}

/// The bot's threat table, highest threat first (THREAT section).
fn render_threat(ui: &mut egui::Ui, threat: &admin_proto::v1::ThreatTable) {
    egui::CollapsingHeader::new(format!("Threat ({})", threat.entries.len()))
        .default_open(true)
        .show(ui, |ui| {
            egui::Grid::new("threat")
                .num_columns(2)
                .striped(true)
                .show(ui, |ui| {
                    for entry in &threat.entries {
                        ui.monospace(guid_label(entry.attacker));
                        ui.monospace(format!("{:.1}", entry.threat));
                        ui.end_row();
                    }
                });
        });
}

/// The 1.12.1 player class name for a `Player.class` id, or the raw number when out of range.
fn class_name(class: u32) -> &'static str {
    match class {
        1 => "Warrior",
        2 => "Paladin",
        3 => "Hunter",
        4 => "Rogue",
        5 => "Priest",
        7 => "Shaman",
        8 => "Mage",
        9 => "Warlock",
        11 => "Druid",
        _ => "?",
    }
}

/// A `BotRole` bitmask (TANK 1 / HEAL 2 / DPS 4) as a compact label.
fn role_label(role: u32) -> String {
    let mut parts = Vec::new();
    if role & 1 != 0 {
        parts.push("tank");
    }
    if role & 2 != 0 {
        parts.push("heal");
    }
    if role & 4 != 0 {
        parts.push("dps");
    }
    if parts.is_empty() {
        "—".to_owned()
    } else {
        parts.join("+")
    }
}

/// The vitals power-bar label for a power-type id (0 mana, 1 rage, 3 energy).
fn power_label(power_type: u32) -> &'static str {
    match power_type {
        1 => "Rage",
        3 => "Energy",
        _ => "Mana",
    }
}

/// A guid as a hex handle, or a dash when zero (no target / unassigned).
fn guid_label(guid: u64) -> String {
    if guid == 0 {
        "—".to_owned()
    } else {
        format!("0x{guid:016x}")
    }
}
