use bevy_app::{App, FixedUpdate};
use bevy_ecs::entity::Entity;
use bevy_ecs::message::{Message, Messages};
use bevy_ecs::schedule::IntoScheduleConfigs;
use bevy_ecs::system::ResMut;
use mcrs_minecraft_damage::{DamageTags, DamageTypeRules, Vitals};
use mcrs_minecraft_engine_damage::{
    DamageSet, DeathIntercepted, DeathSave, Died, PendingDeathSaves, PendingHits, has_pending_hits,
};
use mcrs_minecraft_entity::damage_type::DamageType;
use mcrs_minecraft_entity::damage_type_keys::{GENERIC_KILL, PLAYER_ATTACK};
use mcrs_minecraft_entity::registry_keys::DAMAGE_TYPE;
use mcrs_minecraft_entity_key::WriterKey;
use mcrs_minecraft_game_registries::registry_load;
use mcrs_minecraft_registries::CurrentRegistries;
use mcrs_minecraft_resource::ResourceKey;

use crate::scene::{self, Executor};

fn reduce_and_drop_hits(mut pending: ResMut<PendingHits>) {
    pending.retain_mut(|request| {
        if request.hit.amount <= 6.0 {
            return false;
        }
        request.hit.amount -= 6.0;
        true
    });
}

fn current_messages<M: Message + Copy>(app: &App) -> Vec<M> {
    app.world()
        .resource::<Messages<M>>()
        .iter_current_update_messages()
        .copied()
        .collect()
}

fn death_save(target: Entity, absorption_after_save: Option<f32>, charges: u16) -> DeathSave {
    DeathSave::new(target, 1.0, absorption_after_save, charges)
}

fn vitals_of(app: &App, entity: Entity) -> Vitals {
    app.world()
        .get::<Vitals>(entity)
        .copied()
        .expect("living entity retains Vitals component")
}

fn damage_type_id(key: ResourceKey<'static, DamageType>) -> u32 {
    u32::from(
        registry_load::test_registries()
            .id_of(DAMAGE_TYPE.location(), key.location())
            .expect("vanilla damage type exists in test registries"),
    )
}

#[test]
fn retain_mut_filters_and_reduces_pending_hits_in_filter_passes() {
    let mut app = scene::app(Executor::Single);
    let packet_filter = reduce_and_drop_hits
        .run_if(has_pending_hits)
        .in_set(DamageSet::PacketFilter);
    let world_filter = reduce_and_drop_hits
        .run_if(has_pending_hits)
        .in_set(DamageSet::Filter);
    app.add_systems(FixedUpdate, (packet_filter, world_filter));

    let packet_target = scene::living(&mut app, 1, 20.0);
    let pass_target = scene::living(&mut app, 2, 20.0);
    let writer = WriterKey::Command { sequence: 0 };
    scene::push(&mut app, scene::request(packet_target, 6.0, 0, writer));
    scene::push(&mut app, scene::request(packet_target, 10.0, 0, writer));
    scene::push_in_pass(&mut app, scene::request(pass_target, 6.0, 0, writer));
    scene::push_in_pass(&mut app, scene::request(pass_target, 10.0, 0, writer));
    scene::tick(&mut app);

    assert!(
        vitals_of(&app, packet_target).health == 16.0
            && vitals_of(&app, pass_target).health == 16.0
            && scene::damaged(&app).len() == 2,
        "packet and world filters drop 6-damage hits and apply two reduced hits"
    );

    let cleared_target = scene::living(&mut app, 3, 20.0);
    app.world_mut()
        .resource_mut::<PendingDeathSaves>()
        .register(death_save(cleared_target, None, 1));
    scene::push(&mut app, scene::request(cleared_target, 6.0, 0, writer));
    scene::tick(&mut app);
    let cleared = app.world().resource::<PendingDeathSaves>().is_empty();
    scene::push(&mut app, scene::request(cleared_target, 50.0, 0, writer));
    scene::tick(&mut app);
    assert!(
        cleared && !vitals_of(&app, cleared_target).is_alive(),
        "death saves clear when PacketFilter drops all hits and do not leak"
    );
}

#[test]
fn death_save_intercepts_lethal_hit_and_preserves_damage_cooldown() {
    for executor in [Executor::Single, Executor::Multi] {
        let mut app = scene::app(executor);
        let survivor = scene::living(&mut app, 11, 20.0);
        let bystander = scene::living(&mut app, 12, 20.0);
        let writer = WriterKey::Command { sequence: 0 };
        let mut saves = app.world_mut().resource_mut::<PendingDeathSaves>();
        saves.register(death_save(survivor, None, 0));
        saves.register(death_save(survivor, Some(8.0), 1));
        saves.register(death_save(bystander, None, 1));
        assert_eq!(
            saves.len(),
            2,
            "registering same target replaces its existing save entry"
        );
        scene::push(&mut app, scene::request(survivor, 50.0, 0, writer));
        scene::tick(&mut app);

        let vitals = vitals_of(&app, survivor);
        let saved = current_messages::<DeathIntercepted>(&app);
        let saved_ok = saved.len() == 1
            && saved
                .first()
                .is_some_and(|event| event.target == survivor && event.report.died);
        let damaged_ok = scene::damaged(&app)
            .first()
            .is_some_and(|event| event.target == survivor && !event.report.died);
        assert!(
            vitals.health == 1.0
                && vitals.absorption == 8.0
                && vitals.death_time.is_none()
                && vitals.is_alive()
                && vitals.has_health(),
            "intercepted lethal hit restores survival health absorption and clears death timer"
        );
        assert!(
            current_messages::<Died>(&app).is_empty()
                && saved_ok
                && damaged_ok
                && app.world().resource::<PendingDeathSaves>().is_empty(),
            "interception suppresses Died emits DeathIntercepted and clears unused saves"
        );

        scene::tick(&mut app);
        let after = vitals_of(&app, survivor);
        assert_eq!(
            (after.hurt_time, after.damage_cooldown),
            (
                vitals.hurt_time.saturating_sub(1),
                vitals.damage_cooldown.saturating_sub(1),
            ),
            "saved entity continues counting down hurt and cooldown timers"
        );
    }
}

#[test]
fn bypasses_invulnerability_and_multi_charge_death_saves() {
    let kill_type = damage_type_id(GENERIC_KILL);
    let attack_type = damage_type_id(PLAYER_ATTACK);
    let writer = WriterKey::Command { sequence: 0 };

    let mut bypass_app = scene::app(Executor::Single);
    bypass_app.insert_resource(CurrentRegistries::new(
        registry_load::test_registries().clone(),
    ));
    scene::tick(&mut bypass_app);
    assert!(
        bypass_app
            .world()
            .resource::<DamageTypeRules>()
            .tags(kill_type)
            .contains(DamageTags::BYPASSES_INVULNERABILITY),
        "generic_kill carries BYPASSES_INVULNERABILITY tag"
    );
    let doomed = scene::living(&mut bypass_app, 21, 20.0);
    bypass_app
        .world_mut()
        .resource_mut::<PendingDeathSaves>()
        .register(death_save(doomed, Some(8.0), 1));
    scene::push(
        &mut bypass_app,
        scene::request(doomed, 50.0, kill_type, writer),
    );
    scene::tick(&mut bypass_app);
    assert!(
        !vitals_of(&bypass_app, doomed).is_alive()
            && current_messages::<DeathIntercepted>(&bypass_app).is_empty()
            && current_messages::<Died>(&bypass_app).len() == 1,
        "BYPASSES_INVULNERABILITY kills despite registered death save"
    );

    for charges in [1_u16, 2_u16] {
        let mut app = scene::app(Executor::Single);
        app.insert_resource(CurrentRegistries::new(
            registry_load::test_registries().clone(),
        ));
        scene::tick(&mut app);
        let target = scene::living(&mut app, 31, 20.0);
        let save = death_save(target, None, charges);
        let register_save = move |mut saves: ResMut<PendingDeathSaves>| saves.register(save);
        app.add_systems(FixedUpdate, register_save.in_set(DamageSet::Filter));
        let mut second_hit = scene::request(target, 100.0, attack_type, writer);
        second_hit.sequence = 1;
        scene::push_in_pass(&mut app, scene::request(target, 50.0, attack_type, writer));
        scene::push_in_pass(&mut app, second_hit);
        scene::tick(&mut app);
        assert_eq!(
            (
                current_messages::<DeathIntercepted>(&app).len(),
                current_messages::<Died>(&app).len(),
            ),
            (usize::from(charges), usize::from(charges == 1)),
            "save charges determine intercepted and death counts across two lethal hits"
        );
        assert_eq!(
            vitals_of(&app, target).is_alive(),
            charges == 2,
            "entity survives two lethal hits only with two save charges"
        );
    }
}
