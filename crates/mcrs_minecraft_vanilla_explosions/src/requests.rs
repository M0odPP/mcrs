use bevy_ecs::entity::Entity;
use bevy_ecs::message::Message;
use glam::DVec3;
use mcrs_minecraft_entity_key::EntityUuid;
use mcrs_minecraft_explosions::BlockInteraction;
use mcrs_voxel::{BlockPos, BlockStateId};

#[derive(Message, Clone, Copy, Debug, PartialEq)]
#[non_exhaustive]
pub struct ExplosionRequest {
    pub source: Option<Entity>,
    pub source_uuid: Option<EntityUuid>,
    pub instigator: Option<EntityUuid>,
    pub center: DVec3,
    pub power: f32,
    pub fire: bool,
    pub block_interaction: BlockInteraction,
    pub silent: bool,
    pub by_creative_player: bool,
}

impl ExplosionRequest {
    #[must_use]
    pub const fn new(center: DVec3, power: f32, block_interaction: BlockInteraction) -> Self {
        Self {
            source: None,
            source_uuid: None,
            instigator: None,
            center,
            power,
            fire: false,
            block_interaction,
            silent: false,
            by_creative_player: false,
        }
    }
}

#[derive(Message, Clone, Copy, Debug, PartialEq)]
#[non_exhaustive]
pub struct ExplodedBlock {
    pub position: BlockPos,
    pub state: BlockStateId,
    pub radius: f32,
    pub interaction: BlockInteraction,
    pub instigator: Option<EntityUuid>,
}

const _: () = {
    assert!(
        core::mem::size_of::<ExplosionRequest>() == 80
            && core::mem::align_of::<ExplosionRequest>() == 8,
        "ExplosionRequest must be 80 bytes with 8-byte alignment"
    );
    assert!(
        core::mem::size_of::<ExplodedBlock>() == 36 && core::mem::align_of::<ExplodedBlock>() == 4,
        "ExplodedBlock must be 36 bytes with 4-byte alignment"
    );
};
