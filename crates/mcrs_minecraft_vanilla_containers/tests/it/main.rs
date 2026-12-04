use bevy_app::{App, FixedUpdate};
use bevy_ecs::prelude::*;
use bevy_ecs::schedule::{LogLevel, ScheduleBuildSettings, Schedules, SingleThreadedExecutor};
use bevy_math::{DVec3, Vec3};
use mcrs_minecraft_block::definition::Blocks;
use mcrs_minecraft_core::Direction;
use mcrs_minecraft_damage::Vitals;
use mcrs_minecraft_engine_block::UseItemOnRequest;
use mcrs_minecraft_engine_inventory_menu::{
    MenuButtons, MenuCommandsExt, MenuParts, MenuPlugin, MenuTitle, Menus,
};
use mcrs_minecraft_engine_item::{
    ItemCommandsExt, ItemPlugin, ItemSet, Selected, Slots, StackCommandsExt,
};
use mcrs_minecraft_engine_player::{ShiftKey, UnloadedClient};
use mcrs_minecraft_engine_registries as engine_registries;
use mcrs_minecraft_engine_world::entity::physics::Transform;
use mcrs_minecraft_engine_world::entity::player::Player;
use mcrs_minecraft_engine_world::game_pause::GamePause;
use mcrs_minecraft_engine_world::palette::{ChunkBlocks, SectionStates};
use mcrs_minecraft_engine_world::tick::TickSet;
use mcrs_minecraft_engine_world::world::dimension::{Dimension, DimensionTypeConfig, InDimension};
use mcrs_minecraft_engine_world::world::dimension_plugin::DimensionPlugin;
use mcrs_minecraft_engine_world::world::storage::section::SectionIndex;
use mcrs_minecraft_inventory_menu::MenuLayout;
use mcrs_minecraft_item_component::{Count, Kind};
use mcrs_minecraft_item_stack::ItemStack;
use mcrs_minecraft_menu_key::menu_keys::MenuType;
use mcrs_minecraft_pose::Pose;
use mcrs_minecraft_protocol::VarInt;
use mcrs_minecraft_protocol_game::Hand;
use mcrs_minecraft_text::Text;
use mcrs_minecraft_vanilla_containers::{
    ContainerCustomName, ContainerIndex, VanillaContainersPlugin,
};
use mcrs_minecraft_volume::SectionBlocksMut;
use mcrs_test_alloc::CountingAllocator;
use mcrs_voxel::{BlockPos, BlockStateId, LocalPos, SectionPos};

#[global_allocator]
static GLOBAL: CountingAllocator = CountingAllocator;

fn above(position: BlockPos) -> BlockPos {
    BlockPos::new(position.x, position.y + 1, position.z)
}

struct Harness {
    app: App,
    dimension: Entity,
    sequence: i32,
}

impl Harness {
    fn new() -> Self {
        let (blocks, _) = engine_registries::test_corpus();
        let mut app = App::new();
        app.insert_resource(blocks.clone())
            .insert_resource(engine_registries::test_item_table())
            .add_message::<UseItemOnRequest>()
            .add_plugins((
                ItemPlugin::default(),
                MenuPlugin,
                DimensionPlugin,
                VanillaContainersPlugin,
            ))
            .configure_sets(FixedUpdate, ItemSet.in_set(TickSet::Simulate));
        app.edit_schedule(FixedUpdate, |schedule| {
            schedule.set_build_settings(ScheduleBuildSettings {
                ambiguity_detection: LogLevel::Error,
                ..Default::default()
            });
        });
        app.finish();
        app.cleanup();
        for (_, schedule) in app.world_mut().resource_mut::<Schedules>().iter_mut() {
            schedule.set_executor(SingleThreadedExecutor::default());
        }
        let world = app.world_mut();
        let mut sections = SectionIndex::new();
        let spot = SectionPos::new(0, 0, 0);
        let section = world.spawn_empty().id();
        sections.insert(spot, section);
        let chunk = ChunkBlocks::new(SectionStates::homogeneous(BlockStateId::AIR));
        sections.land(spot, section, chunk, None, false);
        let dimension = world
            .spawn((Dimension, DimensionTypeConfig::new(-64, 384), sections))
            .id();
        Self {
            app,
            dimension,
            sequence: 0,
        }
    }

    fn put(&mut self, position: BlockPos, name: &str, properties: &[(&str, &str)]) {
        let blocks = self.app.world().resource::<Blocks>();
        let Some(entry) = blocks.block(&format!("minecraft:{name}")) else {
            return;
        };
        let mut state = entry.default_state_id;
        for (property, value) in properties {
            let Some(next) = entry.with_text(state, property, value) else {
                return;
            };
            state = next;
        }
        let world = self.app.world_mut();
        if let Some(mut index) = world.get_mut::<SectionIndex>(self.dimension)
            && let Some(mut section) = index.section_mut(SectionPos::from(position), None)
        {
            section.set(LocalPos::from(position), state);
        }
    }

    fn player(&mut self, origin: DVec3) -> Entity {
        let world = self.app.world_mut();
        let bundle = (
            Player,
            Pose::Standing,
            Transform::from_translation(origin),
            InDimension(self.dimension),
            Vitals::new(20.0),
            Slots::new(41),
            Selected(0),
        );
        let player = world.spawn(bundle).id();
        if let Some(parts) = MenuParts::new([player]) {
            world.commands().entity(player).open_menu(
                MenuLayout::INVENTORY,
                parts,
                MenuButtons::default(),
            );
            world.flush();
        }
        player
    }

    fn insert(&mut self, entity: Entity, bundle: impl Bundle) {
        self.app.world_mut().entity_mut(entity).insert(bundle);
    }

    fn get<T: Component>(&self, entity: Entity) -> Option<&T> {
        self.app.world().get::<T>(entity)
    }

    fn holder(&self, position: BlockPos) -> Option<Entity> {
        self.app
            .world()
            .resource::<ContainerIndex>()
            .get(self.dimension, position)
    }

    fn tick(&mut self) {
        self.app.world_mut().run_schedule(FixedUpdate);
    }

    fn open_with_hand(&mut self, entity: Entity, position: BlockPos, hand: Hand) -> Option<Entity> {
        self.sequence += 1;
        let request = UseItemOnRequest {
            entity,
            hand,
            block_pos: position,
            face: Direction::North,
            cursor: Vec3::splat(0.5),
            sequence: VarInt(self.sequence),
        };
        self.app.world_mut().write_message(request);
        self.tick();
        self.open_menu(entity)
    }

    fn open_at(&mut self, entity: Entity, position: BlockPos) -> Option<Entity> {
        self.open_with_hand(entity, position, Hand::Main)
    }

    fn assert_opens(
        &mut self,
        player: Entity,
        spot: BlockPos,
        expected: MenuType,
        message: &str,
    ) -> Entity {
        let menu = self.open_at(player, spot);
        let kind = menu.and_then(|entity| self.get::<MenuLayout>(entity)?.kind());
        assert_eq!(kind, Some(expected), "{message}");
        menu.unwrap_or(Entity::PLACEHOLDER)
    }

    fn assert_refused(&mut self, player: Entity, spot: BlockPos, message: &str) {
        assert_eq!(self.open_at(player, spot), None, "{message}");
    }

    fn open_menu(&self, player: Entity) -> Option<Entity> {
        let menus = self.get::<Menus>(player)?;
        let open = menus.open()?;
        (Some(open) != menus.iter().next()).then_some(open)
    }

    fn is_open(&self, player: Entity) -> bool {
        self.open_menu(player).is_some()
    }

    fn close(&mut self, player: Entity) {
        self.app.world_mut().commands().entity(player).close_menu();
        self.app.world_mut().flush();
    }
}

#[test]
fn single_chest_title_obstruction_guards_pause_and_zero_allocations() {
    use MenuType::Generic9x3;
    let mut harness = Harness::new();
    let chest = BlockPos::new(2, 4, 2);
    harness.put(chest, "chest", &[("facing", "north"), ("type", "single")]);
    let player = harness.player(DVec3::new(2.5, 4.0, 4.5));

    harness.assert_opens(player, chest, Generic9x3, "chest opens nine by three");
    harness.close(player);

    let holder = harness.holder(chest).unwrap();
    let title = Text::text("Treasury");
    harness.insert(holder, ContainerCustomName(title.clone()));
    let custom_menu = harness.assert_opens(player, chest, Generic9x3, "custom chest opens");
    let expected_title = MenuTitle(title);
    assert_eq!(
        harness.get::<MenuTitle>(custom_menu),
        Some(&expected_title),
        "custom title overrides default"
    );
    harness.tick();
    let before = mcrs_test_alloc::allocations();
    for _ in 0..5 {
        harness.tick();
    }
    let delta = mcrs_test_alloc::allocations() - before;
    assert_eq!(delta, 0, "steady viewing performs zero allocations");

    harness.app.world_mut().insert_resource(GamePause::Paused);
    harness.insert(player, Transform::from_xyz(11.6, 4.0, 2.5));
    harness.tick();
    assert!(harness.is_open(player), "paused tick defers range monitor");
    harness.app.world_mut().insert_resource(GamePause::Running);
    harness.insert(player, Transform::from_xyz(11.4, 4.0, 2.5));
    harness.tick();
    assert!(
        harness.is_open(player),
        "player inside survival view reach stays open"
    );
    harness.insert(player, Transform::from_xyz(11.6, 4.0, 2.5));
    harness.tick();
    assert!(
        !harness.is_open(player),
        "player beyond survival view reach closes menu"
    );
    harness.insert(player, Transform::from_xyz(2.5, 4.0, 4.5));
    assert_eq!(
        harness.open_with_hand(player, chest, Hand::Off),
        None,
        "off hand interaction skips container open"
    );

    harness.put(above(chest), "stone", &[]);
    harness.assert_refused(player, chest, "stone blocks chest opening");
    harness.put(above(chest), "glass", &[]);
    harness.assert_opens(player, chest, Generic9x3, "glass permits chest open");
    harness.put(above(chest), "stone", &[]);
    harness.tick();
    assert!(!harness.is_open(player), "live obstruction closes chest");
    harness.put(above(chest), "air", &[]);

    harness.insert(
        player,
        Vitals {
            death_time: Some(1),
            ..Vitals::new(0.0)
        },
    );
    harness.assert_refused(player, chest, "dead player cannot open chest");
    harness.insert(player, (Vitals::new(20.0), UnloadedClient::default()));
    harness.assert_refused(player, chest, "unloaded client cannot open");
    harness
        .app
        .world_mut()
        .entity_mut(player)
        .remove::<UnloadedClient>();

    let stack = ItemStack::new(Kind(1), Count::new(1).unwrap());
    harness
        .app
        .world_mut()
        .commands()
        .spawn_stack(stack)
        .put_at(player, 0);
    harness.app.world_mut().flush();
    harness.insert(player, ShiftKey(true));
    harness.assert_refused(player, chest, "sneak holding bypasses container open");
}

#[test]
fn double_chest_barrel_copper_redstone_and_shulker_obstruction() {
    use MenuType::{Generic3x3, Generic9x3, Generic9x6, Hopper, ShulkerBox};
    let mut harness = Harness::new();
    let player = harness.player(DVec3::new(3.5, 4.0, 2.5));
    let west = BlockPos::new(5, 4, 2);
    let east = BlockPos::new(6, 4, 2);
    harness.put(west, "chest", &[("facing", "north"), ("type", "left")]);
    harness.put(east, "chest", &[("facing", "north"), ("type", "right")]);

    let menu = harness.assert_opens(player, west, Generic9x6, "double opens nine by six");
    let holders = [
        harness.holder(east).unwrap(),
        harness.holder(west).unwrap(),
        player,
    ];
    let expected = MenuParts::new(holders);
    assert_eq!(
        harness.get::<MenuParts>(menu),
        expected.as_ref(),
        "double binds right then left"
    );
    harness.close(player);
    harness.put(above(east), "stone", &[]);
    harness.assert_refused(player, west, "either half obstruction refuses open");

    let cases = [
        ("barrel", Generic9x3),
        ("trapped_chest", Generic9x3),
        ("oxidized_copper_chest", Generic9x3),
        ("dispenser", Generic3x3),
        ("dropper", Generic3x3),
        ("hopper", Hopper),
    ];
    for (index, (block_name, expected_kind)) in cases.into_iter().enumerate() {
        let spot = BlockPos::new(i32::try_from(index).unwrap() + 1, 4, 1);
        harness.put(spot, block_name, &[]);
        harness.put(above(spot), "stone", &[]);
        if matches!(block_name, "oxidized_copper_chest" | "trapped_chest") {
            harness.assert_refused(player, spot, "chest variant obeys top obstruction");
            harness.put(above(spot), "air", &[]);
        }
        harness.assert_opens(player, spot, expected_kind, "container opens expected menu");
        harness.close(player);
    }

    let shulker = BlockPos::new(3, 4, 4);
    harness.put(shulker, "purple_shulker_box", &[("facing", "up")]);
    harness.put(above(shulker), "stone", &[]);
    harness.assert_refused(player, shulker, "solid facing block stops shulker");
    harness.put(above(shulker), "air", &[]);
    harness.assert_opens(player, shulker, ShulkerBox, "clear shulker opens menu");
}
