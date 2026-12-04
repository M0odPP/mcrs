use bevy_ecs::entity::Entity;
use bevy_ecs::message::{MessageReader, MessageWriter};
use bevy_ecs::query::{QueryData, With};
use bevy_ecs::system::{Local, Query, Res, ResMut, SystemParam};
use glam::DVec3;
use mcrs_minecraft_block::block_keys::Block;
use mcrs_minecraft_block::definition::{BlockStateFlags, Blocks};
use mcrs_minecraft_collision_table::BlockWorld;
use mcrs_minecraft_damage::{DamageSource, Hit, Vitals};
use mcrs_minecraft_engine_block as engine_block;
use mcrs_minecraft_engine_damage::{DamageRequest, PendingHits};
use mcrs_minecraft_engine_physics::PhysicsTables;
use mcrs_minecraft_engine_player::PlayerBody;
use mcrs_minecraft_engine_shared::{
    OutboundPlayerPacket, PacketTarget, PlayerFlying, ServerDifficulty,
};
use mcrs_minecraft_engine_world::birth_clock::BirthClock;
use mcrs_minecraft_engine_world::block_update::{self, BlockSetRequest};
use mcrs_minecraft_engine_world::entity::physics::Transform;
use mcrs_minecraft_engine_world::entity::player::Player;
use mcrs_minecraft_engine_world::session::{Owner, PlayerSession};
use mcrs_minecraft_engine_world::world::dimension::Dimension;
use mcrs_minecraft_engine_world::world::storage::view::{DimensionView, WorldView};
use mcrs_minecraft_entity::damage_type_keys;
use mcrs_minecraft_entity::registry_keys::DAMAGE_TYPE;
use mcrs_minecraft_entity_attribute::attribute_keys::Attribute;
use mcrs_minecraft_entity_key::{Cause, EntityUuid, WriterKey};
use mcrs_minecraft_explosions::{
    self as explosions, BlockInteraction, Difficulty, EntityBox, EntityExplosionInput,
    ExplosionRandom, ExplosionScratch, ExplosionWorld, MAX_TNT_EXPLOSION_POWER,
};
use mcrs_minecraft_game_mode::{GameMode, PlayerGameMode};
use mcrs_minecraft_particle::ParticleOptions;
use mcrs_minecraft_physics::{BlockOverlay, CollisionTable};
use mcrs_minecraft_protocol::VarInt;
use mcrs_minecraft_protocol_game::clientbound::{ClientboundExplode, ExplosionParticleEntry};
use mcrs_minecraft_random::Random;
use mcrs_minecraft_random::xoroshiro::XoroshiroRandom;
use mcrs_minecraft_registries::{CurrentRegistries, Ref, WireId};
use mcrs_minecraft_save::Difficulty as SaveDifficulty;
use mcrs_minecraft_sound::sound_event_keys::SoundEvent;
use mcrs_minecraft_volume::{BlockVolume, Volume};
use mcrs_voxel::{BlockPos, BlockStateId};
use rustc_hash::FxHashMap;

use crate::requests::{ExplodedBlock, ExplosionRequest};

const KNOCKBACK_RESISTANCE: Attribute = Attribute::ExplosionKnockbackResistance;

struct SeededRandom(XoroshiroRandom);

impl ExplosionRandom for SeededRandom {
    fn next_f32(&mut self) -> f32 {
        self.0.next_f32()
    }

    fn next_f64(&mut self) -> f64 {
        self.0.next_f64()
    }

    fn next_u32_bounded(&mut self, bound: u32) -> u32 {
        bound
            .checked_sub(1)
            .map_or(0, |_| self.0.next_u32_bound(bound))
    }
}

fn seeded_random(point: DVec3, tick: u64, index: usize) -> SeededRandom {
    let mixed =
        point.x.to_bits() ^ point.y.to_bits().rotate_left(17) ^ point.z.to_bits().rotate_left(37);
    let seed = (mixed ^ tick.rotate_left(11) ^ (index as u64)).wrapping_mul(0x9E37_79B9_7F4A_7C15);
    SeededRandom(XoroshiroRandom::new(seed))
}

struct BlastContext<'a> {
    dimension: Entity,
    view: &'a DimensionView<'a>,
    blocks: &'a Blocks,
    collision: Option<&'a CollisionTable>,
    fire_state: BlockStateId,
    difficulty: Difficulty,
    tick: u64,
    base_damage: Option<u32>,
    player_damage: Option<u32>,
}

struct DimensionExplosionWorld<'a> {
    context: &'a BlastContext<'a>,
    pending: &'a FxHashMap<BlockPos, BlockStateId>,
}

fn read_block(
    view: &DimensionView<'_>,
    pending: &FxHashMap<BlockPos, BlockStateId>,
    position: BlockPos,
) -> Option<BlockStateId> {
    pending
        .get(&position)
        .copied()
        .or_else(|| view.block(position).ok())
}

impl ExplosionWorld for DimensionExplosionWorld<'_> {
    fn is_in_bounds(&self, position: BlockPos) -> bool {
        let bounds = self.context.view.bounds();
        (bounds.min.y..=bounds.max.y).contains(&position.y)
    }

    fn block_and_fluid_resistance(&self, position: BlockPos) -> Option<f32> {
        let block_state = read_block(self.context.view, self.pending, position)?;
        let state = self.context.blocks.state(block_state);
        if state.flags.contains(BlockStateFlags::IS_AIR) && state.fluid.is_none() {
            return None;
        }
        let base = state.explosion_resistance;
        Some(if state.fluid.is_some() {
            base.max(100.0)
        } else {
            base
        })
    }

    fn is_segment_occluded(&self, from: DVec3, to: DVec3) -> bool {
        self.context.collision.is_some_and(|table| {
            let base = BlockWorld {
                blocks: self.context.view,
                table,
            };
            let overlay = BlockOverlay {
                base: &base,
                blocks: self.pending,
            };
            !mcrs_minecraft_physics::sight_clear(&overlay, table, from, to)
        })
    }
}

#[derive(Clone, Copy)]
struct DamageTarget {
    sort_key: EntityUuid,
    entity: Entity,
    damage: f32,
}

#[derive(Clone, Copy)]
struct PacketTargetPlayer {
    session: PlayerSession,
    knockback: Option<DVec3>,
}

#[derive(Default)]
pub(crate) struct ExplosionBuffers {
    scratch: ExplosionScratch,
    pending: FxHashMap<BlockPos, BlockStateId>,
    destroyed: Vec<BlockPos>,
    damage_targets: Vec<DamageTarget>,
    player_packets: Vec<PacketTargetPlayer>,
    hit_sequence: u32,
}

#[derive(QueryData)]
pub(crate) struct BlastPlayerQuery {
    entity: Entity,
    uuid: &'static EntityUuid,
    owner: &'static Owner,
    transform: &'static Transform,
    game_mode: &'static PlayerGameMode,
    flying: &'static PlayerFlying,
    body: PlayerBody,
    vitals: Option<&'static Vitals>,
}

#[derive(SystemParam)]
pub(crate) struct ExplosionWriters<'w> {
    pending_hits: Option<ResMut<'w, PendingHits>>,
    block_sets: MessageWriter<'w, BlockSetRequest>,
    exploded_blocks: MessageWriter<'w, ExplodedBlock>,
    packets: MessageWriter<'w, OutboundPlayerPacket>,
}

impl BlastContext<'_> {
    fn assess_player_impacts(
        &self,
        request: &ExplosionRequest,
        power: f32,
        players: &Query<'_, '_, BlastPlayerQuery, With<Player>>,
        buffers: &mut ExplosionBuffers,
    ) {
        let world = DimensionExplosionWorld {
            context: self,
            pending: &buffers.pending,
        };
        for player in players {
            let point = player.transform.translation;
            let dimensions = player.body.dimensions();
            let resistance = player
                .body
                .attributes
                .and_then(|set| set.value(KNOCKBACK_RESISTANCE))
                .unwrap_or(0.0);
            let alive = player
                .vitals
                .is_none_or(|health| health.has_health() && health.is_alive());
            let eligible = alive
                && player.game_mode.0 != GameMode::Spectator
                && request.source != Some(player.entity);
            let bounds = EntityBox::from_foot_position(
                point,
                f64::from(dimensions.width),
                f64::from(dimensions.height),
            );
            let input = EntityExplosionInput {
                center: request.center,
                radius: power,
                entity_position: point,
                knockback_origin: engine_block::eye_position(point, dimensions),
                bounds,
                knockback_resistance: resistance,
            };
            let mut knockback = None;
            if eligible && let Some(outcome) = explosions::evaluate_entity_impact(input, &world) {
                let damage =
                    explosions::scale_damage_for_difficulty(outcome.raw_damage, self.difficulty);
                if damage > 0.0 {
                    buffers.damage_targets.push(DamageTarget {
                        sort_key: *player.uuid,
                        entity: player.entity,
                        damage,
                    });
                }
                if !(player.flying.0 && player.game_mode.0 == GameMode::Creative)
                    && outcome.knockback != DVec3::ZERO
                {
                    knockback = Some(outcome.knockback);
                }
            }
            if point.distance_squared(request.center) < 4096.0 {
                buffers.player_packets.push(PacketTargetPlayer {
                    session: player.owner.0,
                    knockback,
                });
            }
        }
    }

    fn push_hits(
        &self,
        request: &ExplosionRequest,
        index: usize,
        buffers: &mut ExplosionBuffers,
        hits: Option<&mut PendingHits>,
    ) {
        let attributed = request.source_uuid.is_some() && request.instigator.is_some();
        let damage_type = if attributed {
            self.player_damage.or(self.base_damage)
        } else {
            self.base_damage
        };
        let (Some(hits), Some(damage_type)) = (hits, damage_type) else {
            return;
        };
        let mut source = DamageSource::of(damage_type);
        source.cause = Cause {
            causing: request.instigator,
            direct: request.source_uuid,
        };
        source.position = Some(request.center);
        source.by_creative_player = request.by_creative_player;
        let fallback = WriterKey::Command {
            sequence: index as u64,
        };
        let writer = request
            .source_uuid
            .or(request.instigator)
            .map_or(fallback, |key| WriterKey::Entity { key });
        buffers
            .damage_targets
            .sort_unstable_by_key(|target| target.sort_key);
        for target in buffers.damage_targets.drain(..) {
            buffers.hit_sequence = buffers.hit_sequence.wrapping_add(1);
            let hit = Hit::new(target.damage, source);
            hits.push(DamageRequest::new(
                target.entity,
                hit,
                writer,
                self.tick,
                buffers.hit_sequence,
            ));
        }
    }

    fn explode_blocks(
        &self,
        request: &ExplosionRequest,
        power: f32,
        random: &mut SeededRandom,
        buffers: &mut ExplosionBuffers,
        writers: &mut ExplosionWriters,
    ) -> usize {
        let world = DimensionExplosionWorld {
            context: self,
            pending: &buffers.pending,
        };
        let interaction = request.block_interaction;
        let mode = if interaction.collects_blocks() {
            interaction
        } else {
            BlockInteraction::Destroy
        };
        let affected = explosions::collect_affected_blocks(
            request.center,
            power,
            mode,
            &world,
            random,
            &mut buffers.scratch,
        );
        let has_flag = |state, flag| self.blocks.state(state).flags.contains(flag);
        let mut reported = 0_usize;
        if interaction.destroys_blocks() {
            for &position in affected {
                if read_block(self.view, &buffers.pending, position)
                    .is_some_and(|s| !has_flag(s, BlockStateFlags::IS_AIR))
                {
                    buffers.destroyed.push(position);
                }
            }
            for index in (1..buffers.destroyed.len()).rev() {
                let swap = random.next_u32_bounded((index + 1) as u32) as usize;
                buffers.destroyed.swap(index, swap);
            }
            for &position in &buffers.destroyed {
                if let Some(state) = read_block(self.view, &buffers.pending, position) {
                    buffers.pending.insert(position, BlockStateId::AIR);
                    writers
                        .block_sets
                        .write(block_update::remove_block(self.dimension, position));
                    writers.exploded_blocks.write(ExplodedBlock {
                        position,
                        state,
                        radius: power,
                        interaction,
                        instigator: request.instigator,
                    });
                }
            }
            reported = buffers.destroyed.len();
        } else if interaction == BlockInteraction::TriggerBlock {
            reported = affected
                .iter()
                .filter(|&&p| {
                    read_block(self.view, &buffers.pending, p)
                        .is_some_and(|s| !has_flag(s, BlockStateFlags::IS_AIR))
                })
                .count();
        }
        if request.fire {
            for &position in affected {
                let open = read_block(self.view, &buffers.pending, position)
                    .is_some_and(|s| has_flag(s, BlockStateFlags::IS_AIR));
                let solid = position
                    .y
                    .checked_sub(1)
                    .and_then(|y| {
                        read_block(
                            self.view,
                            &buffers.pending,
                            BlockPos::new(position.x, y, position.z),
                        )
                    })
                    .is_some_and(|s| has_flag(s, BlockStateFlags::IS_SOLID_RENDER));
                if random.next_u32_bounded(3) == 0 && open && solid {
                    buffers.pending.insert(position, self.fire_state);
                    writers.block_sets.write(BlockSetRequest {
                        new_state: self.fire_state,
                        ..block_update::remove_block(self.dimension, position)
                    });
                }
            }
        }
        reported
    }
}

fn send_explode_packets(
    request: &ExplosionRequest,
    power: f32,
    destroyed_count: usize,
    recipients: &[PacketTargetPlayer],
    packets: &mut MessageWriter<OutboundPlayerPacket>,
) {
    if recipients.is_empty() {
        return;
    }
    let particle = if power < 2.0 || request.block_interaction == BlockInteraction::None {
        ParticleOptions::Explosion
    } else {
        ParticleOptions::ExplosionEmitter
    };
    let entry = |particle, scaling| ExplosionParticleEntry {
        particle,
        scaling,
        speed: 1.0,
        weight: VarInt(1),
    };
    let block_particles = if request.block_interaction == BlockInteraction::TriggerBlock {
        Vec::new()
    } else {
        vec![
            entry(ParticleOptions::Poof, 0.5),
            entry(ParticleOptions::Smoke, 1.0),
        ]
    };
    let sound = Ref::Id(WireId::new(SoundEvent::EntityGenericExplode.id().number()));
    let base = ClientboundExplode {
        center: request.center,
        radius: power,
        block_count: i32::try_from(destroyed_count).unwrap_or(i32::MAX),
        player_knockback: None,
        explosion_particle: Some(particle),
        explosion_sound: (!request.silent).then_some(sound),
        block_particles,
    };
    for recipient in recipients {
        let mut packet = base.clone();
        packet.player_knockback = recipient.knockback;
        let target = PacketTarget::SinglePlayer(recipient.session);
        packets.write(OutboundPlayerPacket::explode(target, packet));
    }
}

pub(crate) fn process_explosions(
    mut requests: MessageReader<ExplosionRequest>,
    dimensions: Query<Entity, With<Dimension>>,
    world: WorldView,
    blocks: Option<Res<Blocks>>,
    physics: Option<Res<PhysicsTables>>,
    registries: Option<Res<CurrentRegistries>>,
    difficulty: Option<Res<ServerDifficulty>>,
    clock: Option<Res<BirthClock>>,
    players: Query<BlastPlayerQuery, With<Player>>,
    mut writers: ExplosionWriters,
    mut buffers: Local<ExplosionBuffers>,
) {
    let Some((dimension, view)) = dimensions
        .iter()
        .next()
        .and_then(|entity| Some((entity, world.get(entity)?)))
    else {
        requests.clear();
        return;
    };
    let Some(blocks) = blocks.as_deref() else {
        requests.clear();
        return;
    };
    let damage_id = |key| {
        registries
            .as_deref()
            .and_then(|table| table.id_of(DAMAGE_TYPE.location(), key))
            .map(u32::from)
    };
    let context = BlastContext {
        dimension,
        view: &view,
        blocks,
        collision: physics.as_deref().map(PhysicsTables::collision),
        fire_state: blocks.default_state_of(Block::Fire.id()),
        difficulty: match difficulty
            .as_deref()
            .map_or(SaveDifficulty::Normal, |entry| entry.0)
        {
            SaveDifficulty::Peaceful => Difficulty::Peaceful,
            SaveDifficulty::Easy => Difficulty::Easy,
            SaveDifficulty::Normal => Difficulty::Normal,
            SaveDifficulty::Hard => Difficulty::Hard,
        },
        tick: clock.as_deref().map_or(0, |entry| entry.0),
        base_damage: damage_id(damage_type_keys::EXPLOSION.location()),
        player_damage: damage_id(damage_type_keys::PLAYER_EXPLOSION.location()),
    };
    let buffers = &mut *buffers;
    buffers.pending.clear();
    buffers.hit_sequence = 0;
    for (index, request) in requests.read().enumerate() {
        let power = if request.power.is_finite() {
            request.power.clamp(0.0, MAX_TNT_EXPLOSION_POWER)
        } else {
            0.0
        };
        let mut random = seeded_random(request.center, context.tick, index);
        buffers.damage_targets.clear();
        buffers.player_packets.clear();
        buffers.destroyed.clear();
        context.assess_player_impacts(request, power, &players, buffers);
        if !buffers.damage_targets.is_empty() {
            context.push_hits(request, index, buffers, writers.pending_hits.as_deref_mut());
        }
        let reported = if request.block_interaction.collects_blocks() || request.fire {
            context.explode_blocks(request, power, &mut random, buffers, &mut writers)
        } else {
            0
        };
        send_explode_packets(
            request,
            power,
            reported,
            &buffers.player_packets,
            &mut writers.packets,
        );
    }
}
