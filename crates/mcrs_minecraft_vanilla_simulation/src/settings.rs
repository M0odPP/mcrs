use core::mem;

use bevy_ecs::prelude::{Entity, Message, Resource};
use mcrs_minecraft_block::block_keys::Block;
use mcrs_minecraft_engine_block::WorldKinds;
use mcrs_minecraft_resource::Id;
use mcrs_minecraft_simulation::{ChainLimit, GameTick, KernelConfig, MessageBody, StepReport};
use mcrs_voxel::BlockPos;

#[derive(Resource, Clone, Copy, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct VanillaSimulationSettings {
    pub kernel: KernelConfig,
}

#[derive(Resource, Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SimulationStepReport(pub StepReport);

#[derive(Message, Clone, Copy, Debug, PartialEq, Eq)]
pub struct SimulationRequest {
    pub dimension: Entity,
    pub delay: i32,
    pub body: MessageBody<WorldKinds>,
}

#[derive(Message, Clone, Copy, Debug, PartialEq, Eq)]
pub struct BlockEventDelivered {
    pub dimension: Entity,
    pub position: BlockPos,
    pub block: Id<Block>,
    pub action: i32,
    pub parameter: i32,
}

const _: () = assert!(
    mem::size_of::<VanillaSimulationSettings>() <= 24
        && mem::align_of::<VanillaSimulationSettings>() <= 8,
    "vanilla simulation settings stay within 24 bytes and 8-byte alignment"
);
const _: () = assert!(
    mem::size_of::<SimulationStepReport>() <= 48 && mem::align_of::<SimulationStepReport>() <= 8,
    "simulation step report stays within 48 bytes and 8-byte alignment"
);

impl VanillaSimulationSettings {
    #[must_use]
    pub const fn with_chain_limit(mut self, chain_limit: ChainLimit) -> Self {
        self.kernel.chain_limit = chain_limit;
        self
    }
}

impl SimulationRequest {
    #[must_use]
    pub(crate) fn position(&self) -> BlockPos {
        match &self.body {
            MessageBody::Set { pos, .. }
            | MessageBody::BlockTick { pos, .. }
            | MessageBody::FluidTick { pos, .. } => *pos,
            MessageBody::Event(event) => event.pos,
            MessageBody::Update(request) => request.pos(),
        }
    }

    #[must_use]
    pub(crate) fn resolved_body(mut self, current_tick: GameTick) -> MessageBody<WorldKinds> {
        let due_tick = GameTick(current_tick.0.saturating_add(i64::from(self.delay)));
        match &mut self.body {
            MessageBody::BlockTick { due, .. } | MessageBody::FluidTick { due, .. } => {
                *due = due_tick;
            }
            _ => {}
        }
        self.body
    }
}
