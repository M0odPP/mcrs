use bevy_app::{App, FixedUpdate};
use bevy_ecs::entity::Entity;
use bevy_ecs::message::{MessageReader, Messages};
use bevy_ecs::query::With;
use bevy_ecs::schedule::{
    IntoScheduleConfigs, LogLevel, ScheduleBuildSettings, Schedules, SingleThreadedExecutor,
};
use bevy_ecs::system::Query;
use bevy_tasks::{ComputeTaskPool, TaskPool};
use glam::DVec3;
use mcrs_minecraft_block::block_keys::Block;
use mcrs_minecraft_block::definition::Blocks;
use mcrs_minecraft_damage::{HitRecord, Vitals};
use mcrs_minecraft_engine_block::BlockSimulationSet;
use mcrs_minecraft_engine_physics::PhysicsTables;
use mcrs_minecraft_engine_shared::{
    OutboundPlayerPacket, PacketPayload, PacketTarget, PlayerFlying,
};
use mcrs_minecraft_engine_world::birth_clock::BirthClock;
use mcrs_minecraft_engine_world::block_update::BlockSetRequest;
use mcrs_minecraft_engine_world::entity::physics::Transform;
use mcrs_minecraft_engine_world::entity::player::Player;
use mcrs_minecraft_engine_world::game_pause::GamePause;
use mcrs_minecraft_engine_world::palette;
use mcrs_minecraft_engine_world::session::{Owner, PlayerSession};
use mcrs_minecraft_engine_world::world::dimension::{Dimension, DimensionTypeConfig, InDimension};
use mcrs_minecraft_engine_world::world::dimension_plugin::DimensionPlugin;
use mcrs_minecraft_engine_world::world::storage::section::SectionIndex;
use mcrs_minecraft_entity_key::EntityUuid;
use mcrs_minecraft_explosions::BlockInteraction;
use mcrs_minecraft_game_mode::{GameMode, PlayerGameMode};
use mcrs_minecraft_physics::Tables;
use mcrs_minecraft_pose::Pose;
use mcrs_minecraft_protocol_game::clientbound::ClientboundExplode;
use mcrs_minecraft_registries::CurrentRegistries;
use mcrs_minecraft_vanilla_explosions::{ExplodedBlock, ExplosionRequest, VanillaExplosionsPlugin};
use mcrs_minecraft_volume::{PalettedSection, SectionBlocks, SectionBlocksMut};
use mcrs_test_alloc::CountingAllocator;
use mcrs_voxel::{BlockPos, BlockStateId, SectionPos};

#[global_allocator]
static GLOBAL: CountingAllocator = CountingAllocator;

fn apply_block_sets(
    mut sets: MessageReader<BlockSetRequest>,
    mut indexes: Query<&mut SectionIndex, With<Dimension>>,
) {
    for request in sets.read() {
        if let Ok(mut index) = indexes.get_mut(request.dimension)
            && let Some(mut section) = index.section_mut(request.pos.into(), None)
        {
            section.set(request.pos.into(), request.new_state);
        }
    }
}

struct TestWorld {
    app: App,
    dimension: Entity,
    blocks: &'static Blocks,
}

impl TestWorld {
    fn new() -> Option<Self> {
        ComputeTaskPool::get_or_init(TaskPool::default);
        let (blocks, _) = mcrs_minecraft_engine_registries::test_corpus();
        let registries = mcrs_minecraft_game_registries::registry_load::test_registries();
        let table =
            mcrs_minecraft_collision_table::collision_table(blocks, &registries.tags::<Block>()?);
        let mut app = App::new();
        app.edit_schedule(FixedUpdate, |schedule| {
            schedule.set_executor(SingleThreadedExecutor::default());
            schedule.set_build_settings(ScheduleBuildSettings {
                ambiguity_detection: LogLevel::Error,
                ..Default::default()
            });
        });
        app.add_plugins((DimensionPlugin, VanillaExplosionsPlugin))
            .insert_resource(blocks.clone())
            .insert_resource(CurrentRegistries::new(registries.clone()))
            .insert_resource(PhysicsTables::new(Tables::new(table)))
            .add_systems(FixedUpdate, apply_block_sets.in_set(BlockSimulationSet));
        let section = app.world_mut().spawn_empty().id();
        let mut index = SectionIndex::new();
        let origin = SectionPos::new(0, 0, 0);
        index.insert(origin, section);
        index.land(origin, section, palette::air_section(), None, false);
        let dimension = app
            .world_mut()
            .spawn((Dimension, DimensionTypeConfig::new(0, 32), index))
            .id();
        Some(Self {
            app,
            dimension,
            blocks,
        })
    }

    fn state(&self, name: &str) -> Option<BlockStateId> {
        self.blocks.default_state(&format!("minecraft:{name}"))
    }

    fn set(&mut self, x: i32, y: i32, z: i32, name: &str) -> Option<()> {
        let state = self.state(name)?;
        let position = BlockPos::new(x, y, z);
        let mut index = self
            .app
            .world_mut()
            .get_mut::<SectionIndex>(self.dimension)?;
        index
            .section_mut(position.into(), None)?
            .set(position.into(), state);
        Some(())
    }

    fn block(&self, x: i32, y: i32, z: i32) -> Option<BlockStateId> {
        let position = BlockPos::new(x, y, z);
        let chunk = self
            .app
            .world()
            .get::<SectionIndex>(self.dimension)?
            .blocks(position.into())?;
        Some(PalettedSection(&chunk.0.0).get(position.into()))
    }

    fn player(&mut self, session_id: u64, position: DVec3, vitals: Vitals) -> Entity {
        let bundle = (
            Player,
            EntityUuid::from_u128(u128::from(session_id)),
            Owner(PlayerSession(session_id)),
            Transform::from_translation(position),
            InDimension(self.dimension),
            PlayerGameMode(GameMode::Survival),
            PlayerFlying(false),
            Pose::Standing,
            vitals,
            HitRecord::default(),
        );
        self.app.world_mut().spawn(bundle).id()
    }

    fn health(&self, entity: Entity) -> Option<f32> {
        Some(self.app.world().get::<Vitals>(entity)?.health)
    }

    fn packet(&self, session_id: u64) -> Option<&ClientboundExplode> {
        self.app
            .world()
            .resource::<Messages<OutboundPlayerPacket>>()
            .iter_current_update_messages()
            .find_map(|packet| match (&packet.target, &packet.data) {
                (PacketTarget::SinglePlayer(session), PacketPayload::Explode(explode))
                    if *session == PlayerSession(session_id) =>
                {
                    Some(explode)
                }
                _ => None,
            })
    }

    fn tick(&mut self) {
        self.app.update();
        self.app.world_mut().resource_mut::<BirthClock>().0 += 1;
        self.app.world_mut().run_schedule(FixedUpdate);
    }

    fn explode(&mut self, request: ExplosionRequest) {
        self.app.world_mut().write_message(request);
        self.tick();
    }
}

#[test]
fn idle_tick_and_paused_game_skip_explosion_systems_without_ambiguity() {
    let mut world = TestWorld::new().unwrap();
    world.tick();
    let runs = |app: &App| -> Vec<_> {
        let fixed = app
            .world()
            .resource::<Schedules>()
            .get(FixedUpdate)
            .unwrap();
        fixed
            .systems()
            .unwrap()
            .filter(|(_, system)| system.name().contains("vanilla_explosions"))
            .map(|(_, system)| system.get_last_run())
            .collect()
    };
    let before = runs(&world.app);
    let allocations_before = mcrs_test_alloc::allocations();
    world.app.world_mut().run_schedule(FixedUpdate);
    let zero_allocations = mcrs_test_alloc::allocations() == allocations_before;
    assert!(
        !before.is_empty() && zero_allocations && runs(&world.app) == before,
        "idle skips explosion systems with zero allocations"
    );
    world.set(8, 8, 9, "stone").unwrap();
    world.app.insert_resource(GamePause::Paused);
    world.explode(ExplosionRequest::new(
        DVec3::splat(8.5),
        4.0,
        BlockInteraction::Destroy,
    ));
    assert!(
        world.block(8, 8, 9) == world.state("stone"),
        "paused game skips explosions"
    );
}

#[test]
fn blast_resistance_protects_obsidian_and_water_blocks() {
    let mut world = TestWorld::new().unwrap();
    for (position, name) in [
        (BlockPos::new(8, 8, 9), "stone"),
        (BlockPos::new(8, 8, 7), "dirt"),
        (BlockPos::new(8, 12, 8), "dirt"),
        (BlockPos::new(10, 8, 8), "obsidian"),
        (BlockPos::new(11, 8, 8), "stone"),
        (BlockPos::new(7, 8, 8), "water"),
        (BlockPos::new(6, 8, 8), "stone"),
    ] {
        world.set(position.x, position.y, position.z, name).unwrap();
    }
    for x in 6..=10 {
        for z in 6..=10 {
            world.set(x, 7, z, "obsidian").unwrap();
        }
    }
    let mut keep_fire = ExplosionRequest::new(DVec3::splat(8.5), 4.0, BlockInteraction::None);
    keep_fire.fire = true;
    world.explode(keep_fire);
    let fire = world.state("fire");
    let has_fire =
        |scene: &TestWorld| (6..=10).any(|x| (6..=10).any(|z| scene.block(x, 8, z) == fire));
    assert!(
        world.block(8, 8, 9) == world.state("stone") && has_fire(&world),
        "keep mode preserves stone and ignites floor"
    );
    let mut request = ExplosionRequest::new(DVec3::splat(8.5), 4.0, BlockInteraction::Destroy);
    request.fire = true;
    world.explode(request);
    let air = Some(BlockStateId::AIR);
    let stone = world.state("stone");
    let checks = [
        world.block(8, 8, 9) == air && world.block(8, 8, 7) == air,
        world.block(8, 12, 8) == air && has_fire(&world),
        world.block(10, 8, 8) == world.state("obsidian")
            && world.block(7, 8, 8) == world.state("water"),
        world.block(11, 8, 8) == stone && world.block(6, 8, 8) == stone,
    ];
    assert!(
        checks == [true; 4],
        "blast resistance shielding air reach and fire match"
    );
    let drops: Vec<_> = world
        .app
        .world()
        .resource::<Messages<ExplodedBlock>>()
        .iter_current_update_messages()
        .map(|drop| drop.position)
        .collect();
    let has_drop = |x, z| drops.contains(&BlockPos::new(x, 8, z));
    assert!(
        has_drop(8, 9) && has_drop(8, 7) && !has_drop(10, 8) && !has_drop(7, 8),
        "exploded block messages match destroyed blocks"
    );
}

#[test]
fn entity_exposure_falloff_damage_knockback_dead_skip_and_explode_packet() {
    let mut world = TestWorld::new().unwrap();
    for offset_y in -1..=2 {
        for offset_z in -1..=1 {
            world
                .set(7, 8 + offset_y, 8 + offset_z, "obsidian")
                .unwrap();
        }
    }
    let near = world.player(1, DVec3::new(10.5, 8.0, 8.5), Vitals::new(20.0));
    let far = world.player(2, DVec3::new(13.5, 8.0, 8.5), Vitals::new(20.0));
    let occluded = world.player(3, DVec3::new(6.0, 8.0, 8.5), Vitals::new(20.0));
    let remote = world.player(4, DVec3::new(80.5, 8.0, 8.5), Vitals::new(20.0));
    let mut dead_vitals = Vitals::new(0.0);
    dead_vitals.death_time = Some(1);
    let dead = world.player(5, DVec3::new(10.5, 8.0, 8.5), dead_vitals);
    world.explode(ExplosionRequest::new(
        DVec3::splat(8.5),
        4.0,
        BlockInteraction::Destroy,
    ));
    let near_health = world.health(near).unwrap();
    let far_health = world.health(far).unwrap();
    let explode = world.packet(1).unwrap();
    let checks = [
        near_health < far_health && far_health < 20.0,
        world.health(occluded) == Some(19.0) && world.health(remote) == Some(20.0),
        world.health(dead) == Some(0.0),
        explode.player_knockback.unwrap().x > 0.0,
        explode.explosion_sound.is_some() && explode.explosion_particle.is_some(),
        world.packet(3).unwrap().player_knockback.is_none()
            && world.packet(5).unwrap().player_knockback.is_none()
            && world.packet(4).is_none(),
    ];
    assert!(
        checks == [true; 6],
        "exposure damage knockback dead skip and packets match"
    );
    let mut silent = ExplosionRequest::new(DVec3::splat(8.5), 4.0, BlockInteraction::None);
    silent.silent = true;
    world.explode(silent);
    let packet = world.packet(2).unwrap();
    assert!(
        packet.explosion_sound.is_none() && packet.player_knockback.is_some(),
        "silent blast omits sound and pushes"
    );
}
