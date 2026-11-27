use bevy_app::{App, FixedUpdate};
use bevy_ecs::message::{Message, MessageReader, MessageWriter, Messages};
use bevy_ecs::prelude::{Entity, IntoScheduleConfigs};
use bevy_ecs::schedule::{LogLevel, ScheduleBuildSettings};
use bevy_ecs::system::SystemState;
use glam::{DVec3, Vec3};
use mcrs_minecraft_block::block_keys::Block;
use mcrs_minecraft_block::definition::Blocks;
use mcrs_minecraft_core::Direction;
use mcrs_minecraft_dimension::{Dimension as DimensionKey, DimensionType, dimension_keys};
use mcrs_minecraft_engine_block::{BlockSimulationSet, UseItemOnRequest};
use mcrs_minecraft_engine_item::{ItemPlugin, Selected, Slots, StackCommandsExt};
use mcrs_minecraft_engine_player::{Ints, PlayerFileState, ShiftKey};
use mcrs_minecraft_engine_shared::{OutboundPlayerPacket, PacketPayload};
use mcrs_minecraft_engine_world::block_update::{self, BlockPlaced, BlockSetRequest};
use mcrs_minecraft_engine_world::entity::physics::{Rotation, Transform};
use mcrs_minecraft_engine_world::entity::player::Player;
use mcrs_minecraft_engine_world::palette;
use mcrs_minecraft_engine_world::session::{Owner, PlayerSession};
use mcrs_minecraft_engine_world::tick::TickSet;
use mcrs_minecraft_engine_world::voxel_update::{self, CellBlockWrite};
use mcrs_minecraft_engine_world::world::dimension::{
    Dimension, DimensionTypeConfig, DimensionTypeId, InDimension,
};
use mcrs_minecraft_engine_world::world::dimension_plugin::DimensionPlugin;
use mcrs_minecraft_engine_world::world::storage::section::SectionIndex;
use mcrs_minecraft_engine_world::world::storage::view::{WorldView, WorldViewMut};
use mcrs_minecraft_game_mode::{GameMode, PlayerGameMode};
use mcrs_minecraft_game_registries::registry_load;
use mcrs_minecraft_item::Items;
use mcrs_minecraft_item_component::{Count, Kind};
use mcrs_minecraft_pose::Pose;
use mcrs_minecraft_protocol::VarInt;
use mcrs_minecraft_protocol_game::Hand;
use mcrs_minecraft_registries::CurrentRegistries;
use mcrs_minecraft_resource::{ResourceKey, ResourceKeyBuf};
use mcrs_minecraft_text::{RawText, Text};
use mcrs_minecraft_vanilla_beds::{BedBlockTable, BedExplosionRequest, VanillaBedsPlugin};
use mcrs_minecraft_volume::{BlockVolume, BlockVolumeMut};
use mcrs_voxel::{BlockPos, BlockStateId, SectionPos};

fn apply_writes(
    mut requests: MessageReader<BlockSetRequest>,
    mut world: WorldViewMut,
    mut placed: MessageWriter<BlockPlaced>,
) {
    for request in requests.read() {
        let cell = CellBlockWrite {
            pos: request.pos,
            new_state: request.new_state,
            flags: request.flags,
            recursion_left: request.recursion_left,
        };
        voxel_update::apply_write(&mut world, &mut placed, request.dimension, cell);
    }
}

struct Harness {
    app: App,
    dimension: Entity,
    sequence: i32,
}

impl Harness {
    fn new(key: ResourceKey<'static, DimensionKey>) -> Result<Self, String> {
        let mut app = App::new();
        app.add_plugins((DimensionPlugin, ItemPlugin::default(), VanillaBedsPlugin));
        let strict = ScheduleBuildSettings {
            ambiguity_detection: LogLevel::Error,
            ..Default::default()
        };
        app.edit_schedule(FixedUpdate, |schedule| {
            schedule.set_build_settings(strict.clone());
        });
        app.add_systems(
            FixedUpdate,
            apply_writes
                .in_set(BlockSimulationSet)
                .in_set(TickSet::WorldWrite),
        );
        let registries = registry_load::test_registries().clone();
        let (blocks, items) = mcrs_minecraft_engine_registries::test_corpus();
        let dimension_type = registries
            .entries::<DimensionType>()
            .and_then(|types| types.by_name(key.location()))
            .ok_or("dimension type missing")?;
        app.insert_resource(CurrentRegistries::new(registries))
            .insert_resource(blocks.clone())
            .insert_resource(items.clone());
        let world = app.world_mut();
        let chunk = world.spawn_empty().id();
        let section = SectionPos::new(0, 4, 0);
        let mut index = SectionIndex::new();
        index.insert(section, chunk);
        index.land(section, chunk, palette::air_section(), None, false);
        let dimension = world
            .spawn((Dimension, ResourceKeyBuf::from(key)))
            .insert((DimensionTypeId(dimension_type), index))
            .insert(DimensionTypeConfig::new(-64, 384))
            .id();
        let mut harness = Self {
            app,
            dimension,
            sequence: 0,
        };
        harness.tick(1);
        Ok(harness)
    }

    fn tick(&mut self, count: usize) {
        for _ in 0..count {
            self.app.world_mut().run_schedule(FixedUpdate);
        }
    }

    fn drain<M: Message>(&mut self) -> Vec<M> {
        let mut messages = self.app.world_mut().resource_mut::<Messages<M>>();
        messages.drain().collect()
    }

    fn player(&mut self, session: u64, position_x: f64, position_z: f64, mode: GameMode) -> Entity {
        let point = DVec3::new(position_x, 65.0, position_z);
        let transform = Transform::from_translation(point).with_rotation(Rotation::new(180.0, 0.0));
        let owner = (Player, Owner(PlayerSession(session)));
        let placed = (InDimension(self.dimension), transform);
        let state = (Pose::Standing, PlayerGameMode(mode));
        let hands = (ShiftKey(false), Slots::new(9));
        let world = self.app.world_mut();
        world
            .spawn((owner, placed))
            .insert((state, hands))
            .insert(Selected(0))
            .id()
    }

    fn set(&mut self, position: BlockPos, state: BlockStateId) -> Result<(), String> {
        let world = self.app.world_mut();
        let mut access: SystemState<WorldViewMut<'_, '_>> = SystemState::new(world);
        let mut view = access
            .get_mut(world)
            .map_err(|error| format!("{error:?}"))?;
        let mut entry = view.get_mut(self.dimension).ok_or("dimension missing")?;
        let _ = entry
            .set_block(position, state)
            .map_err(|error| format!("{error:?}"))?;
        Ok(())
    }

    fn get(&mut self, position: BlockPos) -> Result<BlockStateId, String> {
        let mut access: SystemState<WorldView<'_, '_>> = SystemState::new(self.app.world_mut());
        let world = access
            .get(self.app.world())
            .map_err(|error| format!("{error:?}"))?;
        let dimension = world.get(self.dimension).ok_or("dimension missing")?;
        Ok(dimension.block(position).unwrap_or(BlockStateId::AIR))
    }

    fn is_bed(&mut self, position: BlockPos) -> Result<bool, String> {
        let state = self.get(position)?;
        let table = self.app.world().resource::<BedBlockTable>();
        Ok(table.get(state).is_some())
    }

    fn place_bed(
        &mut self,
        bed: Block,
        pair: (BlockPos, BlockPos),
        occupied: &str,
    ) -> Result<(), String> {
        let blocks = self.app.world().resource::<Blocks>();
        let entry = blocks.entry(bed.id()).ok_or("bed block missing")?;
        let state = |part| {
            let base = entry.with_text(entry.default_state_id, "part", part)?;
            let faced = entry.with_text(base, "facing", "north")?;
            entry.with_text(faced, "occupied", occupied)
        };
        let (foot, head) = (
            state("foot").ok_or("foot state missing")?,
            state("head").ok_or("head state missing")?,
        );
        self.set(pair.0, foot)?;
        self.set(pair.1, head)
    }

    fn click(&mut self, entity: Entity, position: BlockPos) {
        self.sequence += 1;
        let request = UseItemOnRequest {
            entity,
            hand: Hand::Main,
            block_pos: position,
            face: Direction::Up,
            cursor: Vec3::splat(0.5),
            sequence: VarInt(self.sequence),
        };
        self.app.world_mut().write_message(request);
        self.tick(1);
    }

    fn spawn_chat(&mut self) -> Result<bool, String> {
        let text: Text = Text::translate("block.minecraft.set_spawn", Vec::new());
        let raw = RawText::from_text(&text).map_err(|error| format!("{error:?}"))?;
        let bytes = raw.as_bytes();
        let packets = self.drain::<OutboundPlayerPacket>();
        Ok(packets.into_iter().any(|packet| match packet.data {
            PacketPayload::SystemChat(chat) => !chat.overlay && chat.content.as_bytes() == bytes,
            _ => false,
        }))
    }

    fn respawn(&self, player: Entity) -> Option<Ints<3>> {
        let file = self.app.world().get::<PlayerFileState>(player)?;
        file.respawn.as_ref().map(|entry| entry.pos)
    }
}

#[test]
fn overworld_placement_break_spawn_and_straw_bed() -> Result<(), String> {
    let mut harness = Harness::new(dimension_keys::OVERWORLD)?;
    let blocks = harness.app.world().resource::<Blocks>();
    let stone = blocks.default_state_of(Block::Stone.id());
    let (floor_one, floor_two) = (BlockPos::new(2, 64, 4), BlockPos::new(5, 64, 4));
    let (foot_one, head_one) = (BlockPos::new(2, 65, 4), BlockPos::new(2, 65, 3));
    let (foot_two, head_two) = (BlockPos::new(5, 65, 4), BlockPos::new(5, 65, 3));
    let (straw_foot, straw_head) = (BlockPos::new(4, 65, 4), BlockPos::new(4, 65, 3));
    harness.set(floor_one, stone)?;
    harness.set(floor_two, stone)?;
    let player = harness.player(1, 2.5, 6.0, GameMode::Survival);
    let items = harness.app.world().resource::<Items>();
    let item = items.id_of("minecraft:red_bed").ok_or("red bed missing")?;
    let count = Count::new(2).ok_or("count must be positive")?;
    let world = harness.app.world_mut();
    let stack = world.spawn((Kind(item.number()), count)).id();
    world.commands().entity(stack).put_at(player, 0);
    world.flush();
    harness.click(player, floor_one);
    let count_of = |app: &App| app.world().get::<Count>(stack).copied().map(Count::get);
    let placed_ok =
        harness.is_bed(foot_one)? && harness.is_bed(head_one)? && count_of(&harness.app) == Some(1);
    let remove = block_update::remove_block(harness.dimension, foot_one);
    harness.app.world_mut().write_message(remove);
    harness.tick(2);
    harness.set(head_two, stone)?;
    harness.click(player, floor_two);
    let break_ok = harness.get(head_one)? == BlockStateId::AIR
        && harness.get(foot_two)? == BlockStateId::AIR
        && count_of(&harness.app) == Some(1);
    assert!(
        placed_ok && break_ok,
        "placement, break, and obstruction match"
    );

    let expected = Some(Ints([2, 65, 3]));
    harness.place_bed(Block::RedBed, (foot_one, head_one), "true")?;
    harness.place_bed(Block::StrawBed, (straw_foot, straw_head), "false")?;
    harness.click(player, head_one);
    let occupied_ok = harness.respawn(player).is_none();
    harness.place_bed(Block::RedBed, (foot_one, head_one), "false")?;
    harness.click(player, straw_head);
    let straw_before = harness.respawn(player).is_none() && !harness.spawn_chat()?;
    harness.click(player, head_one);
    let first_set = harness.respawn(player) == expected && harness.spawn_chat()?;
    harness.click(player, head_one);
    let repeat_silent = !harness.spawn_chat()?;
    harness.click(player, straw_head);
    let spawn_ok = occupied_ok
        && straw_before
        && first_set
        && repeat_silent
        && harness.respawn(player) == expected;
    assert!(spawn_ok, "occupied, straw, and daytime respawn rules hold");
    Ok(())
}

#[test]
fn nether_and_end_bed_explosion() -> Result<(), String> {
    let (foot, head) = (BlockPos::new(2, 65, 4), BlockPos::new(2, 65, 3));
    for key in [dimension_keys::THE_NETHER, dimension_keys::THE_END] {
        let mut harness = Harness::new(key)?;
        let player = harness.player(1, 2.5, 5.0, GameMode::Survival);
        let spectator = harness.player(2, 2.5, 5.0, GameMode::Spectator);
        harness.place_bed(Block::RedBed, (foot, head), "false")?;
        harness.click(spectator, foot);
        let spectator_blocked = harness.is_bed(foot)?;
        harness.click(player, foot);
        let cleared =
            harness.get(foot)? == BlockStateId::AIR && harness.get(head)? == BlockStateId::AIR;
        let explosions = harness.drain::<BedExplosionRequest>();
        let item = explosions.first().ok_or("missing explosion request")?;
        let valid = spectator_blocked
            && cleared
            && explosions.len() == 1
            && item.dimension == harness.dimension
            && item.center.abs_diff_eq(DVec3::new(2.5, 65.5, 3.5), 1e-6)
            && (item.power - 5.0).abs() < 1e-6
            && item.fire;
        assert!(valid, "nether and end bed explosion rules match");
    }
    Ok(())
}
