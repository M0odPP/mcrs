use bevy_app::App;
use bevy_app::FixedUpdate;
use bevy_app::Plugin;
use bevy_ecs::schedule::common_conditions::resource_exists_and_changed;
use bevy_ecs::schedule::{IntoScheduleConfigs, SystemCondition, SystemSet};
use bevy_ecs::system::IntoSystem;
use mcrs_minecraft_damage::DamageTypeRules;
use mcrs_minecraft_engine_entity_motion::MotionPass;
use mcrs_minecraft_engine_world::tick::{GameTickSystems, TickSet};
use mcrs_minecraft_registries::CurrentRegistries;

use crate::apply_hits::{ApplyOrder, apply_hits};
use crate::bake_damage_types::bake_damage_types;
use crate::died::has_pending_death_saves;
use crate::pending_hits::has_pending_hits;
use crate::tick_vitals::tick_vitals;
use crate::vitals_work::{VitalsWork, has_vitals_work, track_inserted_vitals};
use crate::{
    DamageSet, DamageTypeIds, Damaged, DeathIntercepted, Died, MeleeAttackHit, PendingDeathSaves,
    PendingHits, RespawnRequest,
};

#[derive(SystemSet, Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct VitalsTickSet;

#[derive(Clone, Copy, Debug, Default)]
pub struct DamagePlugin;

impl Plugin for DamagePlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<PendingHits>();
        app.init_resource::<PendingDeathSaves>();
        app.init_resource::<DamageTypeRules>();
        app.init_resource::<DamageTypeIds>();
        app.init_resource::<VitalsWork>();
        app.add_observer(track_inserted_vitals);
        app.add_message::<Damaged>();
        app.add_message::<DeathIntercepted>();
        app.add_message::<Died>();
        app.add_message::<MeleeAttackHit>();
        app.add_message::<RespawnRequest>();
        app.configure_sets(
            FixedUpdate,
            (
                DamageSet::PacketCollect,
                DamageSet::PacketFilter,
                DamageSet::PacketApply,
                DamageSet::PacketReport,
            )
                .chain()
                .after(TickSet::ClientInput)
                .before(TickSet::Simulate),
        );
        app.configure_sets(
            FixedUpdate,
            (
                DamageSet::Collect,
                DamageSet::Filter,
                DamageSet::Apply,
                DamageSet::Report,
            )
                .chain()
                .in_set(TickSet::WorldWrite)
                .in_set(GameTickSystems)
                .after(MotionPass),
        );
        app.add_systems(
            FixedUpdate,
            (
                bake_damage_types
                    .run_if(resource_exists_and_changed::<CurrentRegistries>)
                    .in_set(TickSet::DomainInput),
                tick_vitals
                    .run_if(has_vitals_work)
                    .in_set(VitalsTickSet)
                    .in_set(TickSet::Simulate)
                    .in_set(GameTickSystems)
                    .before(MotionPass),
                apply_hits
                    .with_input(ApplyOrder::Queue)
                    .run_if(has_pending_hits.or_else(has_pending_death_saves))
                    .in_set(DamageSet::PacketApply),
                apply_hits
                    .with_input(ApplyOrder::Target)
                    .run_if(has_pending_hits.or_else(has_pending_death_saves))
                    .in_set(DamageSet::Apply),
            ),
        );
    }
}
