use core::mem;

use bevy_ecs::change_detection::DetectChanges;
use bevy_ecs::entity::Entity;
use bevy_ecs::resource::Resource;
use bevy_ecs::system::{Res, ResMut, SystemChangeTick};
use bevy_ecs::world::{FromWorld, World};
use glam::DVec3;
use mcrs_minecraft_block::definition::Blocks;
use mcrs_minecraft_engine_world::block_drops::DroppingBlock;
use mcrs_minecraft_item_key::item_keys::Item;
use mcrs_minecraft_item_stack::ItemStack;
use mcrs_minecraft_item_table::ItemTable;
use mcrs_minecraft_loot::context_key_set_keys::ContextKeySet;
use mcrs_minecraft_loot::loot::LootTable;
use mcrs_minecraft_loot_condition::{LootContext, LootWorld, Tool};
use mcrs_minecraft_loot_table::{KeyedSeed, LootScratch, LootTableFile, LootTables, RollError};
use mcrs_minecraft_predicate::BlockHost;
use mcrs_minecraft_random::legacy::LegacyRandom;
use mcrs_minecraft_registries::{CurrentRegistries, Registries};
use mcrs_minecraft_resource::{Id, ResourceLocation, ResourceLocationBuf};
use mcrs_voxel::{BlockPos, BlockStateId};

#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum LootTableTarget {
    Id(Id<LootTable>),
    Name(ResourceLocationBuf),
}

#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum ContainerSeed {
    Fixed(i64),
    Keyed { origin: BlockPos, cause: u64 },
}

impl ContainerSeed {
    #[must_use]
    pub const fn from_loot_seed(seed: i64, origin: BlockPos, cause: u64) -> Self {
        if seed == 0 {
            Self::Keyed { origin, cause }
        } else {
            Self::Fixed(seed)
        }
    }
}

#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum ContainerLootOutcome {
    Filled,
    MissingTable,
    MissingContainer,
}

pub struct ContainerFill<'a, E, W> {
    pub table: &'a LootTableTarget,
    pub seed: ContainerSeed,
    pub world_seed: u64,
    pub tick: u64,
    pub context: &'a LootContext<'a, E>,
    pub world: &'a W,
}

#[derive(Clone, Debug)]
struct BakedLoot {
    blocks: Blocks,
    item_count: usize,
    loot_tables: LootTables,
    table_names: Box<[(ResourceLocationBuf, Id<LootTable>)]>,
}

#[derive(Resource, Clone, Debug)]
pub struct VanillaLoot(Option<BakedLoot>);

const _: () = {
    assert!(
        mem::align_of::<LootTableTarget>() == 8,
        "target aligns eight"
    );
    assert!(mem::size_of::<ContainerSeed>() == 24, "seed is 24 bytes");
    assert!(mem::align_of::<ContainerSeed>() == 8, "seed aligns eight");
    assert!(
        mem::size_of::<ContainerLootOutcome>() == 1,
        "outcome is one byte"
    );
    assert!(
        mem::align_of::<ContainerLootOutcome>() == 1,
        "outcome aligns one"
    );
    assert!(
        mem::align_of::<ContainerFill<'static, (), ()>>() == 8,
        "fill aligns eight"
    );
    assert!(mem::align_of::<VanillaLoot>() == 8, "loot aligns eight");
};

impl VanillaLoot {
    #[must_use]
    pub fn bake(blocks: &Blocks, registries: &Registries, items: &ItemTable) -> Self {
        let (loot_tables, issues) = LootTables::bake(blocks, registries, items);
        for issue in &issues {
            tracing::error!("{issue}");
        }
        let mut table_names: Vec<_> =
            registries
                .registry::<LootTableFile>()
                .map_or_else(Vec::new, |all| {
                    all.iter()
                        .map(|(identifier, name, _)| (name.clone(), identifier))
                        .collect()
                });
        table_names.sort_by(|left, right| left.0.as_location().cmp(&right.0.as_location()));
        Self(Some(BakedLoot {
            blocks: blocks.clone(),
            item_count: registries
                .entries::<Item>()
                .map_or(0, |entries| entries.len()),
            loot_tables,
            table_names: table_names.into_boxed_slice(),
        }))
    }

    #[must_use]
    pub const fn is_baked(&self) -> bool {
        self.0.is_some()
    }

    #[must_use]
    pub fn table_id(&self, name: ResourceLocation<'_>) -> Option<Id<LootTable>> {
        let baked = self.0.as_ref()?;
        let index = baked
            .table_names
            .binary_search_by(|(entry, _)| entry.as_location().cmp(&name))
            .ok()?;
        baked
            .table_names
            .get(index)
            .map(|&(_, identifier)| identifier)
    }

    pub fn roll_block_drops(
        &self,
        block: &DroppingBlock,
        block_at: impl Fn(BlockPos) -> Option<BlockStateId>,
        scratch: &mut LootScratch,
        raw_stacks: &mut Vec<Option<ItemStack>>,
        drops: &mut Vec<ItemStack>,
    ) {
        let Some(baked) = &self.0 else { return };
        let Some(loot_identifier) = baked.blocks.state(block.state).loot else {
            return;
        };
        let Some(table) = baked.loot_tables.block_table(loot_identifier) else {
            return;
        };
        let Some(mut context) = LootContext::try_new(ContextKeySet::Block) else {
            return;
        };
        context.origin = Some(block_center(block.at));
        context.block_state = Some(block.state);
        context.tool = Some(block.tool.as_ref().map_or(Tool::Empty, Tool::Stack));
        context.this_entity = block.breaker;
        let seed = KeyedSeed {
            world: block.world_seed,
            table,
            origin: block.at,
            tick: block.tick,
            cause: if block.breaker.is_some() { 1 } else { 2 },
        };
        raw_stacks.clear();
        let host = BlockHost::<_, Entity>::new(block_at);
        let tables = &baked.loot_tables;
        let rolled = tables.keyed_stream(seed).and_then(|mut random| {
            tables.roll(table, &context, &host, &mut random, scratch, raw_stacks)
        });
        if let Err(error) = rolled {
            tracing::warn!(position = ?block.at, error = %error, "a block loot table did not roll");
            raw_stacks.clear();
            return;
        }
        let count = baked.item_count;
        drops.extend(
            raw_stacks
                .drain(..)
                .flatten()
                .filter(|stack| Id::<Item>::checked(stack.kind().0, count).is_some()),
        );
    }

    pub fn fill_container<E: Copy, W: LootWorld<E>>(
        &self,
        fill: ContainerFill<'_, E, W>,
        scratch: &mut LootScratch,
        slots: &mut [Option<ItemStack>],
    ) -> Result<ContainerLootOutcome, RollError> {
        let Some(baked) = &self.0 else {
            return Ok(ContainerLootOutcome::MissingTable);
        };
        let table = match fill.table {
            LootTableTarget::Id(identifier) => Some(*identifier),
            LootTableTarget::Name(name) => self.table_id(name.as_location()),
        };
        let Some(table) = table else {
            return Ok(ContainerLootOutcome::MissingTable);
        };
        let tables = &baked.loot_tables;
        let result = match fill.seed {
            ContainerSeed::Fixed(seed) => {
                let mut random = LegacyRandom::new(seed.cast_unsigned());
                tables.fill(table, fill.context, fill.world, &mut random, scratch, slots)
            }
            ContainerSeed::Keyed { origin, cause } => {
                let seed = KeyedSeed {
                    world: fill.world_seed,
                    table,
                    origin,
                    tick: fill.tick,
                    cause,
                };
                tables.keyed_stream(seed).and_then(|mut random| {
                    tables.fill(table, fill.context, fill.world, &mut random, scratch, slots)
                })
            }
        };
        match result {
            Ok(()) => Ok(ContainerLootOutcome::Filled),
            Err(RollError::UnknownTable(_)) => Ok(ContainerLootOutcome::MissingTable),
            Err(error) => Err(error),
        }
    }
}

#[must_use]
fn block_center(position: BlockPos) -> DVec3 {
    DVec3::new(
        f64::from(position.x) + 0.5,
        f64::from(position.y) + 0.5,
        f64::from(position.z) + 0.5,
    )
}

impl FromWorld for VanillaLoot {
    fn from_world(world: &mut World) -> Self {
        let (Some(blocks), Some(registries)) = (
            world.get_resource::<Blocks>(),
            world.get_resource::<CurrentRegistries>(),
        ) else {
            return Self(None);
        };
        world
            .get_resource::<ItemTable>()
            .map_or(Self(None), |items| Self::bake(blocks, registries, items))
    }
}

#[cfg_attr(mcrs_lint, mcrs::event_condition)]
pub(crate) fn loot_needs_bake(
    loot: Res<VanillaLoot>,
    blocks: Option<Res<Blocks>>,
    registries: Option<Res<CurrentRegistries>>,
    items: Option<Res<ItemTable>>,
    ticks: SystemChangeTick,
) -> bool {
    let (Some(blocks), Some(registries)) = (blocks, registries) else {
        return false;
    };
    let Some(items) = items else { return false };
    let baked_at = loot.last_changed();
    let now = ticks.this_run();
    let blocks_newer = blocks.is_changed() && blocks.last_changed().is_newer_than(baked_at, now);
    let registries_newer =
        registries.is_changed() && registries.last_changed().is_newer_than(baked_at, now);
    let items_newer = items.is_changed() && items.last_changed().is_newer_than(baked_at, now);
    !loot.is_baked() || blocks_newer || registries_newer || items_newer
}

pub(crate) fn bake_vanilla_loot(
    mut loot: ResMut<VanillaLoot>,
    blocks: Res<Blocks>,
    registries: Res<CurrentRegistries>,
    items: Res<ItemTable>,
) {
    *loot = VanillaLoot::bake(&blocks, &registries, &items);
}
