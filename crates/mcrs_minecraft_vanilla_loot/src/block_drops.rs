use core::mem;

use bevy_ecs::entity::Entity;
use bevy_ecs::message::{Message, MessageReader, MessageWriter};
use bevy_ecs::query::{QueryData, With};
use bevy_ecs::system::{Local, Query, Res, SystemParam};
use mcrs_minecraft_engine_item::{Selected, Slots, Stacks};
use mcrs_minecraft_engine_world::birth_clock::BirthClock;
use mcrs_minecraft_engine_world::block_drops::{BlockBroken, DroppingBlock, ItemDropped};
use mcrs_minecraft_engine_world::game_rules::GameRules;
use mcrs_minecraft_engine_world::world::dimension::Dimension;
use mcrs_minecraft_engine_world::world::storage::view::{DimensionView, WorldView};
use mcrs_minecraft_engine_world::world_seed::WorldSeed;
use mcrs_minecraft_game_mode::{GameMode, PlayerGameMode};
use mcrs_minecraft_game_rule::GameRule;
use mcrs_minecraft_item_stack::ItemStack;
use mcrs_minecraft_loot_table::LootScratch;
use mcrs_minecraft_volume::BlockVolume;
use mcrs_voxel::{BlockPos, BlockStateId};

use crate::vanilla_loot::VanillaLoot;

#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum DropOrder {
    BeforeItems,
    AfterItems,
}

#[derive(Message, Copy, Clone, Debug, PartialEq, Eq)]
pub struct ExperienceDrop {
    pub at: BlockPos,
    pub amount: u32,
    pub order: DropOrder,
}

const _: () = {
    assert!(mem::size_of::<DropOrder>() == 1, "order is one byte");
    assert!(mem::align_of::<DropOrder>() == 1, "order aligns one");
    assert!(mem::size_of::<ExperienceDrop>() == 20, "drop is 20 bytes");
    assert!(mem::align_of::<ExperienceDrop>() == 4, "drop aligns four");
};

#[derive(QueryData)]
struct BreakerRow {
    mode: Option<&'static PlayerGameMode>,
    selected: Option<&'static Selected>,
    slots: Option<&'static Slots>,
}

#[derive(Default)]
pub(crate) struct BlockDropScratch {
    loot: LootScratch,
    raw_stacks: Vec<Option<ItemStack>>,
    drops: Vec<ItemStack>,
    broken_now: Vec<BlockPos>,
}

impl BlockDropScratch {
    fn roll<'a>(
        &'a mut self,
        loot: &VanillaLoot,
        block: &DroppingBlock,
        block_at: impl Fn(BlockPos) -> Option<BlockStateId>,
    ) -> impl Iterator<Item = ItemDropped> + 'a {
        let position = block.at;
        self.drops.clear();
        loot.roll_block_drops(
            block,
            block_at,
            &mut self.loot,
            &mut self.raw_stacks,
            &mut self.drops,
        );
        self.drops.drain(..).map(move |stack| ItemDropped {
            at: position,
            stack,
        })
    }
}

#[derive(SystemParam)]
pub(crate) struct BlockDropInputs<'w, 's> {
    world: WorldView<'w, 's>,
    dimensions: Query<'w, 's, Entity, With<Dimension>>,
    rules: Option<Res<'w, GameRules>>,
    seed: Option<Res<'w, WorldSeed>>,
    clock: Option<Res<'w, BirthClock>>,
    breakers: Query<'w, 's, BreakerRow>,
    stacks: Stacks<'w, 's>,
}

pub(crate) fn process_broken_blocks(
    mut harvests: MessageReader<BlockBroken>,
    loot: Res<VanillaLoot>,
    mut inputs: BlockDropInputs<'_, '_>,
    mut scratch: Local<BlockDropScratch>,
    mut items: MessageWriter<ItemDropped>,
) {
    scratch.broken_now.clear();
    if !inputs
        .rules
        .as_deref()
        .is_none_or(|rules| rules.is_on(GameRule::BlockDrops))
    {
        harvests.clear();
        return;
    }
    let view: Option<DimensionView<'_>> = inputs
        .dimensions
        .single()
        .ok()
        .and_then(|dimension| inputs.world.get(dimension));
    let tick = inputs.clock.as_deref().map_or(0, |entry| entry.0);
    let world_seed = inputs.seed.as_deref().map_or(0, |entry| entry.0);
    for harvest in harvests.read() {
        let parts = [
            Some(harvest.at),
            harvest.other.map(|(position, _)| position),
        ];
        if parts
            .iter()
            .flatten()
            .any(|position| scratch.broken_now.contains(position))
        {
            continue;
        }
        scratch.broken_now.extend(parts.into_iter().flatten());
        let breaker = inputs.breakers.get(harvest.breaker).ok();
        if breaker
            .as_ref()
            .and_then(|row| row.mode.map(|entry| entry.0))
            == Some(GameMode::Creative)
        {
            continue;
        }
        if let Some((other_position, other_state)) = harvest.other {
            let block = DroppingBlock {
                at: other_position,
                state: other_state,
                tool: None,
                breaker: None,
                tick,
                world_seed,
            };
            let lookup = |position| {
                if position == harvest.at {
                    Some(harvest.left)
                } else {
                    view.as_ref()
                        .and_then(|dimension| dimension.block(position).ok())
                }
            };
            items.write_batch(scratch.roll(&loot, &block, lookup));
        }
        if !harvest.harvests {
            continue;
        }
        let tool = breaker.and_then(|row| {
            let slot_index = usize::from(row.selected.map_or(0, |entry| entry.0));
            inputs.stacks.to_value(row.slots?.get(slot_index)?)
        });
        let block = DroppingBlock {
            at: harvest.at,
            state: harvest.state,
            tool,
            breaker: Some(harvest.breaker),
            tick,
            world_seed,
        };
        let lookup = |position| {
            view.as_ref()
                .and_then(|dimension| dimension.block(position).ok())
        };
        items.write_batch(scratch.roll(&loot, &block, lookup));
    }
}
