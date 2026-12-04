use alloc::vec::Vec;
use core::mem;

use crate::ConsumeEffect;

#[derive(Clone, Debug, PartialEq, Eq, Hash, Default)]
#[cfg_attr(feature = "bevy", derive(bevy_ecs::component::Component))]
pub struct DeathProtection {
    pub death_effects: Vec<ConsumeEffect>,
}

const _: () = assert!(
    mem::size_of::<DeathProtection>() == mem::size_of::<Vec<ConsumeEffect>>()
        && mem::align_of::<DeathProtection>() == mem::align_of::<Vec<ConsumeEffect>>(),
    "DeathProtection matches Vec<ConsumeEffect> byte size and alignment"
);

impl DeathProtection {
    #[must_use]
    pub const fn new() -> Self {
        Self {
            death_effects: Vec::new(),
        }
    }
}
