use core::mem;

use bevy_app::{App, FixedUpdate, Plugin};
use bevy_ecs::prelude::{
    Added, Changed, Commands, DetectChanges, Entity, Has, IntoScheduleConfigs, Local, Message,
    MessageReader, MessageWriter, Or, Query, Res, ResMut, Resource, With,
};
use bevy_ecs::query::QueryData;
use bevy_ecs::schedule::common_conditions;
use bevy_ecs::system::SystemParam;
use glam::DVec3;
use mcrs_minecraft_beds::{
    self as beds, BED_EXPLOSION_SPEC, BedFacing, BedPair, BedPart, BedRuleCondition, BedRuleSpec,
    BedState, BedUseOutcome, EXPLODING_BED_RULE, OVERWORLD_BED_RULE, OVERWORLD_STRAW_BED_RULE,
    SleepCheckInput, SleepRejection, WorldPoint,
};
use mcrs_minecraft_block::block_keys::Block;
use mcrs_minecraft_block::block_tag_keys;
use mcrs_minecraft_block::definition::{BlockEntry, Blocks};
use mcrs_minecraft_core::Direction;
use mcrs_minecraft_dimension::{Dimension as DimensionKey, dimension_keys};
use mcrs_minecraft_dimension_environment::environment::{DimensionAttributes, EnvironmentContext};
use mcrs_minecraft_engine_block::{
    self as engine_block, BlockBreakSet, BlockSimulationSet, UseItemOnRequest,
};
use mcrs_minecraft_engine_item::{Selected, Slots, StackCommandsExt};
use mcrs_minecraft_engine_player::{
    Ints, PlayerBody, PlayerFileState, Respawn, ShiftKey, SwingPlayer, UnloadedClient,
};
use mcrs_minecraft_engine_shared::{self as engine_shared, OutboundPlayerPacket, PacketPayload};
use mcrs_minecraft_engine_world::block_update::{self, BlockPlaced, BlockSetRequest};
use mcrs_minecraft_engine_world::entity::physics::Transform;
use mcrs_minecraft_engine_world::entity::player::Player;
use mcrs_minecraft_engine_world::session::{Owner, PlayerSession};
use mcrs_minecraft_engine_world::tick::TickSet;
use mcrs_minecraft_engine_world::world::dimension::{Dimension, DimensionTypeId, InDimension};
use mcrs_minecraft_engine_world::world::storage::section::SectionIndex;
use mcrs_minecraft_engine_world::world::storage::view::{DimensionView, WorldView};
use mcrs_minecraft_environment::environment_attribute_keys::EnvironmentAttribute;
use mcrs_minecraft_environment::{AttributeValue, BedRuleCondition as EnvironmentBedCondition};
use mcrs_minecraft_game_mode::{GameMode, PlayerGameMode};
use mcrs_minecraft_inventory_player::OFF_HAND;
use mcrs_minecraft_item::Items;
use mcrs_minecraft_item_component::{Count, Kind};
use mcrs_minecraft_physics::Aabb;
use mcrs_minecraft_protocol_game::block::BlockStateNumber;
use mcrs_minecraft_protocol_game::clientbound::{
    ClientboundBlockUpdate, ClientboundSystemChatPacket,
};
use mcrs_minecraft_protocol_game::{Hand, SwingAnimationKind};
use mcrs_minecraft_registries::CurrentRegistries;
use mcrs_minecraft_resource::{Id, ResourceKeyBuf};
use mcrs_minecraft_text::{RawText, Text};
use mcrs_minecraft_vanilla_block_place::{self as block_place, Spot};
use mcrs_minecraft_volume::{BlockVolume, Volume};
use mcrs_voxel::{BlockPos, BlockStateId};
use rustc_hash::FxHashMap;

const OVERWORLD_KEY: &str = "minecraft:overworld";
const DAYLIGHT_SKY_LEVEL: f32 = 15.0;
const FACINGS: [(&str, BedFacing); 4] = [
    ("north", BedFacing::North),
    ("south", BedFacing::South),
    ("west", BedFacing::West),
    ("east", BedFacing::East),
];

type BedStateMap = FxHashMap<BlockStateId, BedBlockEntry>;
type DimensionBedMap = FxHashMap<Entity, DimensionBedConfiguration>;

#[derive(Message, Clone, Copy, Debug, PartialEq)]
#[non_exhaustive]
pub struct BedExplosionRequest {
    pub dimension: Entity,
    pub center: DVec3,
    pub power: f32,
    pub fire: bool,
}

const _: () = assert!(
    mem::align_of::<BedExplosionRequest>() == 8 && mem::size_of::<BedExplosionRequest>() == 40,
    "BedExplosionRequest must stay 8-byte aligned and 40 bytes",
);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct BedBlockEntry {
    pub block: Id<Block>,
    pub is_straw: bool,
    pub state: BedState,
}

const _: () = assert!(
    mem::align_of::<BedBlockEntry>() == 2 && mem::size_of::<BedBlockEntry>() == 6,
    "BedBlockEntry must stay 2-byte aligned and 6 bytes",
);

#[derive(Resource, Clone, Debug, Default, PartialEq, Eq)]
pub struct BedBlockTable(BedStateMap);

impl BedBlockTable {
    #[must_use]
    pub fn get(&self, state: BlockStateId) -> Option<BedBlockEntry> {
        self.0.get(&state).copied()
    }
}

#[derive(Clone, Debug)]
struct DimensionBedConfiguration {
    dimension_key: String,
    bed_rule: BedRuleSpec,
    straw_bed_rule: BedRuleSpec,
}

#[derive(Resource, Clone, Debug, Default)]
pub struct BakedDimensionBeds(DimensionBedMap);

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct VanillaBedsPlugin;

const _: () = assert!(
    mem::align_of::<VanillaBedsPlugin>() == 1 && mem::size_of::<VanillaBedsPlugin>() == 0,
    "VanillaBedsPlugin must stay 1-byte aligned and zero bytes",
);

impl Plugin for VanillaBedsPlugin {
    fn build(&self, app: &mut App) {
        let _ = app.try_register_required_components::<Player, PlayerFileState>();
        app.init_resource::<BedBlockTable>()
            .init_resource::<BakedDimensionBeds>()
            .add_message::<UseItemOnRequest>()
            .add_message::<BlockSetRequest>()
            .add_message::<BlockPlaced>()
            .add_message::<OutboundPlayerPacket>()
            .add_message::<SwingPlayer>()
            .add_message::<BedExplosionRequest>()
            .add_systems(
                FixedUpdate,
                (
                    bake_tables
                        .run_if(tables_need_bake)
                        .in_set(TickSet::DomainInput),
                    bake_dimensions
                        .run_if(dimensions_need_bake)
                        .in_set(TickSet::DomainInput),
                    use_bed_item
                        .run_if(common_conditions::on_message::<UseItemOnRequest>)
                        .in_set(TickSet::ClientInput)
                        .after(BlockBreakSet),
                    partner_break
                        .run_if(common_conditions::on_message::<BlockPlaced>)
                        .in_set(TickSet::WorldWrite)
                        .after(BlockSimulationSet),
                ),
            );
    }
}

type DimensionChanged = Or<(
    Changed<DimensionTypeId>,
    Changed<ResourceKeyBuf<DimensionKey>>,
)>;
type DimensionBakeFilter = (With<Dimension>, Or<(Added<Dimension>, DimensionChanged)>);

#[derive(QueryData)]
struct DimensionBedQuery {
    entity: Entity,
    key: Option<&'static ResourceKeyBuf<DimensionKey>>,
    dimension_type: Option<&'static DimensionTypeId>,
}

#[cfg_attr(mcrs_lint, mcrs::event_condition)]
fn tables_need_bake(
    registries: Option<Res<CurrentRegistries>>,
    blocks: Option<Res<Blocks>>,
) -> bool {
    registries
        .zip(blocks)
        .is_some_and(|(registries, blocks)| registries.is_changed() || blocks.is_changed())
}

#[cfg_attr(mcrs_lint, mcrs::event_condition)]
fn dimensions_need_bake(
    registries: Option<Res<CurrentRegistries>>,
    changed: Query<(), DimensionBakeFilter>,
) -> bool {
    !changed.is_empty() || registries.is_some_and(|registry| registry.is_changed())
}

fn bed_at(
    view: &DimensionView<'_>,
    table: &BedBlockTable,
    block_position: BlockPos,
) -> Option<BedBlockEntry> {
    view.block(block_position)
        .ok()
        .and_then(|state| table.get(state))
}

fn rule_for_entry(
    configuration: Option<&DimensionBedConfiguration>,
    bed: BedBlockEntry,
) -> BedRuleSpec {
    match (configuration, bed.is_straw) {
        (Some(item), true) => item.straw_bed_rule,
        (Some(item), false) => item.bed_rule,
        (None, true) => OVERWORLD_STRAW_BED_RULE,
        (None, false) => OVERWORLD_BED_RULE,
    }
}

fn bake_tables(
    registries: Res<CurrentRegistries>,
    blocks: Res<Blocks>,
    mut table: ResMut<BedBlockTable>,
    mut scratch: Local<BedStateMap>,
) {
    scratch.clear();
    let tags = registries.tags::<Block>();
    let beds_tag = tags.as_ref().and_then(|map| map.id(block_tag_keys::BEDS));
    for entry in blocks.blocks() {
        let Some(block) = blocks.block_index(entry.base_state_id) else {
            continue;
        };
        let is_straw = entry.identifier.as_str() == Block::StrawBed.as_static_str();
        let in_tag = tags
            .as_ref()
            .zip(beds_tag)
            .is_some_and(|(map, tag)| map.contains(tag, block));
        if !is_straw && !in_tag {
            continue;
        }
        for (facing_name, facing) in FACINGS {
            for (part_name, part) in [("foot", BedPart::Foot), ("head", BedPart::Head)] {
                for (occupied_name, occupied) in [("false", false), ("true", true)] {
                    if let Some(state_id) = bed_state(entry, part_name, facing_name, occupied_name)
                    {
                        let state = BedState {
                            facing,
                            part,
                            occupied,
                        };
                        scratch.insert(
                            state_id,
                            BedBlockEntry {
                                block,
                                is_straw,
                                state,
                            },
                        );
                    }
                }
            }
        }
    }
    if table.0 != *scratch {
        mem::swap(&mut table.0, &mut *scratch);
    }
}

fn bake_dimensions(
    registries: Option<Res<CurrentRegistries>>,
    dimensions: Query<DimensionBedQuery, With<Dimension>>,
    mut baked: ResMut<BakedDimensionBeds>,
) {
    baked.0.clear();
    let registries = registries.as_deref();
    let context = EnvironmentContext { ticks: &[] };
    let convert = |condition| match condition {
        EnvironmentBedCondition::Always => BedRuleCondition::Always,
        EnvironmentBedCondition::WhenDark => BedRuleCondition::WhenDark,
        EnvironmentBedCondition::Never => BedRuleCondition::Never,
    };
    for dimension in dimensions.iter() {
        let exploding = dimension.key.is_some_and(|item| {
            *item == dimension_keys::THE_NETHER || *item == dimension_keys::THE_END
        });
        let attributes = registries
            .zip(dimension.key)
            .zip(dimension.dimension_type)
            .and_then(|((registry, key), dimension_type)| {
                DimensionAttributes::of_dimension(registry, key, dimension_type.0).ok()
            });
        let read = |attribute, fallback: BedRuleSpec| {
            let default_rule = if exploding {
                EXPLODING_BED_RULE
            } else {
                fallback
            };
            let value = attributes
                .as_ref()
                .and_then(|map| map.value(attribute, &context));
            let Some(AttributeValue::BedRule(rule)) = value else {
                return default_rule;
            };
            BedRuleSpec {
                can_sleep: convert(rule.can_sleep),
                can_set_spawn: convert(rule.can_set_spawn),
                destroy_on_use: rule.destroy_on_use,
                destroy_on_leave: rule.destroy_on_leave,
            }
        };
        let key_name = dimension.key.map_or_else(
            || OVERWORLD_KEY.to_owned(),
            |item| item.location().to_string(),
        );
        let bed_rule = read(EnvironmentAttribute::GameplayBedRule, OVERWORLD_BED_RULE);
        let straw_bed_rule = read(
            EnvironmentAttribute::GameplayStrawBedRule,
            OVERWORLD_STRAW_BED_RULE,
        );
        let configuration = DimensionBedConfiguration {
            dimension_key: key_name,
            bed_rule,
            straw_bed_rule,
        };
        baked.0.insert(dimension.entity, configuration);
    }
}

#[derive(SystemParam)]
struct BedEnvironment<'w, 's> {
    world: WorldView<'w, 's>,
    table: Res<'w, BedBlockTable>,
    beds: Res<'w, BakedDimensionBeds>,
    definitions: Option<Res<'w, Blocks>>,
    items: Option<Res<'w, Items>>,
}

#[derive(SystemParam)]
struct BedOutput<'w, 's> {
    packets: MessageWriter<'w, OutboundPlayerPacket>,
    blocks: MessageWriter<'w, BlockSetRequest>,
    swings: MessageWriter<'w, SwingPlayer>,
    explosions: MessageWriter<'w, BedExplosionRequest>,
    commands: Commands<'w, 's>,
}

fn write_block(
    output: &mut BedOutput<'_, '_>,
    dimension: Entity,
    session: PlayerSession,
    block_position: BlockPos,
    state: BlockStateId,
) {
    let mut request = block_update::remove_block(dimension, block_position);
    request.new_state = state;
    output.blocks.write(request);
    let payload = PacketPayload::BlockUpdate(ClientboundBlockUpdate {
        block_pos: block_position,
        block_state_id: BlockStateNumber(state.number()),
    });
    output.packets.write(engine_shared::to(session, payload));
}

#[derive(QueryData)]
#[query_data(mutable)]
struct BedPlayer {
    owner: &'static Owner,
    mode: &'static PlayerGameMode,
    body: PlayerBody,
    dimension: &'static InDimension,
    transform: &'static Transform,
    file_state: &'static mut PlayerFileState,
    shift: &'static ShiftKey,
    slots: Option<&'static Slots>,
    selected: Option<&'static Selected>,
    unloaded: Has<UnloadedClient>,
}

fn use_bed_item(
    mut requests: MessageReader<UseItemOnRequest>,
    mut actors: Query<BedPlayer, With<Player>>,
    stacks: Query<&Kind, With<Count>>,
    environment: BedEnvironment,
    mut output: BedOutput,
    mut handled: Local<Vec<Entity>>,
    mut exploded: Local<Vec<BlockPos>>,
) {
    handled.clear();
    exploded.clear();
    for request in requests.read() {
        let cursor = request.cursor.to_array();
        let valid =
            request.sequence.0 >= 0 && cursor.iter().all(|value| (-0.5..=1.5).contains(value));
        if !valid || handled.contains(&request.entity) {
            continue;
        }
        let Ok(actor) = actors.get(request.entity) else {
            continue;
        };
        if actor.unloaded || actor.mode.0 == GameMode::Spectator {
            continue;
        }
        let eye = engine_block::eye_position(actor.transform.translation, actor.body.dimensions());
        let reached = engine_block::reach(actor.body.attributes)
            .is_some_and(|limit| engine_block::in_reach(eye, request.block_pos, limit));
        if !reached {
            continue;
        }
        let Some(view) = environment.world.get(actor.dimension.0) else {
            continue;
        };
        let held = [Hand::Main, Hand::Off].into_iter().any(|hand| {
            held_slot(hand, actor.selected, actor.slots).is_some_and(|item| stacks.contains(item))
        });
        let bed = if actor.shift.0 && held {
            None
        } else {
            bed_at(&view, &environment.table, request.block_pos)
        };
        if let Some(bed_entry) = bed {
            handled.push(request.entity);
            interact_bed(
                request,
                bed_entry,
                actors.reborrow(),
                &environment,
                &mut output,
                &mut exploded,
            );
        } else if place_bed(request, &actors, &stacks, &environment, &mut output).is_some() {
            handled.push(request.entity);
        }
    }
}

fn interact_bed(
    request: &UseItemOnRequest,
    bed: BedBlockEntry,
    mut actors: Query<BedPlayer, With<Player>>,
    environment: &BedEnvironment<'_, '_>,
    output: &mut BedOutput<'_, '_>,
    exploded: &mut Vec<BlockPos>,
) {
    let Ok(mut actor) = actors.get_mut(request.entity) else {
        return;
    };
    let (dimension, session) = (actor.dimension.0, actor.owner.0);
    let pair = BedPair::from_block(request.block_pos, bed.state);
    let configuration = environment.beds.0.get(&dimension);
    let rule = rule_for_entry(configuration, bed);
    let mut input = SleepCheckInput::new(rule, DAYLIGHT_SKY_LEVEL);
    input.occupied = bed.state.occupied;
    let point = actor.transform.translation;
    let world_point = WorldPoint {
        x: point.x,
        y: point.y,
        z: point.z,
    };
    input.within_reach = beds::bed_in_reach(world_point, pair);
    let outcome = beds::evaluate_bed_use(&input);
    let swing = SwingPlayer::new(request.entity, request.hand, SwingAnimationKind::Whack, 6);
    if matches!(outcome, BedUseOutcome::Explode) {
        if !exploded.contains(&pair.head) {
            exploded.push(pair.head);
            write_block(output, dimension, session, pair.head, BlockStateId::AIR);
            write_block(output, dimension, session, pair.foot, BlockStateId::AIR);
            let origin = beds::explosion_origin(pair.head);
            output.explosions.write(BedExplosionRequest {
                dimension,
                center: DVec3::new(origin.x, origin.y, origin.z),
                power: BED_EXPLOSION_SPEC.power,
                fire: BED_EXPLOSION_SPEC.creates_fire,
            });
            output.swings.write(swing);
        }
        return;
    }
    let (sets_spawn, should_swing) = match outcome {
        BedUseOutcome::Rejected { reason, sets_spawn } => {
            (sets_spawn, reason != SleepRejection::TooFarAway)
        }
        BedUseOutcome::SleepStarted => (
            beds::can_condition_pass(rule.can_set_spawn, DAYLIGHT_SKY_LEVEL),
            true,
        ),
        _ => (false, true),
    };
    if sets_spawn {
        let dimension = configuration
            .map_or(OVERWORLD_KEY, |item| item.dimension_key.as_str())
            .to_owned();
        let position = Ints([pair.head.x, pair.head.y, pair.head.z]);
        let target = Respawn {
            dimension,
            pos: position,
            yaw: 0.0,
            pitch: 0.0,
            forced: false,
        };
        if actor.file_state.respawn.as_ref() != Some(&target) {
            actor.file_state.respawn = Some(target);
            let text: Text = Text::translate("block.minecraft.set_spawn", Vec::new());
            if let Ok(content) = RawText::from_text(&text) {
                let chat = ClientboundSystemChatPacket {
                    content,
                    overlay: false,
                };
                let payload = PacketPayload::SystemChat(chat);
                output.packets.write(engine_shared::to(session, payload));
            }
        }
    }
    if should_swing {
        output.swings.write(swing);
    }
}

fn place_bed(
    request: &UseItemOnRequest,
    actors: &Query<BedPlayer, With<Player>>,
    stacks: &Query<&Kind, With<Count>>,
    environment: &BedEnvironment<'_, '_>,
    output: &mut BedOutput<'_, '_>,
) -> Option<()> {
    let definitions = environment.definitions.as_deref()?;
    let items = environment.items.as_deref()?;
    let actor = actors.get(request.entity).ok()?;
    if actor.mode.0 == GameMode::Adventure {
        return None;
    }
    let view = environment.world.get(actor.dimension.0)?;
    let clicked = view.block(request.block_pos).ok()?;
    let stack = held_slot(request.hand, actor.selected, actor.slots)?;
    let kind = stacks.get(stack).ok()?;
    let block_state = items.get(Id::checked(kind.0, items.len())?)?.block_placer?;
    let block_identifier = definitions.block_index(block_state)?;
    let entry = definitions.entry(block_identifier)?;
    environment.table.get(entry.default_state_id)?;
    let spot_ok =
        |state, spot| block_place::replaceable(definitions, state, block_identifier, spot);
    let can_place_at = |position| {
        view.block(position)
            .ok()
            .is_some_and(|state| spot_ok(state, Spot::Adjacent))
    };
    let adjacent = request.block_pos + request.face.normal();
    let foot = spot_ok(clicked, Spot::Clicked)
        .then_some(request.block_pos)
        .or_else(|| can_place_at(adjacent).then_some(adjacent))?;
    let (facing, facing_name) = match Direction::from_y_rot(actor.transform.rotation.yaw()) {
        Direction::North => (BedFacing::North, "north"),
        Direction::South => (BedFacing::South, "south"),
        Direction::West => (BedFacing::West, "west"),
        _ => (BedFacing::East, "east"),
    };
    let pair = BedPair::from_placement(foot, facing);
    let range = view.bounds().min.y..=view.bounds().max.y;
    let in_bounds = range.contains(&pair.foot.y) && range.contains(&pair.head.y);
    let (new_foot, new_head) = (
        bed_state(entry, "foot", facing_name, "false")?,
        bed_state(entry, "head", facing_name, "false")?,
    );
    let (dimension, session) = (actor.dimension.0, actor.owner.0);
    if !in_bounds
        || !can_place_at(pair.head)
        || overlaps_any_player(dimension, definitions, &pair, (new_foot, new_head), actors)
    {
        return None;
    }
    if actor.mode.0 != GameMode::Creative {
        output.commands.entity(stack).consume(1);
    }
    write_block(output, dimension, session, pair.foot, new_foot);
    write_block(output, dimension, session, pair.head, new_head);
    let swing = SwingPlayer::new(request.entity, request.hand, SwingAnimationKind::Whack, 6);
    output.swings.write(swing);
    Some(())
}

fn partner_break(
    mut placed: MessageReader<BlockPlaced>,
    dimensions: Query<(Entity, &SectionIndex), With<Dimension>>,
    world: WorldView,
    table: Res<BedBlockTable>,
    mut requests: MessageWriter<BlockSetRequest>,
) {
    for event in placed.read() {
        let Some(old_bed) = table.get(event.old_state) else {
            continue;
        };
        let unchanged = table.get(event.new_state).is_some_and(|next| {
            next.block == old_bed.block
                && next.state.facing == old_bed.state.facing
                && next.state.part == old_bed.state.part
        });
        let partner = old_bed.state.partner_pos(event.block_pos);
        if !unchanged
            && let Some((dimension, _)) = dimensions
                .iter()
                .find(|(_, index)| index.get(event.chunk_pos) == Some(event.chunk))
            && let Some(view) = world.get(dimension)
            && let Some(partner_bed) = bed_at(&view, &table, partner)
            && partner_bed.block == old_bed.block
            && old_bed.state.is_expected_partner(partner_bed.state)
        {
            requests.write(block_update::remove_block(dimension, partner));
        }
    }
}

fn bed_state(entry: &BlockEntry, part: &str, facing: &str, occupied: &str) -> Option<BlockStateId> {
    let base = entry.with_text(entry.default_state_id, "part", part)?;
    let faced = entry.with_text(base, "facing", facing)?;
    entry.with_text(faced, "occupied", occupied)
}

fn held_slot(hand: Hand, selected: Option<&Selected>, slots: Option<&Slots>) -> Option<Entity> {
    let index = match hand {
        Hand::Main => usize::from(selected?.0),
        Hand::Off => usize::from(OFF_HAND),
    };
    slots?.get(index)
}

fn state_overlaps(definitions: &Blocks, at: BlockPos, state: BlockStateId, body: &Aabb) -> bool {
    let origin = at.as_dvec3();
    definitions
        .shape(definitions.state(state).collision_shape)
        .iter()
        .any(|box_part| {
            let min = origin + box_part.min.as_dvec3();
            Aabb::new(min, origin + box_part.max.as_dvec3()).intersects(body)
        })
}

fn overlaps_any_player(
    dimension: Entity,
    definitions: &Blocks,
    pair: &BedPair,
    states: (BlockStateId, BlockStateId),
    actors: &Query<BedPlayer, With<Player>>,
) -> bool {
    actors.iter().any(|actor| {
        let size = actor.body.dimensions();
        let body = Aabb::of_body(actor.transform.translation, size.width, size.height);
        !actor.unloaded
            && actor.dimension.0 == dimension
            && actor.mode.0 != GameMode::Spectator
            && (state_overlaps(definitions, pair.foot, states.0, &body)
                || state_overlaps(definitions, pair.head, states.1, &body))
    })
}
