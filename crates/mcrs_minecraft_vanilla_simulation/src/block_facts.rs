use mcrs_minecraft_block::block_keys::Block;
use mcrs_minecraft_block::definition::schema::PropertyValue;
use mcrs_minecraft_block::definition::{BlockDefinitions, BlockStateFlags};
use mcrs_minecraft_block::fluid_keys::Fluid;
use mcrs_minecraft_core::Direction;
use mcrs_minecraft_engine_block::WorldKinds;
use mcrs_minecraft_resource::Id;
use mcrs_minecraft_simulation::BlockFacts;
use mcrs_voxel::BlockStateId;

#[derive(Clone, Copy, Debug)]
pub(crate) struct DefinitionFacts<'a> {
    blocks: &'a BlockDefinitions,
    void_air: BlockStateId,
}

impl<'a> DefinitionFacts<'a> {
    #[must_use]
    pub(crate) fn new(blocks: &'a BlockDefinitions) -> Self {
        Self {
            blocks,
            void_air: blocks.default_state_of(Block::VoidAir.id()),
        }
    }
}

impl BlockFacts<WorldKinds> for DefinitionFacts<'_> {
    fn block_of(&self, state: BlockStateId) -> Id<Block> {
        self.blocks.block_index(state).unwrap_or(Block::Air.id())
    }
    fn fluid_of(&self, state: BlockStateId) -> Option<Id<Fluid>> {
        let fluid = self.blocks.state(state).fluid?.fluid;
        (fluid != Fluid::Empty.id()).then_some(fluid)
    }
    fn void_air(&self) -> BlockStateId {
        self.void_air
    }
    fn is_air(&self, state: BlockStateId) -> bool {
        self.blocks
            .state(state)
            .flags
            .contains(BlockStateFlags::IS_AIR)
    }
    fn is_rail(&self, state: BlockStateId) -> bool {
        let Some(block) = self.blocks.block_index(state) else {
            return false;
        };
        let rails = [
            Block::Rail,
            Block::PoweredRail,
            Block::DetectorRail,
            Block::ActivatorRail,
        ];
        rails.iter().any(|rail| rail.id() == block)
    }
    fn is_redstone_wire(&self, state: BlockStateId) -> bool {
        self.blocks.block_index(state) == Some(Block::RedstoneWire.id())
    }
    fn wire_connects(&self, state: BlockStateId, direction: Direction) -> bool {
        if !self.is_redstone_wire(state) {
            return false;
        }
        let side = match direction {
            Direction::North => "north",
            Direction::East => "east",
            Direction::South => "south",
            Direction::West => "west",
            Direction::Down | Direction::Up => return false,
        };
        let entry = self.blocks.entry(Block::RedstoneWire.id());
        let property = entry.and_then(|wire| wire.value_of(state, side));
        property.is_some_and(|value| !value.renders_to("none"))
    }
    fn is_comparator(&self, state: BlockStateId) -> bool {
        self.blocks.block_index(state) == Some(Block::Comparator.id())
    }
    fn is_redstone_conductor(&self, state: BlockStateId) -> bool {
        self.blocks
            .state(state)
            .flags
            .contains(BlockStateFlags::REDSTONE_CONDUCTOR)
    }
    fn has_analog_output(&self, state: BlockStateId) -> bool {
        let entry = self.blocks.entry(self.block_of(state));
        entry.is_some_and(|block| block.container_slots.is_some())
    }
    fn legacy_block_of_fluid(&self, state: BlockStateId) -> BlockStateId {
        let Some(fluid) = self.blocks.state(state).fluid else {
            return BlockStateId::AIR;
        };
        let block = if fluid.fluid == Fluid::Water.id() {
            Block::Water
        } else if fluid.fluid == Fluid::Lava.id() {
            Block::Lava
        } else {
            return BlockStateId::AIR;
        };
        let Some(entry) = self.blocks.entry(block.id()) else {
            return BlockStateId::AIR;
        };
        let level = if fluid.source {
            0
        } else {
            8_u8.saturating_sub(fluid.level).max(1)
        };
        let value = PropertyValue::Int(i32::from(level));
        entry
            .with(entry.default_state_id, "level", &value)
            .unwrap_or(entry.default_state_id)
    }
}
