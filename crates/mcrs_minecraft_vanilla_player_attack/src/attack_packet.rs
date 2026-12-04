use core::mem;

use bevy_ecs::change_detection::{DetectChanges, DetectChangesMut, Ref, Tick};
use bevy_ecs::entity::Entity;
use bevy_ecs::message::MessageWriter;
use bevy_ecs::observer::On;
use bevy_ecs::query::{AnyOf, Has, With};
use bevy_ecs::resource::Resource;
use bevy_ecs::system::{Local, Query, Res, ResMut};
use glam::DVec3;
use mcrs_minecraft_attack_cooldown::AttackCounter;
use mcrs_minecraft_damage::{DamageSource, Hit, Vitals};
use mcrs_minecraft_engine_block::eye_position;
use mcrs_minecraft_engine_damage::{DamageRequest, PendingHits};
use mcrs_minecraft_engine_entity_motion::{MotionKind, MotionState};
use mcrs_minecraft_engine_entity_motion_replication::{Appearance, NetworkIds};
use mcrs_minecraft_engine_physics::Mob;
use mcrs_minecraft_engine_player::{PlayerBody, PlayerSprinting, UnloadedClient};
use mcrs_minecraft_engine_shared::{OutboundPlayerPacket, PacketPayload, to};
use mcrs_minecraft_engine_world::birth_clock::BirthClock;
use mcrs_minecraft_engine_world::entity::physics::Transform;
use mcrs_minecraft_engine_world::game_rules::GameRules;
use mcrs_minecraft_engine_world::session::Owner;
use mcrs_minecraft_entity::damage_type_keys::PLAYER_ATTACK;
use mcrs_minecraft_entity::entity_type_keys::EntityType;
use mcrs_minecraft_entity::registry_keys::DAMAGE_TYPE;
use mcrs_minecraft_entity_attribute::AttributeInstances;
use mcrs_minecraft_entity_attribute::attribute_keys::Attribute;
use mcrs_minecraft_entity_key::{Cause, EntityUuid, WriterKey};
use mcrs_minecraft_game_mode::{GameMode, PlayerGameMode};
use mcrs_minecraft_game_rule::GameRule;
use mcrs_minecraft_network::event::Received;
use mcrs_minecraft_physics::Aabb;
use mcrs_minecraft_protocol_game::serverbound::ServerboundAttack;
use mcrs_minecraft_registries::CurrentRegistries;
use mcrs_minecraft_text::Text;

use crate::attack_amount;
use crate::attack_knockback::AttackKnockback;
use crate::attack_knockbacks::AttackKnockbacks;
use crate::birth_tick::birth_tick;
use crate::ignores_attacks::ignores_attacks;
use crate::in_attack_reach;

const FULL_STRENGTH: f32 = 0.9;
const HALF_TICK: f32 = 0.5;
const SPRINT_KNOCKBACK: f32 = 0.5;

type Attackers<'w, 's> = Query<
    'w,
    's,
    (
        &'static PlayerGameMode,
        &'static AttributeInstances,
        &'static Transform,
        PlayerBody,
        Ref<'static, PlayerSprinting>,
        &'static AttackCounter,
        Option<&'static Vitals>,
        Has<UnloadedClient>,
    ),
>;

type CommitAttackers<'w, 's> = Query<
    'w,
    's,
    (
        &'static EntityUuid,
        &'static Owner,
        &'static AttributeInstances,
        &'static mut AttackCounter,
    ),
>;

type PlayerTargets<'w, 's> =
    Query<'w, 's, (&'static Transform, PlayerBody, Option<&'static Vitals>), With<Owner>>;

type OtherTargets<'w, 's> = Query<
    'w,
    's,
    (
        AnyOf<(&'static Appearance, &'static Mob)>,
        &'static MotionState,
        &'static MotionKind,
        Option<&'static Vitals>,
    ),
>;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum TargetClass {
    Invalid,
    Ignored,
    Attackable,
}

#[derive(Clone, Copy, Debug)]
struct Target {
    entity: Entity,
    kind: EntityType,
    alive: bool,
    bounds: Aabb,
}

#[derive(Clone, Copy, Debug)]
pub struct AttackCandidate {
    pub attacker: Entity,
    pub attacker_mode: GameMode,
    pub eye: DVec3,
    pub target: Entity,
    pub target_bounds: Aabb,
    pub attack_speed: Option<f64>,
    pub minimum_attack_charge: Option<f32>,
    pub in_reach: bool,
    pub piercing_weapon: bool,
    target_kind: EntityType,
    target_class: TargetClass,
    target_alive: bool,
    previous_counter: AttackCounter,
    position: DVec3,
    yaw: f32,
    sprint_changed: Tick,
    sprinting: bool,
}

const _: () = assert!(
    mem::size_of::<AttackCandidate>() == 160 && mem::align_of::<AttackCandidate>() == 8,
    "AttackCandidate has 160-byte size and 8-byte alignment"
);

#[derive(Resource, Clone, Debug, Default)]
pub struct PendingAttacks {
    candidates: Vec<AttackCandidate>,
}

impl PendingAttacks {
    #[must_use]
    pub fn candidates(&self) -> &[AttackCandidate] {
        &self.candidates
    }

    #[must_use]
    pub fn candidates_mut(&mut self) -> &mut [AttackCandidate] {
        &mut self.candidates
    }

    #[must_use]
    pub fn len(&self) -> usize {
        self.candidates.len()
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.candidates.is_empty()
    }
}

#[cfg_attr(mcrs_lint, mcrs::event_condition)]
pub fn has_pending_attacks(pending: Res<PendingAttacks>) -> bool {
    !pending.is_empty()
}

fn target_class(kind: EntityType) -> TargetClass {
    match kind {
        EntityType::Item
        | EntityType::ExperienceOrb
        | EntityType::Arrow
        | EntityType::SpectralArrow
        | EntityType::Trident => TargetClass::Invalid,
        EntityType::FallingBlock | EntityType::FireworkRocket | EntityType::EyeOfEnder => {
            TargetClass::Ignored
        }
        _ => TargetClass::Attackable,
    }
}

fn is_alive(vitals: Option<&Vitals>) -> bool {
    vitals.is_none_or(|vitals| vitals.has_health() && vitals.is_alive())
}

fn find_target(
    id: i32,
    ids: &NetworkIds,
    players: &PlayerTargets,
    others: &OtherTargets,
) -> Option<Target> {
    let entity = ids.get(id)?;
    if let Ok((transform, body, vitals)) = players.get(entity) {
        let dimensions = body.dimensions();
        return Some(Target {
            entity,
            kind: EntityType::Player,
            alive: is_alive(vitals),
            bounds: Aabb::of_body(transform.translation, dimensions.width, dimensions.height),
        });
    }
    let ((appearance, mob), MotionState(state), MotionKind(row), vitals) =
        others.get(entity).ok()?;
    let kind = mob
        .map(|mob| mob.kind)
        .or(appearance.map(|appearance| appearance.kind))?;
    Some(Target {
        entity,
        kind: kind.entity_type,
        alive: is_alive(vitals),
        bounds: Aabb::of_body(
            state.body.position,
            row.dimensions.width,
            row.dimensions.height,
        ),
    })
}

pub(crate) fn on_attack(
    received: On<Received<ServerboundAttack>>,
    attackers: Attackers,
    players: PlayerTargets,
    others: OtherTargets,
    ids: Option<Res<NetworkIds>>,
    mut pending: ResMut<PendingAttacks>,
) {
    let Some(packet) = received.packet() else {
        return;
    };
    let attacker = received.entity;
    let Ok((mode, attributes, transform, body, sprinting, counter, vitals, unloaded)) =
        attackers.get(attacker)
    else {
        return;
    };
    if ignores_attacks(unloaded, mode, vitals) {
        return;
    }
    let Some(target) = ids
        .as_deref()
        .and_then(|ids| find_target(packet.entity_id.0, ids, &players, &others))
    else {
        return;
    };
    let eye = eye_position(transform.translation, body.dimensions());
    let reach = attributes.value(Attribute::EntityInteractionRange);
    let in_reach = reach.is_some_and(|range| in_attack_reach(eye, target.bounds, range));
    pending.candidates.push(AttackCandidate {
        attacker,
        attacker_mode: mode.0,
        eye,
        target: target.entity,
        target_bounds: target.bounds,
        attack_speed: attributes.value(Attribute::AttackSpeed),
        minimum_attack_charge: None,
        in_reach,
        piercing_weapon: false,
        target_kind: target.kind,
        target_class: target_class(target.kind),
        target_alive: target.alive,
        previous_counter: *counter,
        position: transform.translation,
        yaw: transform.rotation.yaw(),
        sprint_changed: sprinting.last_changed(),
        sprinting: sprinting.0,
    });
}

struct AttackTick {
    now: u64,
    damage_type: Option<u32>,
}

fn push_attack_effects(
    candidate: &AttackCandidate,
    uuid: EntityUuid,
    attributes: &AttributeInstances,
    tick: AttackTick,
    previous: AttackCounter,
    pending: &mut PendingHits,
    knockbacks: &mut AttackKnockbacks,
) {
    let damage_attribute = attributes.value(Attribute::AttackDamage);
    let Some((speed, damage)) = candidate.attack_speed.zip(damage_attribute) else {
        return;
    };
    let strength = previous.strength(tick.now, speed, HALF_TICK);
    let Some((amount, damage_type)) = attack_amount(damage, strength).zip(tick.damage_type) else {
        return;
    };
    let mut source = DamageSource::of(damage_type);
    source.cause = Cause {
        causing: Some(uuid),
        direct: Some(uuid),
    };
    source.by_creative_player = candidate.attacker_mode == GameMode::Creative;
    let sequence = u32::try_from(pending.len()).unwrap_or(u32::MAX);
    let writer = WriterKey::Entity { key: uuid };
    pending.push(DamageRequest::new(
        candidate.target,
        Hit::new(amount, source),
        writer,
        tick.now,
        sequence,
    ));
    let base_knockback = attributes.value(Attribute::AttackKnockback).unwrap_or(0.0) as f32 / 2.0;
    let sprint_knockback = if candidate.sprinting && strength > FULL_STRENGTH {
        SPRINT_KNOCKBACK
    } else {
        0.0
    };
    knockbacks.0.push(AttackKnockback {
        attacker: candidate.attacker,
        attacker_uuid: uuid,
        target: candidate.target,
        strength: base_knockback + sprint_knockback,
        yaw: candidate.yaw,
        position: candidate.position,
        sprint_changed: candidate.sprint_changed,
    });
}

#[expect(
    clippy::too_many_arguments,
    reason = "a system takes each resource that it reads"
)]
pub(crate) fn commit_attacks(
    mut candidates: ResMut<PendingAttacks>,
    mut attackers: CommitAttackers,
    clock: Option<Res<BirthClock>>,
    rules: Option<Res<GameRules>>,
    registries: Option<Res<CurrentRegistries>>,
    mut pending: ResMut<PendingHits>,
    mut knockbacks: ResMut<AttackKnockbacks>,
    mut packets: MessageWriter<OutboundPlayerPacket>,
    mut committed: Local<Vec<Entity>>,
) {
    let now = birth_tick(clock.as_deref());
    let damage_type = registries
        .and_then(|registry| registry.id_of(DAMAGE_TYPE.location(), PLAYER_ATTACK.location()))
        .map(u32::from);
    let pvp = rules
        .as_deref()
        .is_none_or(|ruleset| ruleset.is_on(GameRule::Pvp));
    committed.clear();
    for candidate in candidates.candidates.drain(..) {
        if !candidate.in_reach || candidate.piercing_weapon {
            continue;
        }
        let Ok((uuid, owner, attributes, mut counter)) = attackers.get_mut(candidate.attacker)
        else {
            continue;
        };
        if candidate.target == candidate.attacker || candidate.target_class == TargetClass::Invalid
        {
            let text =
                Text::translate("multiplayer.disconnect.invalid_entity_attacked", Vec::new());
            packets.write(to(owner.0, PacketPayload::Disconnect(text)));
            continue;
        }
        if candidate.target_class == TargetClass::Ignored || !candidate.target_alive {
            continue;
        }
        let previous = if committed.contains(&candidate.attacker) {
            AttackCounter { reset_at: now }
        } else {
            candidate.previous_counter
        };
        if let Some(minimum_charge) = candidate.minimum_attack_charge {
            let elapsed = u32::try_from(now.saturating_sub(previous.reset_at)).unwrap_or(u32::MAX);
            let speed = candidate.attack_speed.unwrap_or(0.0);
            if !mcrs_minecraft_combat_rules::has_minimum_attack_charge(
                elapsed,
                speed,
                minimum_charge,
            ) {
                continue;
            }
        }
        committed.push(candidate.attacker);
        counter.set_if_neq(AttackCounter { reset_at: now });
        if candidate.target_kind == EntityType::Player && !pvp {
            continue;
        }
        push_attack_effects(
            &candidate,
            *uuid,
            attributes,
            AttackTick { now, damage_type },
            previous,
            &mut pending,
            &mut knockbacks,
        );
    }
}
