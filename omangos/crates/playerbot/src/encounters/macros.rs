/// Declarative macro that generates an `EncounterFsm` impl for an enum whose
/// variants are homogeneous newtypes wrapping inner FSMs.
///
/// Usage:
/// ```ignore
/// encounter_dispatch! {
///     #[derive(Clone, PartialEq)]
///     pub enum MoltenCoreBoss {
///         Lucifron(LucifronFsm),
///         Magmadar(MagmadarFsm),
///         // ...
///     }
/// }
/// ```
///
/// Expands to the enum definition plus an `impl<W: World + 'static> EncounterFsm<W> for <name>` that
/// forwards every trait method to the inner FSM via match-and-forward.
macro_rules! encounter_dispatch {
    (
        $(#[$meta:meta])*
        $vis:vis enum $name:ident {
            $( $variant:ident ( $inner:ty ) ),+ $(,)?
        }
    ) => {
        $(#[$meta])*
        $vis enum $name {
            $( $variant($inner), )+
        }

        impl<W: playerbot_world::World + 'static> $crate::encounters::EncounterFsm<W> for $name {
            fn update(
                &mut self,
                event: &$crate::encounters::EncounterEvent,
                boss_hp_pct: f32,
                time_ms: u64,
            ) {
                match self {
                    $( Self::$variant(fsm) => $crate::encounters::EncounterFsm::<W>::update(fsm, event, boss_hp_pct, time_ms), )+
                }
            }
            fn phase_id(&self) -> u32 {
                match self { $( Self::$variant(fsm) => $crate::encounters::EncounterFsm::<W>::phase_id(fsm), )+ }
            }
            fn is_active(&self) -> bool {
                match self { $( Self::$variant(fsm) => $crate::encounters::EncounterFsm::<W>::is_active(fsm), )+ }
            }
            fn is_done(&self) -> bool {
                match self { $( Self::$variant(fsm) => $crate::encounters::EncounterFsm::<W>::is_done(fsm), )+ }
            }
            fn boss_entry(&self) -> u32 {
                match self { $( Self::$variant(fsm) => $crate::encounters::EncounterFsm::<W>::boss_entry(fsm), )+ }
            }
            fn phase_bt(&self, active_fsm: $crate::engine::macro_fsm::ActiveFsm) -> Option<$crate::engine::bt::Bt<W>> {
                match self { $( Self::$variant(fsm) => $crate::encounters::EncounterFsm::<W>::phase_bt(fsm, active_fsm), )+ }
            }
            fn safe_zone_hint(&self) -> u8 {
                match self { $( Self::$variant(fsm) => $crate::encounters::EncounterFsm::<W>::safe_zone_hint(fsm), )+ }
            }
        }
    };
}

pub(crate) use encounter_dispatch;
