use std::num::NonZeroU8;

use bevy_app::{App, FixedUpdate};
use bevy_ecs::entity::Entity;
use bevy_ecs::message::Messages;
use bevy_ecs::schedule::{IntoScheduleConfigs, LogLevel, ScheduleBuildSettings};
use glam::DVec3;
use mcrs_minecraft_block::definition::Blocks;
use mcrs_minecraft_enchantment::file::EnchantmentFile;
use mcrs_minecraft_engine_block::BlockBreakSet;
use mcrs_minecraft_engine_item::{ItemCommandsExt, ItemPlugin, Selected, Slots, StackCommandsExt};
use mcrs_minecraft_engine_world::birth_clock::BirthClock;
use mcrs_minecraft_engine_world::block_drops::{BlockBroken, ItemDropped};
use mcrs_minecraft_engine_world::game_pause::GamePause;
use mcrs_minecraft_engine_world::game_rules::GameRules;
use mcrs_minecraft_engine_world::palette::{ChunkBlocks, SectionStates};
use mcrs_minecraft_engine_world::tick::TickSet;
use mcrs_minecraft_engine_world::world::dimension::{Dimension, DimensionTypeConfig};
use mcrs_minecraft_engine_world::world::dimension_plugin::DimensionPlugin;
use mcrs_minecraft_engine_world::world::storage::section::SectionIndex;
use mcrs_minecraft_engine_world::world_seed::WorldSeed;
use mcrs_minecraft_game_mode::{GameMode, PlayerGameMode};
use mcrs_minecraft_game_rule::GameRule;
use mcrs_minecraft_item_component::{Count, EnchantmentId, EnchantmentLevel, Enchantments, Kind};
use mcrs_minecraft_item_key::item_keys::Item;
use mcrs_minecraft_item_stack::ItemStack;
use mcrs_minecraft_loot::context_key_set_keys::ContextKeySet;
use mcrs_minecraft_loot::loot::LootTable;
use mcrs_minecraft_loot_condition::LootContext;
use mcrs_minecraft_loot_table::{LootScratch, RollError};
use mcrs_minecraft_predicate::BlockHost;
use mcrs_minecraft_registries::{CurrentRegistries, Registries};
use mcrs_minecraft_resource::{Id, ResourceLocation, ResourceLocationBuf};
use mcrs_minecraft_vanilla_loot::{
    ContainerFill, ContainerLootOutcome, ContainerSeed, LootTableTarget, VanillaLoot,
    VanillaLootPlugin,
};
use mcrs_voxel::{BlockPos, BlockStateId, LocalPos, SectionPos};

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
enum HarvestChoice {
    Harvest,
    NoHarvest,
}

fn blocks() -> &'static Blocks {
    &mcrs_minecraft_engine_registries::test_corpus().0
}

fn block_state(block: &str, properties: &[(&str, &str)]) -> Option<BlockStateId> {
    let entry = blocks().block(block)?;
    properties
        .iter()
        .try_fold(entry.default_state_id, |state_id, &(key, value)| {
            entry.with_text(state_id, key, value)
        })
}

fn item_kind(registries: &Registries, name: &str) -> Option<Kind> {
    let location = ResourceLocation::read(name).ok()?;
    Some(Kind(
        registries.entries::<Item>()?.by_name(location)?.number(),
    ))
}

fn tool_stack(
    registries: &Registries,
    name: &str,
    enchantments: &[(&str, u8)],
) -> Option<ItemStack> {
    let items = mcrs_minecraft_engine_registries::test_item_table();
    let stack = ItemStack::new(item_kind(registries, name)?, Count::new(1)?);
    if enchantments.is_empty() {
        return Some(stack);
    }
    let mut levels = Vec::with_capacity(enchantments.len());
    for &(enchantment_name, level) in enchantments {
        let location = ResourceLocation::read(enchantment_name).ok()?;
        let identifier = registries
            .registry::<EnchantmentFile>()?
            .by_name(location)?;
        levels.push(EnchantmentLevel {
            enchantment: EnchantmentId(identifier.number()),
            level: NonZeroU8::new(level)?,
        });
    }
    Some(stack.set(Enchantments::new(levels)?, &items))
}

fn slots_equal(left: &[Option<ItemStack>], right: &[Option<ItemStack>]) -> bool {
    left.len() == right.len()
        && left
            .iter()
            .zip(right.iter())
            .all(|(first, second)| ItemStack::exact_option(first.as_ref(), second.as_ref()))
}

struct ContainerHarness<'a> {
    loot: &'a VanillaLoot,
    context: LootContext<'a, ()>,
    scratch: LootScratch,
}

impl<'a> ContainerHarness<'a> {
    fn new(loot: &'a VanillaLoot) -> Option<Self> {
        let mut context = LootContext::try_new(ContextKeySet::Chest)?;
        context.origin = Some(DVec3::new(10.5, 64.5, -4.5));
        context.luck = 1.0;
        Some(Self {
            loot,
            context,
            scratch: LootScratch::default(),
        })
    }

    fn fill(
        &mut self,
        table: &LootTableTarget,
        seed: ContainerSeed,
        slots: &mut [Option<ItemStack>],
    ) -> Result<ContainerLootOutcome, RollError> {
        let fill = ContainerFill {
            table,
            seed,
            world_seed: 77_421,
            tick: 10,
            context: &self.context,
            world: &BlockHost::none(),
        };
        self.loot.fill_container(fill, &mut self.scratch, slots)
    }
}

struct LootApp(App);

impl LootApp {
    fn new(registries: Registries) -> Self {
        let mut app = App::new();
        app.add_plugins(DimensionPlugin)
            .configure_sets(FixedUpdate, BlockBreakSet.in_set(TickSet::ClientInput))
            .insert_resource(blocks().clone())
            .insert_resource(mcrs_minecraft_engine_registries::test_item_table())
            .insert_resource(CurrentRegistries::new(registries))
            .init_resource::<GameRules>()
            .init_resource::<GamePause>()
            .insert_resource(WorldSeed(77_421))
            .insert_resource(BirthClock(10))
            .add_plugins((ItemPlugin::default(), VanillaLootPlugin));
        app.edit_schedule(FixedUpdate, |schedule| {
            schedule.set_build_settings(ScheduleBuildSettings {
                ambiguity_detection: LogLevel::Error,
                ..ScheduleBuildSettings::default()
            });
        });
        app.finish();
        app.cleanup();
        Self(app)
    }

    fn drain_items(&mut self) -> Vec<Kind> {
        self.0
            .world_mut()
            .resource_mut::<Messages<ItemDropped>>()
            .drain()
            .map(|entry| entry.stack.kind())
            .collect()
    }

    fn pickaxe(
        &mut self,
        registries: &Registries,
        mode: GameMode,
        enchantments: &[(&str, u8)],
    ) -> Entity {
        let holder = self
            .0
            .world_mut()
            .spawn((PlayerGameMode(mode), Selected(0), Slots::new(9)))
            .id();
        if let Some(item) = tool_stack(registries, "minecraft:iron_pickaxe", enchantments) {
            self.0
                .world_mut()
                .commands()
                .spawn_stack(item)
                .put_at(holder, 0);
        }
        holder
    }

    fn run_break(
        &mut self,
        block: BlockStateId,
        harvest: HarvestChoice,
        breaker: Entity,
    ) -> Vec<Kind> {
        self.0.world_mut().resource_mut::<BirthClock>().0 += 1;
        let event = BlockBroken {
            at: BlockPos::new(2, 64, -3),
            state: block,
            left: BlockStateId::AIR,
            other: None,
            harvests: harvest == HarvestChoice::Harvest,
            breaker,
        };
        self.0.world_mut().write_message(event);
        self.0.world_mut().run_schedule(FixedUpdate);
        self.drain_items()
    }

    fn check(&mut self, block: BlockStateId, breaker: Entity, expected: &[Kind], message: &str) {
        assert_eq!(
            self.run_break(block, HarvestChoice::Harvest, breaker),
            expected,
            "{message}"
        );
    }

    fn spawn_section(&mut self, entries: [(BlockPos, BlockStateId); 2]) {
        let mut index = SectionIndex::new();
        let [(first_position, _), _] = entries;
        let section_position = SectionPos::from(first_position);
        let section_entity = self.0.world_mut().spawn_empty().id();
        index.insert(section_position, section_entity);
        let mut states = SectionStates::homogeneous(BlockStateId::AIR);
        for (position, state) in entries {
            states.set(LocalPos::from(position), state);
        }
        index.land(
            section_position,
            section_entity,
            ChunkBlocks::new(states),
            None,
            false,
        );
        self.0
            .world_mut()
            .spawn((Dimension, DimensionTypeConfig::new(-64, 384), index));
    }
}

#[test]
fn block_breaks_evaluate_tools_deduplication_pause_and_rules() {
    let registries = mcrs_minecraft_game_registries::registry_load::test_registries();
    let mut app = LootApp::new(registries.clone());
    let pickaxe = app.pickaxe(registries, GameMode::Survival, &[]);
    let silk = app.pickaxe(
        registries,
        GameMode::Survival,
        &[("minecraft:silk_touch", 1)],
    );
    let creative = app.pickaxe(registries, GameMode::Creative, &[]);
    let stone = block_state("minecraft:stone", &[]).expect("stone block state exists");
    let coal_ore = block_state("minecraft:coal_ore", &[]).expect("coal ore state exists");
    let iron_ore = block_state("minecraft:iron_ore", &[]).expect("iron ore state exists");
    let cobblestone =
        item_kind(registries, "minecraft:cobblestone").expect("cobblestone item exists");
    let stone_item = item_kind(registries, "minecraft:stone").expect("stone item exists");
    let coal = item_kind(registries, "minecraft:coal").expect("coal item exists");
    let coal_ore_item = item_kind(registries, "minecraft:coal_ore").expect("coal ore item exists");
    let raw_iron = item_kind(registries, "minecraft:raw_iron").expect("raw iron item exists");

    app.check(stone, pickaxe, &[cobblestone], "pickaxe drops cobblestone");
    app.check(stone, silk, &[stone_item], "silk drops stone");
    app.check(coal_ore, pickaxe, &[coal], "pickaxe drops coal");
    app.check(coal_ore, silk, &[coal_ore_item], "silk drops coal ore");
    app.check(iron_ore, pickaxe, &[raw_iron], "pickaxe drops raw iron");
    app.check(coal_ore, creative, &[], "creative drops no loot");
    assert!(
        app.run_break(coal_ore, HarvestChoice::NoHarvest, pickaxe)
            .is_empty(),
        "no harvest drops nothing"
    );

    let lower_position = BlockPos::new(1, 64, 1);
    let upper_position = BlockPos::new(1, 65, 1);
    let lower_peony =
        block_state("minecraft:peony", &[("half", "lower")]).expect("lower peony exists");
    let upper_peony =
        block_state("minecraft:peony", &[("half", "upper")]).expect("upper peony exists");
    app.spawn_section([(lower_position, lower_peony), (upper_position, upper_peony)]);
    let duplicate = BlockBroken {
        at: lower_position,
        state: lower_peony,
        left: BlockStateId::AIR,
        other: Some((upper_position, upper_peony)),
        harvests: true,
        breaker: pickaxe,
    };
    app.0
        .world_mut()
        .write_message_batch([duplicate, duplicate]);
    app.0.world_mut().run_schedule(FixedUpdate);
    let peony_kind = item_kind(registries, "minecraft:peony").expect("peony item exists");
    assert_eq!(
        app.drain_items(),
        vec![peony_kind],
        "duplicate multipart drops once"
    );

    *app.0.world_mut().resource_mut::<GamePause>() = GamePause::Paused;
    app.check(stone, pickaxe, &[], "paused tick skips drops");
    *app.0.world_mut().resource_mut::<GamePause>() = GamePause::Running;
    app.0
        .world_mut()
        .resource_mut::<GameRules>()
        .set(GameRule::BlockDrops, 0);
    app.check(stone, pickaxe, &[], "disabled rule skips drops");
}

#[test]
fn container_loot_fill_hook_is_deterministic_preserves_slots_and_handles_missing_tables() {
    let registries = mcrs_minecraft_game_registries::registry_load::test_registries();
    let app = LootApp::new(registries.clone());
    let position = BlockPos::new(10, 64, -5);
    let dungeon_name =
        ResourceLocationBuf::read("minecraft:chests/simple_dungeon").expect("dungeon key parses");
    let dungeon_id = app
        .0
        .world()
        .resource::<VanillaLoot>()
        .table_id(dungeon_name.as_location())
        .expect("dungeon table identifier exists");
    let dungeon = LootTableTarget::Name(dungeon_name);
    let dungeon_by_id = LootTableTarget::Id(dungeon_id);
    let unknown_id = LootTableTarget::Id(
        Id::<LootTable>::checked(u16::MAX, usize::MAX).expect("maximum identifier constructs"),
    );
    let missing = LootTableTarget::Name(
        ResourceLocationBuf::read("example:missing").expect("missing key parses"),
    );
    let emerald = item_kind(registries, "minecraft:emerald").expect("emerald item exists");
    let marker = ItemStack::new(emerald, Count::new(3).expect("count three valid"));
    let mut harness = ContainerHarness::new(app.0.world().resource::<VanillaLoot>())
        .expect("chest context creates");

    let mut fixed_first = vec![None; 27];
    let mut fixed_second = vec![None; 27];
    fixed_first[3] = Some(marker.clone());
    fixed_second[3] = Some(marker.clone());
    let first = harness.fill(&dungeon, ContainerSeed::Fixed(12_345), &mut fixed_first);
    let second = harness.fill(&dungeon, ContainerSeed::Fixed(12_345), &mut fixed_second);
    assert!(
        matches!(first, Ok(ContainerLootOutcome::Filled))
            && matches!(second, Ok(ContainerLootOutcome::Filled))
            && ItemStack::exact_option(fixed_first[3].as_ref(), Some(&marker))
            && slots_equal(&fixed_first, &fixed_second)
            && fixed_first.iter().flatten().count() > 1,
        "fixed seed fills identical stacks while keeping occupied slots"
    );

    let mut missing_slots = vec![None; 9];
    let missing_outcome = harness.fill(&missing, ContainerSeed::Fixed(1), &mut missing_slots);
    assert!(
        matches!(missing_outcome, Ok(ContainerLootOutcome::MissingTable))
            && missing_slots.iter().all(Option::is_none),
        "missing table leaves slots empty"
    );

    let mut keyed_first = vec![None; 27];
    let mut keyed_second = vec![None; 27];
    let first_keyed = harness.fill(
        &dungeon,
        ContainerSeed::from_loot_seed(0, position, 1),
        &mut keyed_first,
    );
    let second_keyed = harness.fill(
        &dungeon,
        ContainerSeed::from_loot_seed(0, BlockPos::new(11, 64, -5), 1),
        &mut keyed_second,
    );
    assert!(
        matches!(first_keyed, Ok(ContainerLootOutcome::Filled))
            && matches!(second_keyed, Ok(ContainerLootOutcome::Filled))
            && !slots_equal(&keyed_first, &keyed_second)
            && keyed_first.iter().flatten().count() > 0,
        "distinct keyed origins produce different stacks"
    );

    let mut id_slots = vec![None; 27];
    id_slots[3] = Some(marker.clone());
    let id_outcome = harness.fill(&dungeon_by_id, ContainerSeed::Fixed(12_345), &mut id_slots);
    let unknown_fixed = harness.fill(&unknown_id, ContainerSeed::Fixed(1), &mut missing_slots);
    let unknown_keyed = harness.fill(
        &unknown_id,
        ContainerSeed::from_loot_seed(0, position, 1),
        &mut missing_slots,
    );
    let mut empty_slots = Vec::new();
    let empty_outcome = harness.fill(&dungeon_by_id, ContainerSeed::Fixed(1), &mut empty_slots);
    let mut tight_slots = vec![Some(marker.clone()), None];
    let tight_outcome = harness.fill(
        &dungeon_by_id,
        ContainerSeed::Fixed(12_345),
        &mut tight_slots,
    );
    assert!(
        matches!(id_outcome, Ok(ContainerLootOutcome::Filled))
            && slots_equal(&id_slots, &fixed_first)
            && matches!(unknown_fixed, Ok(ContainerLootOutcome::MissingTable))
            && matches!(unknown_keyed, Ok(ContainerLootOutcome::MissingTable))
            && matches!(empty_outcome, Ok(ContainerLootOutcome::Filled))
            && matches!(tight_outcome, Ok(ContainerLootOutcome::Filled))
            && ItemStack::exact_option(tight_slots[0].as_ref(), Some(&marker))
            && tight_slots[1].is_some(),
        "identifier lookup, unknown keyed id, empty slice, and overflow slots behave cleanly"
    );
}
