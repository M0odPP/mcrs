use bevy_app::{App, FixedUpdate, Plugin};
use bevy_ecs::schedule::common_conditions::on_message;
use bevy_ecs::schedule::{IntoScheduleConfigs, SystemCondition, SystemSet};
use mcrs_minecraft_attack_cooldown::AttackCounter;
use mcrs_minecraft_engine_damage::{DamageSet, Damaged, MeleeAttackHit, PendingHits};
use mcrs_minecraft_engine_shared::OutboundPlayerPacket;
use mcrs_minecraft_engine_world::entity::player::Player;

use crate::attack_counter::{reset_on_punch, start_counting};
use crate::attack_knockbacks::{AttackKnockbacks, has_attack_knockbacks};
use crate::attack_packet::{commit_attacks, on_attack};
use crate::knock_back::knock_back;
use crate::{PendingAttacks, has_pending_attacks};

#[derive(SystemSet, Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum AttackSet {
    WeaponGate,
    Commit,
}

#[derive(SystemSet, Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct AttackReportSet;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PlayerAttackPlugin;

impl Plugin for PlayerAttackPlugin {
    fn build(&self, app: &mut App) {
        if let Err(error) = app.try_register_required_components::<Player, AttackCounter>() {
            tracing::error!("a player does not require its attack counter: {error}");
        }
        app.init_resource::<PendingHits>()
            .init_resource::<PendingAttacks>()
            .init_resource::<AttackKnockbacks>()
            .add_message::<OutboundPlayerPacket>()
            .add_message::<Damaged>()
            .add_message::<MeleeAttackHit>()
            .add_observer(start_counting)
            .add_observer(on_attack)
            .add_observer(reset_on_punch);
        let attack_collect = (AttackSet::WeaponGate, AttackSet::Commit).chain();
        app.configure_sets(FixedUpdate, attack_collect.in_set(DamageSet::PacketCollect));
        app.configure_sets(FixedUpdate, AttackReportSet.in_set(DamageSet::PacketReport));
        app.add_systems(
            FixedUpdate,
            (
                commit_attacks
                    .run_if(has_pending_attacks)
                    .in_set(AttackSet::Commit),
                knock_back
                    .run_if(has_attack_knockbacks.or_else(on_message::<Damaged>))
                    .in_set(AttackReportSet),
            ),
        );
    }
}
