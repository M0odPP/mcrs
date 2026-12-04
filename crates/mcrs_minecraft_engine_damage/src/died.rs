use core::mem;

use bevy_ecs::entity::Entity;
use bevy_ecs::message::Message;
use bevy_ecs::resource::Resource;
use bevy_ecs::system::Res;
use glam::DVec3;
use mcrs_minecraft_damage::{DamageSource, HitReport};

use crate::Damaged;

#[derive(Message, Clone, Copy, Debug, PartialEq)]
pub struct Died {
    pub target: Entity,
    pub position: DVec3,
    pub source: DamageSource,
}

#[derive(Clone, Copy, Debug, PartialEq)]
#[non_exhaustive]
pub struct DeathSave {
    pub target: Entity,
    pub survival_health: f32,
    pub absorption_after_save: Option<f32>,
    pub charges: u16,
}

impl DeathSave {
    #[must_use]
    pub const fn new(
        target: Entity,
        survival_health: f32,
        absorption_after_save: Option<f32>,
        charges: u16,
    ) -> Self {
        Self {
            target,
            survival_health,
            absorption_after_save,
            charges,
        }
    }
}

const _: () = assert!(
    mem::size_of::<DeathSave>() == 24 && mem::align_of::<DeathSave>() == 8,
    "DeathSave has 24-byte size and 8-byte alignment"
);

#[derive(Resource, Clone, Debug, Default)]
pub struct PendingDeathSaves {
    saves: Vec<DeathSave>,
}

#[cfg_attr(mcrs_lint, mcrs::event_condition)]
pub(crate) fn has_pending_death_saves(saves: Res<PendingDeathSaves>) -> bool {
    !saves.is_empty()
}

impl PendingDeathSaves {
    pub fn register(&mut self, save: DeathSave) {
        if let Some(entry) = self
            .saves
            .iter_mut()
            .find(|existing| existing.target == save.target)
        {
            *entry = save;
            return;
        }
        self.saves.push(save);
    }

    pub fn clear(&mut self) {
        self.saves.clear();
    }

    #[must_use]
    pub fn len(&self) -> usize {
        self.saves.len()
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.saves.is_empty()
    }

    pub(crate) fn consume(&mut self, target: Entity) -> Option<DeathSave> {
        let entry = self
            .saves
            .iter_mut()
            .find(|existing| existing.target == target && existing.charges > 0)?;
        entry.charges -= 1;
        Some(*entry)
    }
}

#[derive(Message, Clone, Copy, Debug, PartialEq)]
pub struct DeathIntercepted {
    pub target: Entity,
    pub source: DamageSource,
    pub report: HitReport,
}

const _: () = assert!(
    mem::size_of::<DeathIntercepted>() == mem::size_of::<Damaged>()
        && mem::align_of::<DeathIntercepted>() == mem::align_of::<Entity>(),
    "DeathIntercepted matches Damaged byte size and Entity alignment"
);
