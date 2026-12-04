use bevy_app::{App, FixedUpdate, TaskPoolPlugin};
use bevy_ecs::component::{Component, Mutable};
use bevy_ecs::entity::Entity;
use bevy_ecs::message::Messages;
use bevy_ecs::query::With;
use bevy_ecs::schedule::{IntoScheduleConfigs, LogLevel, ScheduleBuildSettings};
use glam::DVec3;
use mcrs_engine_muxer::EntityEvent;
use mcrs_minecraft_damage::Vitals;
use mcrs_minecraft_engine_entity_motion::MotionState;
use mcrs_minecraft_engine_entity_motion_replication::{Appearance, EntityMotionReplicationPlugin};
use mcrs_minecraft_engine_physics::{
    EntityMotionPlugin, EntityPhysicsPlugin, MobPublish, PhysicsTables,
};
use mcrs_minecraft_engine_player::{PlayerFileState, PlayerSignal};
use mcrs_minecraft_engine_player_vitals::PlayerVitalsPlugin;
use mcrs_minecraft_engine_shared::{OutboundPlayerPacket, PacketPayload, PacketTarget, TileEvents};
use mcrs_minecraft_engine_world::birth_clock::BirthClock;
use mcrs_minecraft_engine_world::entity::physics::Transform;
use mcrs_minecraft_engine_world::entity::player::Player;
use mcrs_minecraft_engine_world::entity_ids::{CellEntityIds, EntityIdRange};
use mcrs_minecraft_engine_world::game_pause::GamePause;
use mcrs_minecraft_engine_world::palette::{ChunkBlocks, SectionStates};
use mcrs_minecraft_engine_world::session::{Owner, PlayerSession};
use mcrs_minecraft_engine_world::tick::TickSet;
use mcrs_minecraft_engine_world::world::dimension::{Dimension, DimensionTypeConfig};
use mcrs_minecraft_engine_world::world::dimension_plugin::DimensionPlugin;
use mcrs_minecraft_engine_world::world::storage::section::SectionIndex;
use mcrs_minecraft_entity::EntityTypeData;
use mcrs_minecraft_entity_key::EntityUuid;
use mcrs_minecraft_game_mode::{GameMode, PlayerGameMode};
use mcrs_minecraft_physics::{Tables, TestBlocks};
use mcrs_minecraft_replication::{MobReport, MobSignal, ReplicationData, SpawnLook};
use mcrs_minecraft_vanilla_experience::{
    ExperienceOrb, ExperiencePlugin, ExperienceTracker, SpawnXpOrb,
};
use mcrs_minecraft_vanilla_hunger::VanillaHungerPlugin;
use mcrs_minecraft_vanilla_item_entity::ItemEntityPlugin;
use mcrs_voxel::{BlockStateId, SectionPos};

fn setup_app() -> App {
    let blocks = TestBlocks::new();
    let mut ids = CellEntityIds::default();
    if let Some(range) = EntityIdRange::starting_at(2) {
        ids.add(range);
    }
    let mut app = App::new();
    app.add_plugins((
        TaskPoolPlugin::default(),
        DimensionPlugin,
        EntityMotionPlugin,
        EntityPhysicsPlugin,
        EntityMotionReplicationPlugin,
        PlayerVitalsPlugin,
        ExperiencePlugin,
    ))
    .configure_sets(FixedUpdate, MobPublish.in_set(TickSet::Project))
    .add_message::<PlayerSignal>()
    .insert_resource(ids)
    .insert_resource(PhysicsTables::new(Tables::new(blocks.table)))
    .init_resource::<BirthClock>()
    .init_resource::<GamePause>();
    let position = SectionPos::new(0, 0, 0);
    let section = app.world_mut().spawn_empty().id();
    let mut index = SectionIndex::new();
    index.insert(position, section);
    let air = ChunkBlocks::new(SectionStates::homogeneous(BlockStateId::AIR));
    index.land(position, section, air, None, false);
    app.world_mut()
        .spawn((Dimension, DimensionTypeConfig::new(-64, 384), index));
    app
}

fn spawn_player(app: &mut App, session: u64, depth_z: f64, mode: GameMode) -> Entity {
    let uuid = EntityUuid::from_u128(u128::from(session) + 100);
    app.world_mut()
        .spawn((
            Player,
            Owner(PlayerSession(session)),
            uuid,
            Transform::from_xyz(0.5, 0.0, depth_z),
            PlayerGameMode(mode),
        ))
        .id()
}

fn step(app: &mut App) {
    let next = app.world().resource::<BirthClock>().0 + 1;
    app.world_mut().insert_resource(BirthClock(next));
    app.world_mut().run_schedule(FixedUpdate);
}

fn check<T: Component>(app: &App, entity: Entity, predicate: impl FnOnce(&T) -> bool) -> bool {
    app.world().get::<T>(entity).is_some_and(predicate)
}

fn edit<T: Component<Mutability = Mutable>>(
    app: &mut App,
    entity: Entity,
    update: impl FnOnce(&mut T),
) {
    if let Some(mut entry) = app.world_mut().get_mut::<T>(entity) {
        update(&mut entry);
    }
}

fn orbs(app: &mut App) -> Vec<Entity> {
    app.world_mut()
        .query_filtered::<Entity, With<ExperienceOrb>>()
        .iter(app.world())
        .collect()
}

fn place_orb(app: &mut App, entity: Entity, position: DVec3) {
    edit::<MotionState>(app, entity, |motion| {
        motion.0.body.position = position;
        motion.0.body.velocity = DVec3::ZERO;
    });
}

fn spawn_orb(app: &mut App, point: DVec3, amount: i32) {
    app.world_mut().write_message(SpawnXpOrb::at(point, amount));
}

fn assert_packet(app: &mut App, session: u64, progress: f32, level: i32, total: i32) {
    let mut packets = app
        .world_mut()
        .resource_mut::<Messages<OutboundPlayerPacket>>();
    let matched = packets.drain().filter(|entry| {
        matches!(
            (&entry.target, &entry.data),
            (PacketTarget::SinglePlayer(target), PacketPayload::SetExperience(item))
                if target.0 == session
                    && (item.progress - progress).abs() < 1.0e-6
                    && item.level.0 == level
                    && item.total.0 == total
        )
    });
    assert_eq!(
        matched.count(),
        1,
        "player receives matching experience sync packet"
    );
}

#[test]
fn schedule_has_no_ambiguities() {
    let mut app = setup_app();
    app.add_plugins((VanillaHungerPlugin, ItemEntityPlugin));
    let settings = ScheduleBuildSettings {
        ambiguity_detection: LogLevel::Error,
        ..Default::default()
    };
    app.world_mut()
        .schedule_scope(FixedUpdate, |world, schedule| {
            schedule.set_build_settings(settings);
            assert!(
                schedule.initialize(world).is_ok(),
                "fixed update schedule initializes cleanly"
            );
        });
}

#[test]
fn orb_split_merge_and_despawn() {
    let split_ok = mcrs_minecraft_vanilla_experience::split_experience_amount(10).eq([7, 3]);
    let mut app = setup_app();
    let active = spawn_player(&mut app, 2, 3.0, GameMode::Survival);
    spawn_orb(&mut app, DVec3::new(0.5, 2.0, 20.0), 10);
    step(&mut app);
    assert_packet(&mut app, 2, 0.0, 0, 0);
    let entities = orbs(&mut app);
    let has_entry = |value| {
        let entry = mcrs_minecraft_vanilla_experience::orb_value_entry(value);
        entities.iter().any(|entity| {
            check::<Appearance>(&app, *entity, |look| {
                look.kind == &EntityTypeData::EXPERIENCE_ORB
                    && matches!(&look.look, SpawnLook::Custom { entries, .. } if entries.contains(&entry))
            })
        })
    };
    assert!(
        split_ok
            && check::<PlayerFileState>(&app, active, |s| s.xp_seed != 0)
            && entities.len() == 2
            && has_entry(3)
            && has_entry(7),
        "split helper initial seed and spawned orbs publish expected values"
    );
    for entity in orbs(&mut app) {
        app.world_mut().despawn(entity);
    }
    for z in [12.5, 12.6] {
        spawn_orb(&mut app, DVec3::new(4.5, 4.0, z), 3);
    }
    step(&mut app);
    for (index, entity) in orbs(&mut app).into_iter().enumerate() {
        let position = DVec3::new(4.5, 4.0, 12.5 + index as f64 * 0.1);
        place_orb(&mut app, entity, position);
        edit::<ExperienceOrb>(&mut app, entity, |orb| {
            orb.merge_group = 11;
            orb.tick_count = 20;
            orb.age = if index == 0 { 50 } else { 12 };
        });
    }
    step(&mut app);
    let merged = orbs(&mut app);
    assert!(
        merged.len() == 1
            && check::<ExperienceOrb>(&app, merged[0], |o| o.count == 2 && o.age == 13),
        "merged orb accumulates count and keeps lesser age"
    );
    for entity in orbs(&mut app) {
        app.world_mut().despawn(entity);
    }
    let coordinates = [3.5, 5.5, 40.5];
    for coordinate_x in coordinates {
        spawn_orb(&mut app, DVec3::new(coordinate_x, 5.0, 0.5), 1);
    }
    step(&mut app);
    for (entity, coordinate_x) in orbs(&mut app).into_iter().zip(coordinates) {
        place_orb(&mut app, entity, DVec3::new(coordinate_x, 5.0, 0.5));
    }
    step(&mut app);
    let mut moved = orbs(&mut app);
    moved.sort_by_key(|e| {
        app.world()
            .get::<MotionState>(*e)
            .map_or(0, |m| m.0.body.position.x as i32)
    });
    let [aging, void_orb, unloaded] = [moved[0], moved[1], moved[2]];
    edit::<ExperienceOrb>(&mut app, aging, |orb| orb.age = 5998);
    place_orb(&mut app, void_orb, DVec3::new(5.5, -130.0, 0.5));
    let unloaded_ok = check::<ExperienceOrb>(&app, unloaded, |o| o.age == 0);
    step(&mut app);
    let before_limit = app.world().get::<ExperienceOrb>(void_orb).is_none()
        && app.world().get::<ExperienceOrb>(aging).is_some();
    step(&mut app);
    assert!(
        unloaded_ok && before_limit && app.world().get::<ExperienceOrb>(aging).is_none(),
        "unloaded void and lifetime despawn rules match"
    );
}

#[test]
fn attraction_pause_dead_player_pickup_and_sync() {
    let mut app = setup_app();
    let _spectator = spawn_player(&mut app, 1, 6.0, GameMode::Spectator);
    let zero_health = spawn_player(&mut app, 3, 5.5, GameMode::Survival);
    edit::<Vitals>(&mut app, zero_health, |v| v.health = 0.0);
    let active = spawn_player(&mut app, 2, 3.0, GameMode::Survival);
    spawn_orb(&mut app, DVec3::new(0.5, 0.1, 7.0), 7);
    step(&mut app);
    assert_packet(&mut app, 2, 0.0, 0, 0);
    let orb = orbs(&mut app)[0];
    let cleared_dead = check::<ExperienceOrb>(&app, orb, |o| o.following_player.is_none());
    edit::<Transform>(&mut app, zero_health, |t| t.translation.z = 1.0);
    step(&mut app);
    let target_id = app.world().get::<EntityUuid>(active).copied();
    let followed_live = check::<ExperienceOrb>(&app, orb, |o| o.following_player == target_id);
    edit::<Vitals>(&mut app, active, |v| {
        v.health = 0.0;
        v.death_time = Some(0);
    });
    step(&mut app);
    assert!(
        cleared_dead
            && followed_live
            && check::<ExperienceOrb>(&app, orb, |o| o.following_player.is_none()),
        "attraction skips dead targets and clears followed player on death"
    );
    edit::<Vitals>(&mut app, active, |v| *v = Vitals::new(20.0));
    edit::<ExperienceOrb>(&mut app, orb, |o| o.count = 2);
    place_orb(&mut app, orb, DVec3::new(0.5, 0.1, 3.0));
    let paused_age = app.world().get::<ExperienceOrb>(orb).map_or(-1, |o| o.age);
    app.world_mut().insert_resource(GamePause::Paused);
    step(&mut app);
    let paused_ok = check::<ExperienceOrb>(&app, orb, |o| o.age == paused_age && o.count == 2);
    app.world_mut().insert_resource(GamePause::Running);
    step(&mut app);
    let delay_two = check::<ExperienceTracker>(&app, active, |t| t.take_delay == 2);
    assert_packet(&mut app, 2, 0.0, 1, 7);
    step(&mut app);
    let delay_one = check::<ExperienceTracker>(&app, active, |t| t.take_delay == 1);
    app.world_mut().resource_mut::<TileEvents>().take();
    step(&mut app);
    let taken = app.world_mut().resource_mut::<TileEvents>().take();
    let events = || taken.tiles.iter().flat_map(|tile| &tile.events);
    let took = events().any(|item| {
        matches!(
            item.event,
            EntityEvent::Data(ReplicationData::Mob(MobReport::Signal(
                MobSignal::Taken { .. }
            )))
        )
    });
    let despawned = events().any(|item| matches!(item.event, EntityEvent::Despawn));
    assert!(
        paused_ok && delay_two && delay_one && took && despawned,
        "pause delay pickup and taken event match"
    );
    assert_packet(&mut app, 2, 7.0 / 9.0, 1, 14);
    spawn_orb(&mut app, DVec3::new(0.5, 0.5, 3.0), 2);
    step(&mut app);
    step(&mut app);
    assert_packet(&mut app, 2, 8.0 / 9.0, 1, 15);
    step(&mut app);
    step(&mut app);
    assert_packet(&mut app, 2, 0.0, 2, 16);
    edit::<ExperienceTracker>(&mut app, zero_health, |t| t.take_delay = 2);
    spawn_orb(&mut app, DVec3::new(0.5, 0.5, 1.0), 5);
    step(&mut app);
    assert!(
        check::<ExperienceTracker>(&app, zero_health, |t| t.take_delay == 2)
            && check::<PlayerFileState>(&app, zero_health, |s| s.xp_total == 0),
        "dead player neither ticks take delay nor collects experience orbs"
    );
}

#[test]
fn spawn_pre_merges_into_matching_existing_orb() {
    let mut app = setup_app();
    let origin = DVec3::new(8.5, 4.0, 8.5);
    for index in 0..40 {
        let position = DVec3::new(
            0.5 + f64::from(index % 8) * 2.0,
            2.0 + f64::from(index / 8) * 2.0,
            0.5,
        );
        spawn_orb(&mut app, position, 3);
    }
    step(&mut app);
    for (group, entity) in orbs(&mut app).into_iter().enumerate() {
        place_orb(&mut app, entity, origin);
        edit::<ExperienceOrb>(&mut app, entity, |orb| {
            orb.merge_group = group as u8;
            orb.age = 500;
            orb.tick_count = 5;
        });
    }
    spawn_orb(&mut app, origin, 3);
    step(&mut app);
    let after = orbs(&mut app);
    let merged_one = after
        .iter()
        .filter(|entity| check::<ExperienceOrb>(&app, **entity, |o| o.count == 2 && o.age == 1))
        .count();
    assert!(
        after.len() == 40 && merged_one == 1,
        "spawn pre-merges into matching group and resets age"
    );
}
