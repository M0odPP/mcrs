use bevy_app::{App, FixedUpdate, Plugin};
use bevy_ecs::schedule::{IntoScheduleConfigs, SystemSet, common_conditions};
use mcrs_minecraft_engine_block::BlockSimulationSet;
use mcrs_minecraft_engine_damage::{DamagePlugin, DamageSet};
use mcrs_minecraft_engine_entity_motion::MotionPass;
use mcrs_minecraft_engine_shared::OutboundPlayerPacket;
use mcrs_minecraft_engine_world::birth_clock::BirthClock;
use mcrs_minecraft_engine_world::block_update::BlockSetRequest;
use mcrs_minecraft_engine_world::tick::{GameTickSystems, TickSet};

use crate::process;
use crate::requests::{ExplodedBlock, ExplosionRequest};

#[derive(SystemSet, Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum ExplosionSet {
    Process,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct VanillaExplosionsPlugin;

impl Plugin for VanillaExplosionsPlugin {
    fn build(&self, app: &mut App) {
        if !app.is_plugin_added::<DamagePlugin>() {
            app.add_plugins(DamagePlugin);
        }
        app.init_resource::<BirthClock>()
            .add_message::<ExplosionRequest>()
            .add_message::<ExplodedBlock>()
            .add_message::<BlockSetRequest>()
            .add_message::<OutboundPlayerPacket>()
            .configure_sets(
                FixedUpdate,
                (
                    BlockSimulationSet.before(DamageSet::Collect),
                    ExplosionSet::Process
                        .in_set(TickSet::WorldWrite)
                        .in_set(GameTickSystems)
                        .after(MotionPass)
                        .before(BlockSimulationSet)
                        .before(DamageSet::Collect),
                ),
            )
            .add_systems(
                FixedUpdate,
                process::process_explosions
                    .in_set(ExplosionSet::Process)
                    .run_if(common_conditions::on_message::<ExplosionRequest>),
            );
    }
}
