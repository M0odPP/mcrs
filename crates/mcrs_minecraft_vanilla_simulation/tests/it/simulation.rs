use std::sync::{Arc, LazyLock, Mutex};

use bevy_app::{App, First, FixedUpdate, Plugin};
use bevy_ecs::prelude::*;
use bevy_ecs::schedule::{LogLevel, ScheduleBuildSettings, Schedules, SingleThreadedExecutor};
use mcrs_minecraft_block::block_keys::Block;
use mcrs_minecraft_block::definition::Blocks;
use mcrs_minecraft_block::fluid_keys::Fluid;
use mcrs_minecraft_engine_block::WorldKinds;
use mcrs_minecraft_engine_shared::GameTime;
use mcrs_minecraft_engine_world::block_update::{BlockPlaced, BlockSetRequest};
use mcrs_minecraft_engine_world::game_pause::GamePause;
use mcrs_minecraft_engine_world::palette::{ChunkBlocks, SectionStates};
use mcrs_minecraft_engine_world::tick_pace::TickPace;
use mcrs_minecraft_engine_world::world::dimension::{Dimension, DimensionTypeConfig, InDimension};
use mcrs_minecraft_engine_world::world::dimension_plugin::DimensionPlugin;
use mcrs_minecraft_engine_world::world::lifecycle::simulation::BlockTicking;
use mcrs_minecraft_engine_world::world::storage::section::SectionIndex;
use mcrs_minecraft_engine_world::world::storage::section_stage::SectionStage;
use mcrs_minecraft_resource::Id;
use mcrs_minecraft_simulation::{
    BlockBehaviour, BlockEvent, BlockFacts, BlockUpdateFlags, ChainLimit, Cx as SimulationContext,
    GameTick, MessageBody, SimulationVolume, TickPriority,
};
use mcrs_minecraft_vanilla_simulation::{
    BlockEventDelivered, SimulationRequest, SimulationStepReport, VanillaSimulationDriverPlugin,
    VanillaSimulationHostPlugin, VanillaSimulationPlugin, VanillaSimulationSettings,
    VanillaSimulationState,
};
use mcrs_test_alloc::CountingAllocator;
use mcrs_voxel::{BlockPos, BlockStateId, SectionPos};

#[global_allocator]
static ALLOCATOR: CountingAllocator = CountingAllocator;
static TEST_BLOCKS: LazyLock<Blocks> =
    LazyLock::new(|| mcrs_minecraft_engine_registries::test_corpus().0.clone());

fn block_state(block: Block) -> BlockStateId {
    TEST_BLOCKS.default_state_of(block.id())
}

fn dimension_app(plugin: impl Plugin) -> App {
    let mut app = App::new();
    app.add_plugins((DimensionPlugin, plugin))
        .insert_resource(TEST_BLOCKS.clone())
        .insert_resource(TickPace::new(20))
        .insert_resource(GamePause::Running);
    app
}

fn check_ambiguities(plugin: impl Plugin, label: &str) {
    let mut app = dimension_app(plugin);
    app.edit_schedule(FixedUpdate, |schedule| {
        schedule.set_build_settings(ScheduleBuildSettings {
            ambiguity_detection: LogLevel::Error,
            ..Default::default()
        });
    });
    app.finish();
    app.cleanup();
    let result = app
        .world_mut()
        .try_schedule_scope(FixedUpdate, |world, schedule| {
            let error = schedule
                .initialize(world)
                .err()
                .map(|conflict| conflict.to_string(schedule.graph(), world));
            assert!(
                error.is_none(),
                "{label} reported schedule ambiguity: {error:?}"
            );
        });
    assert!(
        result.is_ok(),
        "{label} must register fixed update schedule"
    );
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ExecutionEntry {
    Block(BlockPos),
    Fluid(BlockPos),
}

struct TestHarness {
    app: App,
    dimension: Entity,
    section_zero: Entity,
    log: Arc<Mutex<Vec<ExecutionEntry>>>,
}

impl TestHarness {
    fn driver() -> Self {
        let log = Arc::new(Mutex::new(Vec::new()));
        let behaviour = TestBehaviour {
            trigger: block_state(Block::Stone),
            target: block_state(Block::RedstoneLamp),
            log: Arc::clone(&log),
        };
        let mut app = dimension_app(VanillaSimulationDriverPlugin::new(behaviour));
        let limit = ChainLimit::Limited(1_000_000);
        app.insert_resource(VanillaSimulationSettings::default().with_chain_limit(limit));
        let mut index = SectionIndex::new();
        let dimension = app
            .world_mut()
            .spawn((Dimension, DimensionTypeConfig::new(0, 64)))
            .id();
        let origin = SectionPos::new(0, 0, 0);
        let section_zero = app
            .world_mut()
            .spawn((InDimension(dimension), origin))
            .insert((SectionStage::Loaded, BlockTicking))
            .id();
        index.insert(origin, section_zero);
        let air = ChunkBlocks::new(SectionStates::homogeneous(BlockStateId::AIR));
        index.land(origin, section_zero, air, None, false);
        app.world_mut().entity_mut(dimension).insert(index);
        app.finish();
        app.cleanup();
        for (_, schedule) in app.world_mut().resource_mut::<Schedules>().iter_mut() {
            schedule.set_executor(SingleThreadedExecutor::default());
        }
        Self {
            app,
            dimension,
            section_zero,
            log,
        }
    }

    fn step_tick(&mut self) {
        self.app.world_mut().run_schedule(First);
        self.app.world_mut().run_schedule(FixedUpdate);
    }

    fn set_block(&mut self, position: BlockPos, new_state: BlockStateId) {
        self.app.world_mut().write_message(BlockSetRequest {
            dimension: self.dimension,
            pos: position,
            new_state,
            flags: BlockUpdateFlags::KNOWN_SHAPE,
            recursion_left: 512,
        });
    }

    fn request(&mut self, delay: i32, body: MessageBody<WorldKinds>) {
        self.app.world_mut().write_message(SimulationRequest {
            dimension: self.dimension,
            delay,
            body,
        });
    }

    fn take_log(&self) -> Vec<ExecutionEntry> {
        let Ok(mut guard) = self.log.lock() else {
            return Vec::new();
        };
        std::mem::take(&mut *guard)
    }

    fn cell(&self, position: BlockPos) -> Option<BlockStateId> {
        let index = self.app.world().get::<SectionIndex>(self.dimension)?;
        let blocks = index.blocks(SectionPos::from(position))?;
        blocks.0.get_cell(
            position.x as usize & 15,
            position.y as usize & 15,
            position.z as usize & 15,
        )
    }
}

#[derive(Clone, Debug)]
struct TestBehaviour {
    trigger: BlockStateId,
    target: BlockStateId,
    log: Arc<Mutex<Vec<ExecutionEntry>>>,
}

type TestContext<'a, V, F> = SimulationContext<'a, WorldKinds, V, F, TestBehaviour>;

impl BlockBehaviour<WorldKinds> for TestBehaviour {
    fn block_tick<V: SimulationVolume, F: BlockFacts<WorldKinds>>(
        &self,
        context: &mut TestContext<'_, V, F>,
        position: BlockPos,
        _: BlockStateId,
    ) {
        if let Ok(mut guard) = self.log.lock() {
            guard.push(ExecutionEntry::Block(position));
        }
        context.set(position, self.target, BlockUpdateFlags::CLIENTS, 512);
    }

    fn fluid_tick<V: SimulationVolume, F: BlockFacts<WorldKinds>>(
        &self,
        context: &mut TestContext<'_, V, F>,
        position: BlockPos,
        _: BlockStateId,
        _: Id<Fluid>,
    ) {
        if let Ok(mut guard) = self.log.lock() {
            guard.push(ExecutionEntry::Fluid(position));
        }
        context.set(position, self.trigger, BlockUpdateFlags::CLIENTS, 512);
    }

    fn block_event<V: SimulationVolume, F: BlockFacts<WorldKinds>>(
        &self,
        context: &mut TestContext<'_, V, F>,
        _: BlockPos,
        _: BlockStateId,
        action: i32,
        parameter: i32,
    ) -> bool {
        if action == 1 && parameter == 2 {
            context.set(
                BlockPos::new(10, 5, 10),
                self.target,
                BlockUpdateFlags::CLIENTS,
                512,
            );
            return true;
        }
        false
    }
}

#[test]
fn host_and_dimension_schedules_build_without_ambiguities() {
    check_ambiguities(VanillaSimulationHostPlugin, "host");
    check_ambiguities(VanillaSimulationPlugin, "vanilla_dimension");
}

fn block_tick_body(position: BlockPos, priority: TickPriority) -> MessageBody<WorldKinds> {
    MessageBody::BlockTick {
        pos: position,
        block: Block::Air.id(),
        due: GameTick(0),
        priority,
    }
}

#[test]
fn scheduled_ticks_respect_due_tick_priority_tick_pace_and_game_pause() {
    let mut harness = TestHarness::driver();
    let low_position = BlockPos::new(1, 4, 2);
    let high_position = BlockPos::new(2, 4, 2);
    let first_frozen = BlockPos::new(6, 4, 2);
    let second_frozen = BlockPos::new(4, 4, 2);
    let fluid_position = BlockPos::new(3, 4, 2);
    let future_position = BlockPos::new(5, 4, 5);
    harness.set_block(fluid_position, block_state(Block::Water));
    harness.app.world_mut().resource_mut::<GameTime>().0 = 10;
    harness.request(2, block_tick_body(low_position, TickPriority::Low));
    harness.request(2, block_tick_body(high_position, TickPriority::High));
    harness.request(
        2,
        MessageBody::FluidTick {
            pos: fluid_position,
            fluid: Fluid::Water.id(),
            due: GameTick(0),
            priority: TickPriority::Normal,
        },
    );
    harness.request(5, block_tick_body(future_position, TickPriority::Low));
    harness.step_tick();
    let state = harness.app.world().resource::<VanillaSimulationState>();
    assert_eq!(
        state.shard().block_ticks().len(),
        3,
        "ingress queues all scheduled block ticks"
    );
    let mut pace = harness.app.world_mut().resource_mut::<TickPace>();
    pace.freeze();
    pace.begin_tick();
    harness.app.world_mut().resource_mut::<GameTime>().0 = 12;
    harness.request(0, block_tick_body(first_frozen, TickPriority::Normal));
    harness.step_tick();
    harness.request(0, block_tick_body(second_frozen, TickPriority::Normal));
    harness.step_tick();
    let air = Some(BlockStateId::AIR);
    assert_eq!(
        harness.cell(high_position),
        air,
        "frozen pace holds due tick"
    );
    let mut pace = harness.app.world_mut().resource_mut::<TickPace>();
    pace.unfreeze();
    pace.begin_tick();
    *harness.app.world_mut().resource_mut::<GamePause>() = GamePause::Paused;
    harness.step_tick();
    assert_eq!(
        harness.cell(high_position),
        air,
        "paused game holds due tick"
    );
    *harness.app.world_mut().resource_mut::<GamePause>() = GamePause::Running;
    harness.step_tick();
    assert_eq!(
        harness.take_log(),
        vec![
            ExecutionEntry::Block(high_position),
            ExecutionEntry::Block(first_frozen),
            ExecutionEntry::Block(second_frozen),
            ExecutionEntry::Block(low_position),
            ExecutionEntry::Fluid(fluid_position),
        ],
        "same due tick orders priority then frozen FIFO then fluids"
    );
    let state = harness.app.world().resource::<VanillaSimulationState>();
    assert_eq!(
        state.shard().block_ticks().next_due(),
        Some(GameTick(15)),
        "future tick remains due"
    );
}

#[test]
fn block_events_deduplicate_defer_when_unloaded_emit_delivered_and_zero_steady_allocations() {
    let mut harness = TestHarness::driver();
    let event_position = BlockPos::new(1, 5, 1);
    let section = harness.section_zero;
    harness.set_block(event_position, block_state(Block::Stone));
    harness
        .app
        .world_mut()
        .entity_mut(section)
        .remove::<BlockTicking>();
    let block_event = BlockEvent {
        pos: event_position,
        block: Block::Stone.id(),
        a: 1,
        b: 2,
    };
    let event = MessageBody::Event(block_event);
    harness.request(0, event);
    harness.request(0, event);
    harness.step_tick();
    let world = harness.app.world();
    let placed_count = world
        .resource::<Messages<BlockPlaced>>()
        .iter_current_update_messages()
        .count();
    assert_eq!(placed_count, 1, "block set emits single placement");
    assert_eq!(
        world.resource::<SimulationStepReport>().0.events_deferred,
        1,
        "duplicate events collapse while deferred"
    );
    let before_deferred = mcrs_test_alloc::allocations();
    for _ in 0..5 {
        harness.app.world_mut().run_schedule(FixedUpdate);
    }
    assert_eq!(
        mcrs_test_alloc::allocations().saturating_sub(before_deferred),
        0,
        "deferred events idle with zero allocations"
    );
    let mut pace = harness.app.world_mut().resource_mut::<TickPace>();
    pace.freeze();
    pace.begin_tick();
    harness
        .app
        .world_mut()
        .entity_mut(section)
        .insert(BlockTicking);
    harness.step_tick();
    assert_eq!(
        harness.cell(BlockPos::new(10, 5, 10)),
        Some(BlockStateId::AIR),
        "frozen tick holds woken deferred event"
    );
    let mut pace = harness.app.world_mut().resource_mut::<TickPace>();
    pace.unfreeze();
    pace.begin_tick();
    harness.step_tick();
    let lamp = Some(block_state(Block::RedstoneLamp));
    assert_eq!(
        harness.cell(BlockPos::new(10, 5, 10)),
        lamp,
        "unfreeze delivers woken deferred event"
    );
    let delivered: Vec<_> = harness
        .app
        .world()
        .resource::<Messages<BlockEventDelivered>>()
        .iter_current_update_messages()
        .copied()
        .collect();
    assert_eq!(delivered.len(), 1, "delivered event emitted once");
    assert_eq!(
        delivered.first().map(|item| item.position),
        Some(event_position),
        "delivered event keeps position"
    );
    harness.step_tick();
    harness.step_tick();
    let before = mcrs_test_alloc::allocations();
    for _ in 0..10 {
        harness.app.world_mut().run_schedule(FixedUpdate);
    }
    assert_eq!(
        mcrs_test_alloc::allocations().saturating_sub(before),
        0,
        "idle fixed ticks allocate zero bytes"
    );
}
