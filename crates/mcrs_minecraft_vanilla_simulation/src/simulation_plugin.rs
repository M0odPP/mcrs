use bevy_app::{App, FixedUpdate, Plugin};
use bevy_ecs::lifecycle::Add;
use bevy_ecs::prelude::*;
use bevy_ecs::schedule::common_conditions;
use bevy_ecs::system::SystemParam;
use mcrs_minecraft_block::definition::Blocks;
use mcrs_minecraft_engine_block::{BlockSimulationSet, CellVolume, InertBlocks, WorldKinds};
use mcrs_minecraft_engine_shared::GameTime;
use mcrs_minecraft_engine_world::block_update::{BlockPlaced, BlockSetRequest};
use mcrs_minecraft_engine_world::owned_columns::{self, OwnedColumns};
use mcrs_minecraft_engine_world::tick::{GameTickSystems, TickSet};
use mcrs_minecraft_engine_world::tick_pace::TickPace;
use mcrs_minecraft_engine_world::world::dimension::Dimension;
use mcrs_minecraft_engine_world::world::lifecycle::simulation::BlockTicking;
use mcrs_minecraft_engine_world::world::storage::view::{DimensionViewMut, WorldViewMut};
use mcrs_minecraft_simulation::{
    BlockBehaviour, BlockShard, ChainLedger, ChainOrigin, Env, GameTick,
    Message as SimulationMessage, MessageBody, PartitionKind, Phase, PhaseInput, ShardId, StepAt,
    StepOutput, StepReport, VanillaOrder,
};
use mcrs_voxel::{ColumnPos, SectionPos};

use crate::block_facts::DefinitionFacts;
use crate::settings::{
    BlockEventDelivered, SimulationRequest, SimulationStepReport, VanillaSimulationSettings,
};

const EMPTY_INPUT: PhaseInput<'static, WorldKinds> = PhaseInput {
    inbound: &[],
    ledgers: &[],
};

#[derive(SystemSet, Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum VanillaSimulationSet {
    SyncRules,
    Step,
    Project,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct VanillaSimulationHostPlugin;

impl Plugin for VanillaSimulationHostPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<VanillaSimulationSettings>();
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct VanillaSimulationPlugin;

impl Plugin for VanillaSimulationPlugin {
    fn build(&self, app: &mut App) {
        app.add_plugins(VanillaSimulationDriverPlugin::new(InertBlocks));
    }
}

pub struct VanillaSimulationDriverPlugin<B>(B);

impl<B> VanillaSimulationDriverPlugin<B> {
    #[must_use]
    pub fn new(rules: B) -> Self {
        Self(rules)
    }
}

#[derive(Resource, Clone)]
struct SimulationRules<B>(B);

impl<B: BlockBehaviour<WorldKinds> + Clone + Send + Sync + 'static> Plugin
    for VanillaSimulationDriverPlugin<B>
{
    fn build(&self, app: &mut App) {
        app.insert_resource(SimulationRules(self.0.clone()))
            .init_resource::<VanillaSimulationSettings>()
            .init_resource::<VanillaSimulationState>()
            .init_resource::<SimulationStepReport>()
            .init_resource::<GameTime>()
            .add_message::<BlockSetRequest>()
            .add_message::<BlockPlaced>()
            .add_message::<BlockEventDelivered>()
            .add_message::<SimulationRequest>()
            .configure_sets(
                FixedUpdate,
                (
                    VanillaSimulationSet::SyncRules.in_set(TickSet::DomainInput),
                    BlockSimulationSet.in_set(TickSet::WorldWrite),
                ),
            )
            .configure_sets(
                FixedUpdate,
                (
                    VanillaSimulationSet::Step
                        .in_set(BlockSimulationSet)
                        .in_set(GameTickSystems),
                    VanillaSimulationSet::Project.in_set(TickSet::Project),
                ),
            )
            .add_observer(on_block_ticking_added)
            .add_systems(
                FixedUpdate,
                step_simulation::<B>
                    .in_set(VanillaSimulationSet::Step)
                    .run_if(common_conditions::resource_exists::<Blocks>)
                    .run_if(has_pending_simulation_work),
            );
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum PendingEvents {
    #[default]
    None,
    Deferred,
    Ready,
}

#[derive(Resource, Default)]
pub struct VanillaSimulationState {
    shard: BlockShard<WorldKinds>,
    output: StepOutput<WorldKinds>,
    inbound: Vec<SimulationMessage<WorldKinds>>,
    ledgers: Vec<ChainLedger>,
    pending_events: PendingEvents,
}

impl VanillaSimulationState {
    #[must_use]
    pub fn shard(&self) -> &BlockShard<WorldKinds> {
        &self.shard
    }

    pub fn shard_mut(&mut self) -> &mut BlockShard<WorldKinds> {
        &mut self.shard
    }

    fn has_pending_work(&self, now: GameTick, pace: Option<&TickPace>) -> bool {
        if !self.inbound.is_empty() {
            return true;
        }
        if !pace.is_none_or(TickPace::runs_normally) {
            return false;
        }
        let blocks = self.shard.block_ticks();
        let fluids = self.shard.fluid_ticks();
        let due = blocks.next_due().is_some_and(|tick| tick <= now)
            || fluids.next_due().is_some_and(|tick| tick <= now);
        due || matches!(self.pending_events, PendingEvents::Ready)
    }

    fn push_stamped(&mut self, now: GameTick, partition: ShardId, body: MessageBody<WorldKinds>) {
        let stamp = self.shard.stamp(now);
        let origin = ChainOrigin { stamp, partition };
        self.inbound.push(SimulationMessage {
            stamp,
            origin,
            body,
        });
    }

    fn run_step<B: BlockBehaviour<WorldKinds>>(
        &mut self,
        now: GameTick,
        pace: Option<&TickPace>,
        volume: &mut CellVolume<'_, '_>,
        environment: &Env<'_, DefinitionFacts<'_>, B, VanillaOrder>,
    ) {
        let runs = pace.is_none_or(TickPace::runs_normally);
        let events_before = self.shard.events().len();
        let phases: &[Phase] = if runs {
            &[Phase::BlockTicks, Phase::FluidTicks, Phase::BlockEvents]
        } else {
            &[Phase::Ingress]
        };
        for (index, &phase) in phases.iter().enumerate() {
            let input = if index == 0 {
                PhaseInput {
                    inbound: &self.inbound,
                    ledgers: &self.ledgers,
                }
            } else {
                EMPTY_INPUT
            };
            let output = &mut self.output;
            let result = mcrs_minecraft_simulation::step(
                &mut self.shard,
                StepAt { now, phase },
                volume,
                environment,
                input,
                output,
            );
            if let Err(error) = result {
                tracing::error!(%error, ?phase, "simulation step failed");
            }
        }
        let report = self.output.report;
        self.pending_events = if !runs {
            if self.shard.events().len() > events_before {
                PendingEvents::Ready
            } else {
                self.pending_events
            }
        } else if report.events_left_by_bound > 0 {
            PendingEvents::Ready
        } else if report.events_deferred > 0 {
            PendingEvents::Deferred
        } else {
            PendingEvents::None
        };
    }

    fn flush_outputs(
        &mut self,
        dimension: Entity,
        view: &DimensionViewMut<'_>,
        mut placed: MessageWriter<BlockPlaced>,
        mut delivered: MessageWriter<BlockEventDelivered>,
    ) -> StepReport {
        for event in &self.output.delivered {
            delivered.write(BlockEventDelivered {
                dimension,
                position: event.pos,
                block: event.block,
                action: event.a,
                parameter: event.b,
            });
        }
        for write in self.output.writes.drain(..) {
            let chunk_position = SectionPos::from(write.pos);
            if let Some(chunk) = view.section_entity(chunk_position) {
                placed.write(BlockPlaced {
                    chunk,
                    chunk_pos: chunk_position,
                    block_pos: write.pos,
                    old_state: write.old,
                    new_state: write.new,
                    flags: write.flags,
                });
            }
        }
        let report = self.output.report;
        self.clear_step_buffers();
        report
    }

    fn clear_step_buffers(&mut self) {
        self.output.clear();
        self.inbound.clear();
        self.ledgers.clear();
    }
}

fn on_block_ticking_added(
    _added: On<Add<BlockTicking>>,
    mut state: ResMut<VanillaSimulationState>,
) {
    if state.pending_events == PendingEvents::Deferred {
        state.pending_events = PendingEvents::Ready;
    }
}

#[cfg_attr(mcrs_lint, mcrs::event_condition)]
fn has_pending_simulation_work(
    mut sets: MessageReader<BlockSetRequest>,
    mut requests: MessageReader<SimulationRequest>,
    state: Res<VanillaSimulationState>,
    time: Res<GameTime>,
    pace: Option<Res<TickPace>>,
) -> bool {
    let has_sets = !sets.is_empty();
    sets.clear();
    let has_requests = !requests.is_empty();
    requests.clear();
    has_sets || has_requests || state.has_pending_work(GameTick(time.0), pace.as_deref())
}

#[derive(SystemParam)]
struct StepContext<'w> {
    definitions: Res<'w, Blocks>,
    time: Res<'w, GameTime>,
    settings: Res<'w, VanillaSimulationSettings>,
    owned: Option<Res<'w, OwnedColumns>>,
    pace: Option<Res<'w, TickPace>>,
}

fn step_simulation<B: BlockBehaviour<WorldKinds> + Send + 'static>(
    dimension: Single<Entity, With<Dimension>>,
    mut sets: MessageReader<BlockSetRequest>,
    mut requests: MessageReader<SimulationRequest>,
    mut blocks: WorldViewMut,
    ticking: Query<(), With<BlockTicking>>,
    mut state: ResMut<VanillaSimulationState>,
    rules: Res<SimulationRules<B>>,
    context: StepContext,
    placed: MessageWriter<BlockPlaced>,
    delivered: MessageWriter<BlockEventDelivered>,
    mut report: ResMut<SimulationStepReport>,
) {
    let dimension = *dimension;
    let now = GameTick(context.time.0);
    let owned = context.owned.as_deref();
    let partition = ShardId(owned.map_or(0, |columns| columns.index().0));
    for request in sets.read() {
        if request.dimension == dimension
            && owned_columns::owns(owned, ColumnPos::from(request.pos))
        {
            let body = MessageBody::Set {
                pos: request.pos,
                state: request.new_state,
                flags: request.flags,
                limit: u16::try_from(request.recursion_left).unwrap_or(0),
            };
            state.push_stamped(now, partition, body);
        }
    }
    for request in requests.read() {
        if request.dimension == dimension
            && owned_columns::owns(owned, ColumnPos::from(request.position()))
        {
            state.push_stamped(now, partition, request.resolved_body(now));
        }
    }
    let Some(view) = blocks.get_mut(dimension) else {
        state.clear_step_buffers();
        return;
    };
    let mut volume = CellVolume {
        view,
        owned,
        ticking: &ticking,
    };
    let facts = DefinitionFacts::new(&context.definitions);
    let config = context.settings.kernel;
    let environment = Env {
        partition,
        facts: &facts,
        behaviour: &rules.0,
        policy: &VanillaOrder,
        kind: PartitionKind::Shard,
        config: &config,
    };
    state.run_step(now, context.pace.as_deref(), &mut volume, &environment);
    let step_report = state.flush_outputs(dimension, &volume.view, placed, delivered);
    report.set_if_neq(SimulationStepReport(step_report));
}
