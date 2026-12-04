use core::mem;

use bevy_app::{App, FixedUpdate, Plugin};
use bevy_ecs::lifecycle::{Add, Remove};
use bevy_ecs::prelude::{
    Commands, Component, Entity, IntoScheduleConfigs, Local, MessageReader, On, Query, Res, ResMut,
    Resource, SystemSet, With, Without,
};
use bevy_ecs::query::QueryData;
use bevy_ecs::schedule::common_conditions;
use bevy_ecs::system::SystemParam;
use bevy_math::DVec3;
use mcrs_minecraft_block::block_keys::Block;
use mcrs_minecraft_block::definition::schema::PropertyValue;
use mcrs_minecraft_block::definition::{BlockDefinitions, BlockStateFlags, Blocks};
use mcrs_minecraft_containers::{
    self as containers, ChestHalf, ChestSpan, ChestType, Clearance, ContainerFacing, ContainerKind,
    ContainerLayout, ContainerMenuKind, ObstructionRule,
};
use mcrs_minecraft_damage::Vitals;
use mcrs_minecraft_engine_block::{
    self as engine_block, BlockBreakSet, BlockSimulationSet, UseItemOnRequest,
};
use mcrs_minecraft_engine_inventory_menu::{
    MenuButtons, MenuCommandsExt, MenuOpened, MenuParts, MenuTitle,
};
use mcrs_minecraft_engine_item::{Gate, Selected, SlotAccess, SlotPolicy, Slots};
use mcrs_minecraft_engine_player::{PlayerBody, ShiftKey, UnloadedClient};
use mcrs_minecraft_engine_world::entity::physics::Transform;
use mcrs_minecraft_engine_world::entity::player::Player;
use mcrs_minecraft_engine_world::tick::{GameTickSystems, TickSet};
use mcrs_minecraft_engine_world::world::dimension::InDimension;
use mcrs_minecraft_engine_world::world::storage::block_entity::BlockEntityPos;
use mcrs_minecraft_engine_world::world::storage::view::{DimensionView, WorldView};
use mcrs_minecraft_inventory_menu::{
    MenuEntry, MenuLayout, MenuOrder, MenuRange, Route, RouteWhen,
};
use mcrs_minecraft_inventory_player::OFF_HAND;
use mcrs_minecraft_menu_key::menu_keys::MenuType;
use mcrs_minecraft_protocol_game::Hand;
use mcrs_minecraft_resource::Id;
use mcrs_minecraft_text::Text;
use mcrs_minecraft_vanilla_inventory::InventorySet;
use mcrs_minecraft_volume::BlockVolume;
use mcrs_voxel::{BlockPos, BlockStateId};
use rustc_hash::FxHashMap;

#[non_exhaustive]
#[derive(SystemSet, Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ContainerSet {
    Input,
    Sync,
    Monitor,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct VanillaContainersPlugin;

impl Plugin for VanillaContainersPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<ContainerIndex>()
            .add_observer(on_add_block_entity_position)
            .add_observer(on_remove_block_entity_position)
            .add_observer(on_menu_opened)
            .configure_sets(
                FixedUpdate,
                (
                    ContainerSet::Input
                        .in_set(TickSet::ClientInput)
                        .after(InventorySet::Input)
                        .after(BlockBreakSet),
                    ContainerSet::Sync
                        .in_set(TickSet::WorldWrite)
                        .before(BlockSimulationSet),
                    ContainerSet::Monitor
                        .in_set(GameTickSystems)
                        .in_set(TickSet::WorldWrite)
                        .after(BlockSimulationSet),
                ),
            )
            .add_systems(
                FixedUpdate,
                (
                    handle_use_item_on
                        .run_if(common_conditions::on_message::<UseItemOnRequest>)
                        .in_set(ContainerSet::Input),
                    close_invalid_views
                        .run_if(common_conditions::any_with_component::<ActiveContainerView>)
                        .in_set(ContainerSet::Monitor),
                ),
            );
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ContainerHalfTarget {
    pub position: BlockPos,
    pub block: Id<Block>,
}

const _: () = {
    assert!(
        mem::size_of::<ContainerHalfTarget>() == 16,
        "target is sixteen bytes"
    );
    assert!(
        mem::align_of::<ContainerHalfTarget>() == 4,
        "target aligns four bytes"
    );
};

#[derive(Component, Clone, Copy, Debug, PartialEq, Eq)]
pub struct ContainerBlock {
    pub kind: ContainerKind,
    pub dimension: Entity,
    pub position: BlockPos,
    pub block: Id<Block>,
}

#[derive(Component, Clone, Debug, PartialEq)]
pub struct ContainerCustomName(pub Text);

#[derive(Resource, Default, Debug)]
pub struct ContainerIndex {
    entries: FxHashMap<(Entity, BlockPos), Entity>,
}

impl ContainerIndex {
    #[must_use]
    pub fn get(&self, dimension: Entity, position: BlockPos) -> Option<Entity> {
        self.entries.get(&(dimension, position)).copied()
    }

    fn insert(&mut self, dimension: Entity, position: BlockPos, entity: Entity) {
        self.entries.insert((dimension, position), entity);
    }

    fn remove_if_matches(&mut self, dimension: Entity, position: BlockPos, entity: Entity) {
        if self.get(dimension, position) == Some(entity) {
            self.entries.remove(&(dimension, position));
        }
    }
}

#[non_exhaustive]
#[derive(Component, Clone, Debug)]
#[component(storage = "SparseSet")]
pub struct ActiveContainerView {
    pub viewer: Entity,
    pub dimension: Entity,
    pub primary: Entity,
    pub primary_target: ContainerHalfTarget,
    pub secondary_target: Option<ContainerHalfTarget>,
    pub layout: ContainerLayout,
}

#[derive(Component, Clone, Debug)]
#[component(storage = "SparseSet")]
struct PendingOpenContainer(ActiveContainerView);

#[derive(Clone, Copy)]
struct ContainerHalf {
    target: ContainerHalfTarget,
    half: ChestHalf,
}

struct OpenTarget {
    layout: ContainerLayout,
    primary: ContainerHalf,
    secondary: Option<ContainerHalf>,
}

#[derive(QueryData)]
struct HolderRow {
    container: Option<&'static ContainerBlock>,
    slots: Option<&'static Slots>,
    custom_name: Option<&'static ContainerCustomName>,
}

#[derive(QueryData)]
struct ActiveViewerData {
    transform: &'static Transform,
    dimension: &'static InDimension,
    body: PlayerBody,
    vitals: Option<&'static Vitals>,
}

#[derive(QueryData)]
struct OpenPlayerData {
    viewer: ActiveViewerData,
    shift: Option<&'static ShiftKey>,
    slots: Option<&'static Slots>,
    selected: Option<&'static Selected>,
}

#[derive(SystemParam)]
struct HolderContext<'w, 's> {
    index: ResMut<'w, ContainerIndex>,
    holders: Query<'w, 's, HolderRow>,
    commands: Commands<'w, 's>,
}

impl HolderContext<'_, '_> {
    fn ensure(
        &mut self,
        dimension: Entity,
        target: ContainerHalfTarget,
        kind: ContainerKind,
    ) -> (Entity, Option<Text>) {
        let existing = self.index.get(dimension, target.position);
        let row = existing.and_then(|entity| self.holders.get(entity).ok());
        let has_container = row.as_ref().is_some_and(|entry| entry.container.is_some());
        let has_slots = row.as_ref().is_some_and(|entry| entry.slots.is_some());
        let custom_name = row.and_then(|entry| entry.custom_name.map(|name| name.0.clone()));
        let entity = existing.unwrap_or_else(|| {
            let bundle = (BlockEntityPos(target.position), InDimension(dimension));
            let spawned = self.commands.spawn(bundle).id();
            self.index.insert(dimension, target.position, spawned);
            spawned
        });
        let mut holder = self.commands.entity(entity);
        if !has_container {
            holder.insert(ContainerBlock {
                kind,
                dimension,
                position: target.position,
                block: target.block,
            });
        }
        if !has_slots {
            let count =
                usize::from(containers::classify_container(kind, ChestSpan::Single).slot_count);
            let policy = SlotPolicy::uniform(SlotAccess {
                limit: 99,
                take: Gate::Permits,
                place: Gate::Permits,
            });
            holder.insert((Slots::new(count), policy));
        }
        (entity, custom_name)
    }

    fn open_container(&mut self, opener: Entity, dimension: Entity, open_target: &OpenTarget) {
        let span = open_target
            .secondary
            .map_or(ChestSpan::Single, |_| ChestSpan::Double);
        let Some(layout) = menu_layout_for(open_target.layout.menu, span) else {
            return;
        };
        let default_title = Text::translate(open_target.layout.default_title_key, []);
        let first_target = open_target.primary.target;
        let (first, first_name) =
            self.ensure(dimension, first_target, open_target.primary.half.kind);
        let (parts, title) = match open_target.secondary {
            Some(secondary) => {
                let (second, second_name) =
                    self.ensure(dimension, secondary.target, secondary.half.kind);
                (
                    MenuParts::new([first, second, opener]),
                    first_name.or(second_name).unwrap_or(default_title),
                )
            }
            None => (
                MenuParts::new([first, opener]),
                first_name.unwrap_or(default_title),
            ),
        };
        let Some(parts) = parts else {
            return;
        };
        let view = ActiveContainerView {
            viewer: opener,
            dimension,
            primary: first,
            primary_target: first_target,
            secondary_target: open_target.secondary.map(|secondary| secondary.target),
            layout: open_target.layout,
        };
        self.commands
            .entity(opener)
            .insert(PendingOpenContainer(view))
            .open_titled_menu(layout, parts, MenuButtons::default(), MenuTitle(title))
            .remove::<PendingOpenContainer>();
    }
}

fn on_add_block_entity_position(
    added: On<Add<BlockEntityPos>>,
    positions: Query<(&BlockEntityPos, &InDimension)>,
    mut index: ResMut<ContainerIndex>,
) {
    if let Ok((position, dimension)) = positions.get(added.entity) {
        index.insert(dimension.0, position.0, added.entity);
    }
}

fn on_remove_block_entity_position(
    removed: On<Remove<BlockEntityPos>>,
    positions: Query<(&BlockEntityPos, &InDimension)>,
    mut index: ResMut<ContainerIndex>,
) {
    if let Ok((position, dimension)) = positions.get(removed.entity) {
        index.remove_if_matches(dimension.0, position.0, removed.entity);
    }
}

#[must_use]
fn viewer_reach(viewer: &ActiveViewerDataItem<'_, '_>, bonus: f64) -> Option<(DVec3, f64)> {
    let alive = viewer
        .vitals
        .is_none_or(|health| health.has_health() && health.is_alive());
    if !alive {
        return None;
    }
    let eye = engine_block::eye_position(viewer.transform.translation, viewer.body.dimensions());
    Some((eye, engine_block::reach(viewer.body.attributes)? + bonus))
}

#[must_use]
fn inspect_state(
    blocks: &BlockDefinitions,
    position: BlockPos,
    state: BlockStateId,
) -> Option<ContainerHalf> {
    let entry = blocks.owner(state)?;
    let kind = ContainerKind::from_block_id(entry.identifier.as_str())?;
    if matches!(kind, ContainerKind::EnderChest) {
        return None;
    }
    let block = blocks.block_index(state)?;
    let text = |property: &str| match entry.value_of(state, property) {
        Some(PropertyValue::Str(value)) => Some(value.as_ref()),
        _ => None,
    };
    let facing = text("facing")
        .and_then(ContainerFacing::from_name)
        .unwrap_or(ContainerFacing::North);
    let chest_type = match text("type") {
        Some("left") => ChestType::Left,
        Some("right") => ChestType::Right,
        _ => ChestType::Single,
    };
    let half = ChestHalf {
        pos: position,
        kind,
        facing,
        chest_type,
    };
    Some(ContainerHalf {
        target: ContainerHalfTarget { position, block },
        half,
    })
}

#[must_use]
fn clearance_at(view: &DimensionView<'_>, blocks: &BlockDefinitions, half: ChestHalf) -> Clearance {
    let Some(state) = containers::obstructing_pos(half.pos, half.kind, half.facing)
        .and_then(|spot| view.block(spot).ok())
    else {
        return Clearance::Clear;
    };
    let data = blocks.state(state);
    let blocked = match containers::obstruction_rule(half.kind) {
        ObstructionRule::FacingNeighbor => !blocks.shape(data.collision_shape).is_empty(),
        ObstructionRule::BlockAbove => data.flags.contains(BlockStateFlags::REDSTONE_CONDUCTOR),
        _ => false,
    };
    if blocked {
        Clearance::Blocked
    } else {
        Clearance::Clear
    }
}

#[must_use]
fn resolve_target(
    view: &DimensionView<'_>,
    blocks: &BlockDefinitions,
    position: BlockPos,
) -> Option<OpenTarget> {
    let clicked = inspect_state(blocks, position, view.block(position).ok()?)?;
    let half = clicked.half;
    let can_pair = half.kind.supports_double_pairing()
        && matches!(half.chest_type, ChestType::Left | ChestType::Right);
    let paired = can_pair
        .then(|| containers::partner_pos(position, half.facing, half.chest_type))
        .flatten()
        .and_then(|other| inspect_state(blocks, other, view.block(other).ok()?))
        .filter(|other| containers::can_pair_halves(half, other.half));
    if let Some(other) = paired {
        let (primary, secondary) = if half.chest_type == ChestType::Right {
            (clicked, other)
        } else {
            (other, clicked)
        };
        let open = containers::can_open_double(
            clearance_at(view, blocks, primary.half),
            clearance_at(view, blocks, secondary.half),
        );
        return open.then(|| OpenTarget {
            layout: containers::classify_container(primary.half.kind, ChestSpan::Double),
            primary,
            secondary: Some(secondary),
        });
    }
    let open = containers::can_open_single(
        containers::obstruction_rule(half.kind),
        clearance_at(view, blocks, half),
    );
    open.then(|| OpenTarget {
        layout: containers::classify_container(half.kind, ChestSpan::Single),
        primary: clicked,
        secondary: None,
    })
}

#[must_use]
fn menu_layout_for(kind: ContainerMenuKind, span: ChestSpan) -> Option<MenuLayout> {
    let menu_type = match kind {
        ContainerMenuKind::Generic9x6 => MenuType::Generic9x6,
        ContainerMenuKind::Generic3x3 => MenuType::Generic3x3,
        ContainerMenuKind::Hopper => MenuType::Hopper,
        ContainerMenuKind::ShulkerBox => MenuType::ShulkerBox,
        _ => MenuType::Generic9x3,
    };
    if matches!(span, ChestSpan::Single) && menu_type != MenuType::ShulkerBox {
        return MenuLayout::of(menu_type);
    }
    let container_parts = 1 + u8::from(matches!(span, ChestSpan::Double));
    let container_slots = u16::from(container_parts) * 27;
    let total_slots = container_slots + 36;
    let mut entries: Vec<MenuEntry> = (0..container_parts)
        .flat_map(|part| (0..27).map(move |index| MenuEntry { part, index }))
        .collect();
    entries.extend((9..36).chain(0..9).map(|index| MenuEntry {
        part: container_parts,
        index,
    }));
    let routes = vec![
        Route {
            from: MenuRange::new(0, container_slots, MenuOrder::Ascending),
            when: RouteWhen::Always,
            to: MenuRange::new(container_slots, total_slots, MenuOrder::Descending),
        },
        Route {
            from: MenuRange::new(container_slots, total_slots, MenuOrder::Ascending),
            when: RouteWhen::Always,
            to: MenuRange::new(0, container_slots, MenuOrder::Ascending),
        },
    ];
    MenuLayout::new(menu_type, entries, routes)
}

fn handle_use_item_on(
    mut uses: MessageReader<UseItemOnRequest>,
    players: Query<OpenPlayerData, (With<Player>, Without<UnloadedClient>)>,
    blocks: Option<Res<Blocks>>,
    world: WorldView,
    mut context: HolderContext,
    mut seen: Local<Vec<(Entity, BlockPos)>>,
) {
    seen.clear();
    let Some(blocks) = blocks else {
        uses.clear();
        return;
    };
    for request in uses.read() {
        let (opener, position) = (request.entity, request.block_pos);
        if request.sequence.0 < 0
            || request.hand != Hand::Main
            || seen.contains(&(opener, position))
        {
            continue;
        }
        let Ok(player) = players.get(opener) else {
            continue;
        };
        let Some((eye, limit)) = viewer_reach(&player.viewer, 0.0) else {
            continue;
        };
        let dimension = player.viewer.dimension.0;
        let Some(view) = world.get(dimension) else {
            continue;
        };
        let Ok(state) = view.block(position) else {
            continue;
        };
        if !engine_block::in_reach(eye, position, limit)
            || inspect_state(&blocks, position, state).is_none()
        {
            continue;
        }
        let sneaking_with_item = player.shift.is_some_and(|key| key.0)
            && player.slots.is_some_and(|slots| {
                let main_hand = player
                    .selected
                    .and_then(|slot| slots.get(usize::from(slot.0)));
                main_hand.is_some() || slots.get(usize::from(OFF_HAND)).is_some()
            });
        if sneaking_with_item {
            continue;
        }
        seen.push((opener, position));
        if let Some(open_target) = resolve_target(&view, &blocks, position) {
            context.open_container(opener, dimension, &open_target);
        }
    }
}

fn on_menu_opened(
    opened: On<MenuOpened>,
    pending: Query<&PendingOpenContainer>,
    mut commands: Commands,
) {
    if let Ok(PendingOpenContainer(active)) = pending.get(opened.viewer) {
        commands
            .entity(opened.viewer)
            .remove::<PendingOpenContainer>();
        commands.entity(opened.menu).insert(active.clone());
    }
}

fn close_invalid_views(
    views: Query<&ActiveContainerView>,
    players: Query<ActiveViewerData, (With<Player>, Without<UnloadedClient>)>,
    blocks: Option<Res<Blocks>>,
    world: WorldView,
    mut commands: Commands,
) {
    let Some(blocks) = blocks else { return };
    for view in &views {
        let in_range = players
            .get(view.viewer)
            .ok()
            .filter(|viewer| viewer.dimension.0 == view.dimension)
            .and_then(|viewer| viewer_reach(&viewer, 3.0))
            .is_some_and(|(eye, limit)| {
                engine_block::in_reach(eye, view.primary_target.position, limit)
                    || view
                        .secondary_target
                        .is_some_and(|target| engine_block::in_reach(eye, target.position, limit))
            });
        let matches_view = in_range
            && world
                .get(view.dimension)
                .and_then(|dimension_view| {
                    resolve_target(&dimension_view, &blocks, view.primary_target.position)
                })
                .is_some_and(|target| {
                    target.primary.half.kind == view.layout.kind
                        && target.primary.target == view.primary_target
                        && target.secondary.map(|secondary| secondary.target)
                            == view.secondary_target
                });
        if !matches_view {
            commands.entity(view.viewer).close_menu();
        }
    }
}
