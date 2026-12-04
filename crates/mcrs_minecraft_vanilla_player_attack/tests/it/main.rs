use bevy_app::{App, FixedUpdate};
use bevy_ecs::entity::Entity;
use bevy_ecs::resource::Resource;
use bevy_ecs::schedule::{
    IntoScheduleConfigs, LogLevel, ScheduleBuildSettings, Schedules, SingleThreadedExecutor,
};
use bevy_ecs::system::{Res, ResMut};
use mcrs_minecraft_attack_cooldown::AttackCounter;
use mcrs_minecraft_damage::{Defence, HitRecord, Vitals};
use mcrs_minecraft_engine_damage::DamagePlugin;
use mcrs_minecraft_engine_entity_motion::{MotionRelease, Movers};
use mcrs_minecraft_engine_entity_motion_replication::EntityMotionReplicationPlugin;
use mcrs_minecraft_engine_physics::MobPublish;
use mcrs_minecraft_engine_player::PlayerSprinting;
use mcrs_minecraft_engine_world::birth_clock::BirthClock;
use mcrs_minecraft_engine_world::entity::physics::Transform;
use mcrs_minecraft_engine_world::entity::player::Player;
use mcrs_minecraft_engine_world::session::{Owner, PlayerSession};
use mcrs_minecraft_engine_world::tick::TickSet;
use mcrs_minecraft_entity_attribute::attribute_keys::Attribute;
use mcrs_minecraft_entity_attribute::{AttributeBases, AttributeInstances, InstanceEdit};
use mcrs_minecraft_entity_key::EntityUuid;
use mcrs_minecraft_game_mode::{GameMode, PlayerGameMode};
use mcrs_minecraft_game_registries::registry_load;
use mcrs_minecraft_network::event::Received;
use mcrs_minecraft_pose::Pose;
use mcrs_minecraft_protocol::{Encode, VarInt};
use mcrs_minecraft_protocol_game::serverbound::{ServerboundAttack, ServerboundPunch};
use mcrs_minecraft_registries::CurrentRegistries;
use mcrs_minecraft_vanilla_player_attack::{
    AttackSet, PendingAttacks, PlayerAttackPlugin, has_pending_attacks,
};

#[derive(Resource, Clone, Copy, Debug, Default)]
struct GateOverride {
    in_reach: Option<bool>,
    piercing_weapon: bool,
    minimum_attack_charge: Option<f32>,
}

fn apply_gate_override(mut pending: ResMut<PendingAttacks>, gate: Res<GateOverride>) {
    for candidate in pending.candidates_mut() {
        if let Some(in_reach) = gate.in_reach {
            candidate.in_reach = in_reach;
        }
        candidate.piercing_weapon = gate.piercing_weapon;
        candidate.minimum_attack_charge = gate.minimum_attack_charge;
    }
}

fn setup_app() -> App {
    let mut app = App::new();
    let ticks = (
        TickSet::DomainInput,
        TickSet::ClientInput,
        TickSet::Simulate,
        TickSet::WorldWrite,
        TickSet::Project,
        TickSet::Output,
    )
        .chain();
    app.insert_resource(CurrentRegistries::new(
        registry_load::test_registries().clone(),
    ))
    .init_resource::<BirthClock>()
    .init_resource::<Movers>()
    .init_resource::<GateOverride>()
    .add_plugins((
        DamagePlugin,
        EntityMotionReplicationPlugin,
        PlayerAttackPlugin,
    ))
    .configure_sets(FixedUpdate, ticks)
    .configure_sets(FixedUpdate, MotionRelease.in_set(TickSet::Simulate))
    .configure_sets(FixedUpdate, MobPublish.in_set(TickSet::Project))
    .add_systems(
        FixedUpdate,
        apply_gate_override
            .run_if(has_pending_attacks)
            .in_set(AttackSet::WeaponGate),
    );
    app.configure_schedules(ScheduleBuildSettings {
        ambiguity_detection: LogLevel::Error,
        ..Default::default()
    });
    app.finish();
    app.cleanup();
    for (_, schedule) in app.world_mut().resource_mut::<Schedules>().iter_mut() {
        schedule.set_executor(SingleThreadedExecutor::default());
    }
    app
}

fn spawn_player(app: &mut App, session_id: u64, coordinate_x: f64) -> Entity {
    let bases = AttributeBases::new(
        &[
            Attribute::EntityInteractionRange,
            Attribute::AttackDamage,
            Attribute::AttackSpeed,
        ],
        &[],
    );
    let mut attributes = AttributeInstances::new(bases);
    for (attribute, value) in [
        (Attribute::EntityInteractionRange, 3.0),
        (Attribute::AttackDamage, 6.0),
        (Attribute::AttackSpeed, 1.0),
    ] {
        let _ = attributes.apply(attribute, &InstanceEdit::SetBase(value));
    }
    let player = app
        .world_mut()
        .spawn((
            Player,
            Owner(PlayerSession(session_id)),
            EntityUuid::from_u128(u128::from(session_id)),
            Transform::from_xyz(coordinate_x, 0.0, 0.0),
            PlayerGameMode(GameMode::Survival),
            Pose::default(),
            Vitals::new(20.0),
            HitRecord::default(),
            Defence::default(),
            attributes,
            PlayerSprinting(false),
        ))
        .id();
    app.update();
    player
}

fn step_ticks(app: &mut App, count: usize) {
    for _ in 0..count {
        app.world_mut().resource_mut::<BirthClock>().0 += 1;
        app.world_mut().run_schedule(FixedUpdate);
    }
}

fn trigger_attack(app: &mut App, attacker: Entity, target_session_id: u64) {
    let network_id =
        mcrs_minecraft_engine_player::player_network_id(PlayerSession(target_session_id));
    let packet = ServerboundAttack {
        entity_id: VarInt(network_id),
    };
    let mut bytes = Vec::new();
    assert!(
        packet.encode(&mut bytes).is_ok(),
        "serverbound attack packet encodes cleanly"
    );
    app.world_mut()
        .trigger(Received::<ServerboundAttack>::new(attacker, bytes.into()));
}

fn trigger_punch(app: &mut App, attacker: Entity) {
    app.world_mut().trigger(Received::<ServerboundPunch>::new(
        attacker,
        Vec::new().into(),
    ));
}

fn strike(app: &mut App, attacker: Entity, target_session_id: u64) {
    trigger_attack(app, attacker, target_session_id);
    step_ticks(app, 1);
}

fn health_of(app: &App, entity: Entity) -> Option<f32> {
    app.world()
        .get::<Vitals>(entity)
        .map(|vitals| vitals.health)
}

fn reset_tick_of(app: &App, entity: Entity) -> Option<u64> {
    app.world()
        .get::<AttackCounter>(entity)
        .map(|counter| counter.reset_at)
}

fn set_gate(app: &mut App, gate: GateOverride) {
    *app.world_mut().resource_mut::<GateOverride>() = gate;
}

#[test]
fn weapon_gate_controls_reach_piercing_and_minimum_attack_charge() {
    let mut app = setup_app();
    let attacker = spawn_player(&mut app, 1, 0.0);
    let defender = spawn_player(&mut app, 2, 2.0);
    step_ticks(&mut app, 2);

    let reset_tick = app.world().resource::<BirthClock>().0;
    app.world_mut().entity_mut(attacker).insert(AttackCounter {
        reset_at: reset_tick,
    });
    set_gate(
        &mut app,
        GateOverride {
            minimum_attack_charge: Some(0.9),
            ..Default::default()
        },
    );
    strike(&mut app, attacker, 2);
    assert_eq!(
        (health_of(&app, defender), reset_tick_of(&app, attacker)),
        (Some(20.0), Some(reset_tick)),
        "undercharged strike deals zero damage and preserves attack counter"
    );

    step_ticks(&mut app, 15);
    strike(&mut app, attacker, 2);
    let charged_tick = app.world().resource::<BirthClock>().0;
    assert!(
        health_of(&app, defender).is_some_and(|health| health < 20.0)
            && reset_tick_of(&app, attacker) == Some(charged_tick),
        "charged strike passes minimum charge deals damage and resets counter"
    );

    app.world_mut()
        .entity_mut(defender)
        .insert(Vitals::new(20.0));
    set_gate(
        &mut app,
        GateOverride {
            in_reach: Some(false),
            ..Default::default()
        },
    );
    step_ticks(&mut app, 16);
    strike(&mut app, attacker, 2);
    assert_eq!(
        (health_of(&app, defender), reset_tick_of(&app, attacker)),
        (Some(20.0), Some(charged_tick)),
        "reach rejection blocks strike and preserves attack counter"
    );

    set_gate(
        &mut app,
        GateOverride {
            piercing_weapon: true,
            ..Default::default()
        },
    );
    strike(&mut app, attacker, 2);
    assert_eq!(
        (health_of(&app, defender), reset_tick_of(&app, attacker)),
        (Some(20.0), Some(charged_tick)),
        "piercing weapon skips melee commit and preserves attack counter"
    );
}

#[test]
fn same_tick_attacks_punch_order_and_zero_health_follow_gate_rules() {
    let mut app = setup_app();
    let attacker = spawn_player(&mut app, 1, 0.0);
    let first_defender = spawn_player(&mut app, 2, 1.5);
    let second_defender = spawn_player(&mut app, 3, 2.0);
    set_gate(
        &mut app,
        GateOverride {
            minimum_attack_charge: Some(0.9),
            ..Default::default()
        },
    );
    step_ticks(&mut app, 20);

    trigger_attack(&mut app, attacker, 2);
    trigger_attack(&mut app, attacker, 3);
    step_ticks(&mut app, 1);
    assert!(
        health_of(&app, first_defender) == Some(14.0)
            && health_of(&app, second_defender) == Some(20.0),
        "first charged attack damages while second same-tick attack fails minimum charge"
    );

    step_ticks(&mut app, 20);
    app.world_mut().resource_mut::<BirthClock>().0 += 1;
    trigger_attack(&mut app, attacker, 3);
    trigger_punch(&mut app, attacker);
    app.world_mut().run_schedule(FixedUpdate);
    assert_eq!(
        health_of(&app, second_defender),
        Some(14.0),
        "trailing same-tick punch preserves attack strength and minimum charge"
    );

    step_ticks(&mut app, 20);
    app.world_mut().resource_mut::<BirthClock>().0 += 1;
    trigger_punch(&mut app, attacker);
    trigger_attack(&mut app, attacker, 3);
    app.world_mut().run_schedule(FixedUpdate);
    assert_eq!(
        health_of(&app, second_defender),
        Some(14.0),
        "preceding same-tick punch resets counter before attack charge check"
    );

    step_ticks(&mut app, 20);
    let reset_tick = reset_tick_of(&app, attacker);
    app.world_mut()
        .entity_mut(second_defender)
        .insert(Vitals::new(0.0));
    strike(&mut app, attacker, 3);
    app.world_mut()
        .entity_mut(attacker)
        .insert(Vitals::new(0.0));
    trigger_attack(&mut app, attacker, 2);
    assert!(
        reset_tick_of(&app, attacker) == reset_tick
            && app.world().resource::<PendingAttacks>().is_empty(),
        "zero-health targets preserve counter and zero-health attackers enqueue nothing"
    );
}
