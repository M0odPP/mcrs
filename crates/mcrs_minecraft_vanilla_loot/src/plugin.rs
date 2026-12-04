use core::mem;

use bevy_app::{App, FixedUpdate, Plugin};
use bevy_ecs::schedule::{IntoScheduleConfigs, SystemSet};
use mcrs_minecraft_engine_block::BlockBreakSet;
use mcrs_minecraft_engine_world::block_drops::{BlockBroken, ItemDropped};
use mcrs_minecraft_engine_world::tick::{GameTickSystems, TickSet};

use crate::block_drops::ExperienceDrop;
use crate::vanilla_loot::VanillaLoot;

#[derive(SystemSet, Copy, Clone, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum VanillaLootSet {
    Bake,
    BlockDrops,
}

#[derive(Copy, Clone, Debug, Default, PartialEq, Eq)]
pub struct VanillaLootPlugin;

const _: () = {
    assert!(mem::size_of::<VanillaLootSet>() == 1, "set is one byte");
    assert!(mem::align_of::<VanillaLootSet>() == 1, "set aligns one");
    assert!(
        mem::size_of::<VanillaLootPlugin>() == 0,
        "plugin is zero bytes"
    );
    assert!(
        mem::align_of::<VanillaLootPlugin>() == 1,
        "plugin aligns one"
    );
};

impl Plugin for VanillaLootPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<VanillaLoot>()
            .add_message::<BlockBroken>()
            .add_message::<ItemDropped>()
            .add_message::<ExperienceDrop>()
            .configure_sets(
                FixedUpdate,
                VanillaLootSet::Bake.in_set(TickSet::DomainInput),
            )
            .configure_sets(
                FixedUpdate,
                VanillaLootSet::BlockDrops
                    .in_set(GameTickSystems)
                    .in_set(TickSet::ClientInput)
                    .after(BlockBreakSet),
            )
            .add_systems(
                FixedUpdate,
                crate::vanilla_loot::bake_vanilla_loot
                    .in_set(VanillaLootSet::Bake)
                    .run_if(crate::vanilla_loot::loot_needs_bake),
            )
            .add_systems(
                FixedUpdate,
                crate::block_drops::process_broken_blocks
                    .in_set(VanillaLootSet::BlockDrops)
                    .run_if(bevy_ecs::schedule::common_conditions::on_message::<BlockBroken>),
            );
    }
}
