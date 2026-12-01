pub mod class_prefs;
pub mod coordination;
pub mod encounter_prefs;
pub mod events;
pub mod formation;
pub mod init;
#[cfg(feature = "bot-debug")]
pub mod inspect;
#[cfg(feature = "bot-debug")]
pub mod inspect_spatial;
pub mod lod;
pub mod policy;
pub mod population;
pub mod purpose;
pub mod recovery;
pub mod settings;
pub mod state;
pub mod tick;
#[cfg(test)]
mod tree_snapshot_tests;
#[cfg(feature = "bot-debug")]
pub mod why;
