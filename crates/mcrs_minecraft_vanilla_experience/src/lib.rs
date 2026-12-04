#![recursion_limit = "256"]

mod experience_plugin;

pub use experience_plugin::{ExperiencePlugin, ExperienceSet, SpawnXpOrb, orb_value_entry};
pub use mcrs_minecraft_experience::{
    ExperienceOrb, ExperienceState, ExperienceTracker, split_orb_values as split_experience_amount,
};
