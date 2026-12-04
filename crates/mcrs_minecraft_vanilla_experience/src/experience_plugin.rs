use bevy_app::{App, FixedUpdate, Plugin};
use bevy_ecs::change_detection::{DetectChangesMut, Mut};
use bevy_ecs::component::Component;
use bevy_ecs::entity::Entity;
use bevy_ecs::message::{Message, MessageReader, MessageWriter};
use bevy_ecs::query::{Changed, Or, QueryData, With, Without};
use bevy_ecs::schedule::{IntoScheduleConfigs, SystemSet, common_conditions};
use bevy_ecs::system::{Commands, Local, Populated, Query, Res, ResMut, Single};
use glam::DVec3;
use mcrs_engine_muxer::{EntityEvent, EntityId};
use mcrs_minecraft_damage::Vitals;
use mcrs_minecraft_engine_damage::DamageSet;
use mcrs_minecraft_engine_entity_motion::{
    MotionId, MotionKind, MotionPass, MotionRelease, MotionState, MotionSteps, StepOutcome,
};
use mcrs_minecraft_engine_entity_motion_replication::{Appearance, PublishedTile};
use mcrs_minecraft_engine_physics::MobPublish;
use mcrs_minecraft_engine_player::{HiddenPlayer, OwnAttributesSet, PlayerFileState};
use mcrs_minecraft_engine_player_vitals::PlayerVitalsSet;
use mcrs_minecraft_engine_shared::{OutboundPlayerPacket, PacketPayload, TileEvents};
use mcrs_minecraft_engine_world::birth_clock::BirthClock;
use mcrs_minecraft_engine_world::entity::physics::Transform;
use mcrs_minecraft_engine_world::entity::player::Player;
use mcrs_minecraft_engine_world::entity_births::EntityBirths;
use mcrs_minecraft_engine_world::session::Owner;
use mcrs_minecraft_engine_world::tick::{GameTickSystems, TickSet};
use mcrs_minecraft_engine_world::world::dimension::{Dimension, DimensionTypeConfig};
use mcrs_minecraft_engine_world::world::storage::view::WorldView;
use mcrs_minecraft_entity::EntityTypeData;
use mcrs_minecraft_entity_attribute::AttributeInstances;
use mcrs_minecraft_entity_key::{BirthSequences, BirthSource, EntityUuid, KeyedStream};
use mcrs_minecraft_experience::{
    ExperienceOrb, ExperienceState, ExperienceTracker, OrbAttractionTarget, OrbLifecycle,
    OrbPickupOutcome, OrbTargetStatus,
};
use mcrs_minecraft_game_mode::{GameMode, PlayerGameMode};
use mcrs_minecraft_physics::{Aabb, Body, EntityState, MotionRow, Rest};
use mcrs_minecraft_pose::Pose;
use mcrs_minecraft_protocol::VarInt;
use mcrs_minecraft_protocol_game::clientbound::ClientboundSetExperience;
use mcrs_minecraft_protocol_game::entity::{MetaDataValue, MetadataEntry};
use mcrs_minecraft_replication::{MobReport, MobSignal, SpawnLook};
use mcrs_minecraft_volume::{Access, Volume};
use mcrs_voxel::SectionPos;

#[derive(SystemSet, Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum ExperienceSet {
    Spawn,
    Prepare,
    Simulate,
    Sync,
}

#[derive(Clone, Copy, Debug, Default)]
pub struct ExperiencePlugin;

#[derive(Message, Clone, Copy, Debug, PartialEq)]
#[non_exhaustive]
pub struct SpawnXpOrb {
    pub position: DVec3,
    pub direction: DVec3,
    pub amount: i32,
}

impl SpawnXpOrb {
    #[must_use]
    pub const fn at(position: DVec3, amount: i32) -> Self {
        Self::directed(position, DVec3::ZERO, amount)
    }

    #[must_use]
    pub const fn directed(position: DVec3, direction: DVec3, amount: i32) -> Self {
        Self {
            position,
            direction,
            amount,
        }
    }
}

const _: () = assert!(
    core::mem::size_of::<SpawnXpOrb>() == 56 && core::mem::align_of::<SpawnXpOrb>() == 8,
    "SpawnXpOrb is 56 bytes aligned to 8"
);

#[derive(Component, Clone, Copy, PartialEq, Eq)]
#[component(storage = "SparseSet")]
struct SentExperience {
    progress_bits: u32,
    level: i32,
    total: i32,
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
struct OrderedEntity(EntityUuid, Entity);

#[derive(QueryData)]
struct PlayerTarget {
    transform: &'static Transform,
    uuid: Option<&'static EntityUuid>,
    owner: &'static Owner,
    mode: &'static PlayerGameMode,
    vitals: &'static Vitals,
    pose: Option<&'static Pose>,
    attributes: Option<&'static AttributeInstances>,
}

#[derive(QueryData)]
#[query_data(mutable)]
struct SpawnMergeQuery {
    entity: Entity,
    orb: &'static mut ExperienceOrb,
    state: &'static MotionState,
}

#[derive(QueryData)]
#[query_data(mutable)]
struct OrbPrepareQuery {
    entity: Entity,
    motion_id: &'static MotionId,
    orb: &'static mut ExperienceOrb,
    state: &'static mut MotionState,
}

#[derive(QueryData)]
#[query_data(mutable)]
struct OrbAgeQuery {
    entity: Entity,
    orb: &'static mut ExperienceOrb,
    state: &'static MotionState,
    outcome: &'static StepOutcome,
}

#[derive(QueryData)]
#[query_data(mutable)]
struct CollectorQuery {
    entity: Entity,
    target: PlayerTarget,
    file: &'static mut PlayerFileState,
    tracker: &'static mut ExperienceTracker,
}

#[derive(QueryData)]
#[query_data(mutable)]
struct PickupOrbQuery {
    entity: Entity,
    orb: &'static mut ExperienceOrb,
    state: &'static MotionState,
    motion_id: Option<&'static MotionId>,
    published: Option<&'static PublishedTile>,
}

#[derive(QueryData)]
#[query_data(mutable)]
struct SyncPlayerQuery {
    entity: Entity,
    owner: &'static Owner,
    uuid: Option<&'static EntityUuid>,
    file: &'static mut PlayerFileState,
    tracker: &'static mut ExperienceTracker,
    sent: Option<&'static mut SentExperience>,
}

impl Plugin for ExperiencePlugin {
    fn build(&self, app: &mut App) {
        use ExperienceSet::{Prepare, Simulate, Spawn, Sync};
        app.register_required_components::<Player, PlayerFileState>()
            .register_required_components::<Player, ExperienceTracker>()
            .init_resource::<TileEvents>()
            .add_message::<SpawnXpOrb>()
            .add_message::<OutboundPlayerPacket>()
            .configure_sets(
                FixedUpdate,
                (
                    Spawn
                        .in_set(MotionPass)
                        .in_set(GameTickSystems)
                        .before(MotionRelease),
                    Prepare
                        .in_set(MotionPass)
                        .in_set(GameTickSystems)
                        .after(MotionRelease)
                        .before(MotionSteps),
                    Simulate
                        .in_set(TickSet::Simulate)
                        .in_set(GameTickSystems)
                        .after(MotionPass),
                    Sync.in_set(TickSet::Project)
                        .after(DamageSet::Report)
                        .after(OwnAttributesSet)
                        .before(MobPublish)
                        .before(PlayerVitalsSet::Health),
                ),
            )
            .add_systems(
                FixedUpdate,
                (
                    spawn_orbs
                        .run_if(common_conditions::on_message::<SpawnXpOrb>)
                        .in_set(Spawn),
                    prepare_orbs.in_set(Prepare).ambiguous_with(MotionPass),
                    age_orbs.in_set(Simulate),
                    (pickup_orbs.in_set(GameTickSystems), sync_players)
                        .chain()
                        .in_set(Sync),
                ),
            );
    }
}

#[must_use]
pub fn orb_value_entry(value: i32) -> MetadataEntry<'static> {
    MetadataEntry {
        index: 8,
        value: MetaDataValue::VarInt(VarInt(value)),
    }
}

fn set_file_field<T: PartialEq>(
    file: Mut<'_, PlayerFileState>,
    select: fn(&mut PlayerFileState) -> &mut T,
    value: T,
) {
    file.map_unchanged(select).set_if_neq(value);
}

fn write_experience(mut file: Mut<'_, PlayerFileState>, next: &ExperienceState) {
    set_file_field(file.reborrow(), |s| &mut s.xp_level, next.level);
    set_file_field(file.reborrow(), |s| &mut s.xp_progress, next.progress);
    set_file_field(file.reborrow(), |s| &mut s.xp_total, next.total);
    set_file_field(file.reborrow(), |s| &mut s.score, next.score);
    set_file_field(file.reborrow(), |s| &mut s.xp_seed, next.xp_seed);
}

fn owner_key(uuid: Option<&EntityUuid>, owner: &Owner) -> EntityUuid {
    uuid.copied()
        .unwrap_or_else(|| EntityUuid::from_u128(u128::from(owner.0.0)))
}

fn spawn_orbs(
    mut requests: MessageReader<SpawnXpOrb>,
    mut existing: Query<SpawnMergeQuery>,
    mut commands: Commands,
    births: EntityBirths,
    mut sequences: Local<BirthSequences>,
) {
    let tick = births.tick();
    let group_count = u32::try_from(mcrs_minecraft_experience::ORB_MERGE_GROUP_COUNT).unwrap_or(40);
    for request in requests.read() {
        if request.amount <= 0 {
            continue;
        }
        let source = BirthSource::Block(mcrs_minecraft_physics::block_at(request.position));
        let scan = Aabb::new(
            request.position - DVec3::splat(0.5),
            request.position + DVec3::splat(0.5),
        );
        for value in mcrs_minecraft_experience::split_orb_values(request.amount) {
            let key = births.born(&source, sequences.next(tick, &source));
            let stream = KeyedStream::new(&key, tick);
            let group = stream.below(group_count) as u8;
            let matched = existing
                .iter()
                .filter(|item| {
                    item.orb.is_alive()
                        && item.orb.merge_group == group
                        && item.orb.value == value
                        && scan.intersects(&Aabb::of_body(item.state.0.body.position, 0.5, 0.5))
                })
                .min_by_key(|item| item.state.0.key)
                .map(|item| item.entity);
            if let Some(target) = matched
                && let Ok(mut item) = existing.get_mut(target)
            {
                let orb = item.orb.bypass_change_detection();
                orb.count = orb.count.saturating_add(1);
                orb.age = 0;
                continue;
            }
            let draw = |slot| f64::from((stream.unit(slot) as f32 * 2.0 - 1.0) * 0.2);
            let mut velocity = DVec3::new(draw(1), f64::from(stream.unit(2) as f32 * 0.4), draw(3));
            let unit = request.direction.try_normalize();
            if unit.is_some_and(|axis| axis.dot(velocity) < 0.0) {
                velocity = -velocity;
            }
            let mut state = EntityState::new(key, Body::default(), None);
            state.body.position = request.position + unit.unwrap_or(DVec3::ZERO) * 0.25;
            state.body.velocity = velocity;
            state.phase = key.phase_offset();
            let mut row = MotionRow::experience_orb();
            row.lifetime = None;
            let look = SpawnLook::Custom {
                data: 0,
                entries: vec![orb_value_entry(value)],
            };
            commands.spawn((
                ExperienceOrb::new(value, 0),
                MotionState(state),
                MotionKind(row),
                Appearance {
                    kind: &EntityTypeData::EXPERIENCE_ORB,
                    look,
                },
            ));
        }
    }
}

fn prepare_orbs(
    mut commands: Commands,
    mut orbs: Populated<OrbPrepareQuery>,
    players: Query<PlayerTarget, (With<Player>, Without<HiddenPlayer>)>,
    dimension: Option<Single<Entity, With<Dimension>>>,
    world: WorldView,
    mut targets: Local<Vec<OrbAttractionTarget>>,
    mut active: Local<Vec<OrderedEntity>>,
) {
    targets.clear();
    for player in &players {
        let alive = player.vitals.has_health() && player.vitals.is_alive();
        let status = match (player.mode.0, alive) {
            (GameMode::Spectator, _) => OrbTargetStatus::Spectator,
            (_, false) => OrbTargetStatus::DyingOrDead,
            _ => OrbTargetStatus::Active,
        };
        let pose = player.pose.copied().unwrap_or_default();
        let eye_height =
            mcrs_minecraft_engine_player::player_dimensions(pose, player.attributes).eye_height;
        let id = owner_key(player.uuid, player.owner);
        let position = player.transform.translation;
        targets.push(OrbAttractionTarget {
            id,
            position,
            eye_height,
            status,
        });
    }
    targets.sort_unstable_by_key(|target| target.id);
    active.clear();
    let view = dimension.as_deref().and_then(|entity| world.get(*entity));
    let mut any_due = false;
    for mut item in &mut orbs {
        let point = item.state.0.body.position;
        if !item.orb.is_alive() {
            continue;
        }
        let section = SectionPos::from(mcrs_minecraft_physics::block_at(point));
        if view
            .as_ref()
            .is_some_and(|zone| zone.access(section) == Access::Unloaded)
        {
            continue;
        }
        let orb = item.orb.bypass_change_detection();
        if orb.tick_count == 0 {
            let network_id = mcrs_minecraft_replication::wire_id(item.motion_id.0).0;
            orb.merge_group = ExperienceOrb::merge_group_for_id(network_id);
        }
        orb.tick_count = orb.tick_count.wrapping_add(1);
        any_due |= mcrs_minecraft_experience::merge_due(orb.tick_count);
        active.push(OrderedEntity(item.state.0.key, item.entity));
        if orb.following_player.is_some_and(|id| {
            targets
                .iter()
                .any(|target| target.id == id && target.status != OrbTargetStatus::Active)
        }) {
            orb.following_player = None;
        }
        let followed = mcrs_minecraft_experience::select_followed_player(
            orb.following_player,
            point,
            &targets,
        );
        orb.following_player = followed.map(|target| target.id);
        if let Some(target) = followed {
            let motion = &mut item.state.bypass_change_detection().0;
            motion.body.velocity +=
                mcrs_minecraft_experience::attraction_acceleration(point, &target);
            motion.rest = Rest::Awake;
        }
    }
    if any_due {
        active.sort_unstable();
        merge_due_orbs(commands.reborrow(), orbs.reborrow(), &active);
    }
}

fn merge_due_orbs(
    mut commands: Commands<'_, '_>,
    mut orbs: Query<'_, '_, OrbPrepareQuery>,
    active: &[OrderedEntity],
) {
    for &target in active {
        if let Ok(center) = orbs.get(target.1)
            && mcrs_minecraft_experience::merge_due(center.orb.tick_count)
            && center.orb.is_alive()
        {
            let scan =
                Aabb::of_body(center.state.0.body.position, 0.5, 0.5).inflate(DVec3::splat(0.5));
            for &source in active {
                if target.1 != source.1
                    && let Ok([mut left, mut right]) = orbs.get_many_mut([target.1, source.1])
                    && scan.intersects(&Aabb::of_body(right.state.0.body.position, 0.5, 0.5))
                    && mcrs_minecraft_experience::merge_orbs(
                        left.orb.bypass_change_detection(),
                        right.orb.bypass_change_detection(),
                    )
                {
                    commands.entity(source.1).despawn();
                }
            }
        }
    }
}

fn age_orbs(
    mut commands: Commands,
    mut orbs: Populated<OrbAgeQuery, With<MotionId>>,
    dimension: Option<Single<&DimensionTypeConfig, With<Dimension>>>,
    clock: Res<BirthClock>,
) {
    let floor = dimension.map_or(f64::NEG_INFINITY, |config| f64::from(config.min_y) - 64.0);
    for mut item in &mut orbs {
        let stepped = item.outcome.is_of(clock.0);
        let before = if stepped {
            item.outcome.start
        } else {
            item.state.0.body.position
        };
        if stepped && item.orb.is_alive() {
            item.orb.bypass_change_detection().age = item.orb.age.saturating_add(1);
        }
        if before.y < floor || !item.orb.is_alive() {
            commands.entity(item.entity).despawn();
        }
    }
}

fn pickup_orbs(
    mut commands: Commands,
    mut players: Populated<CollectorQuery, (With<Player>, Without<HiddenPlayer>)>,
    mut orbs: Query<PickupOrbQuery>,
    clock: Res<BirthClock>,
    mut events: ResMut<TileEvents>,
    mut eligible: Local<Vec<OrderedEntity>>,
    mut candidates: Local<Vec<OrderedEntity>>,
) {
    eligible.clear();
    let has_orbs = !orbs.is_empty();
    for mut item in &mut players {
        if !item.target.vitals.has_health() || !item.target.vitals.is_alive() {
            continue;
        }
        if item.tracker.take_delay > 0 {
            let mut next = *item.tracker;
            next.tick_take_delay();
            item.tracker.set_if_neq(next);
        }
        if has_orbs && item.target.mode.0 != GameMode::Spectator && item.tracker.can_take_orb() {
            let key = owner_key(item.target.uuid, item.target.owner);
            eligible.push(OrderedEntity(key, item.entity));
        }
    }
    if eligible.is_empty() {
        return;
    }
    eligible.sort_unstable();
    for &entry in eligible.iter() {
        let Ok(mut collector) = players.get_mut(entry.1) else {
            continue;
        };
        let pose = collector.target.pose.copied().unwrap_or_default();
        let size =
            mcrs_minecraft_engine_player::player_dimensions(pose, collector.target.attributes);
        let hit = Aabb::of_body(
            collector.target.transform.translation,
            size.width,
            size.height,
        )
        .inflate(DVec3::new(1.0, 0.5, 1.0));
        candidates.clear();
        for orb_item in &orbs {
            if orb_item.orb.is_alive()
                && hit.intersects(&Aabb::of_body(orb_item.state.0.body.position, 0.5, 0.5))
            {
                candidates.push(OrderedEntity(orb_item.state.0.key, orb_item.entity));
            }
        }
        if candidates.is_empty() {
            continue;
        }
        candidates.sort_unstable();
        let count = u32::try_from(candidates.len()).unwrap_or(u32::MAX);
        let slot = KeyedStream::new(&entry.0, clock.0).below(count) as usize;
        let Some(picked) = candidates.get(slot) else {
            continue;
        };
        let Ok(mut orb_item) = orbs.get_mut(picked.1) else {
            continue;
        };
        let mut experience = ExperienceState {
            level: collector.file.xp_level,
            progress: collector.file.xp_progress,
            total: collector.file.xp_total,
            score: collector.file.score,
            xp_seed: collector.file.xp_seed,
        };
        let mut next = *collector.tracker;
        if let OrbPickupOutcome::PickedUp { orb_lifecycle, .. } =
            mcrs_minecraft_experience::collect_one(
                orb_item.orb.bypass_change_detection(),
                &mut experience,
                &mut next,
            )
        {
            write_experience(collector.file, &experience);
            next.needs_sync |= collector.tracker.needs_sync;
            collector.tracker.set_if_neq(next);
            if let (Some(motion), Some(tile)) = (
                orb_item.motion_id,
                orb_item.published.copied().and_then(PublishedTile::tile),
            ) {
                let collector_id =
                    mcrs_minecraft_engine_player::player_network_id(collector.target.owner.0);
                let signal = MobSignal::Taken {
                    collector: EntityId(u64::from(collector_id as u32)),
                    amount: 1,
                };
                let payload = EntityEvent::Data(MobReport::Signal(signal).into());
                events.push(tile, motion.0, payload);
            }
            if orb_lifecycle == OrbLifecycle::Despawn {
                commands.entity(picked.1).despawn();
            }
        }
    }
}

fn sync_players(
    mut commands: Commands,
    mut players: Populated<
        SyncPlayerQuery,
        (
            With<Player>,
            Or<(
                Changed<PlayerFileState>,
                Changed<ExperienceTracker>,
                Without<SentExperience>,
            )>,
        ),
    >,
    clock: Res<BirthClock>,
    mut packets: MessageWriter<OutboundPlayerPacket>,
) {
    for mut item in &mut players {
        if item.file.xp_seed == 0 {
            let drawn =
                KeyedStream::new(&owner_key(item.uuid, item.owner), clock.0).below(u32::MAX) as i32;
            set_file_field(
                item.file.reborrow(),
                |s| &mut s.xp_seed,
                if drawn == 0 { 1 } else { drawn },
            );
        }
        let current = SentExperience {
            progress_bits: item.file.xp_progress.to_bits(),
            level: item.file.xp_level,
            total: item.file.xp_total,
        };
        let mut next = *item.tracker;
        if core::mem::take(&mut next.needs_sync) || item.sent.as_deref().copied() != Some(current) {
            let packet = ClientboundSetExperience {
                progress: item.file.xp_progress,
                level: VarInt(item.file.xp_level),
                total: VarInt(item.file.xp_total),
            };
            packets.write(mcrs_minecraft_engine_shared::to(
                item.owner.0,
                PacketPayload::SetExperience(packet),
            ));
            if let Some(mut prior) = item.sent {
                prior.set_if_neq(current);
            } else {
                commands.entity(item.entity).insert(current);
            }
        }
        item.tracker.set_if_neq(next);
    }
}
