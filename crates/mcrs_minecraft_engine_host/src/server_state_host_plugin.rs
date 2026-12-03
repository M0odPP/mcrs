use bevy_app::{App, Plugin, Update};
use bevy_ecs::prelude::*;
use mcrs_minecraft_engine_shared::{
    DimensionWeatherLevels, OutboundPlayerPacket, PacketTarget, ServerDifficulty, ServerEdit,
    Weather, to_target,
};
use mcrs_minecraft_engine_world::game_rules::GameRules;
use mcrs_minecraft_engine_world::tick_pace::TickPace;
use mcrs_minecraft_environment::AdvanceTime;
use mcrs_minecraft_game_rule::GameRule;

pub struct ServerStateHostPlugin;

impl Plugin for ServerStateHostPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<GameRules>();
        app.init_resource::<ServerDifficulty>();
        app.init_resource::<Weather>();
        app.init_resource::<DimensionWeatherLevels>();
        app.add_observer(apply_host_edit);
        app.add_systems(
            Update,
            announce_tick_state.run_if(resource_exists::<TickPace>),
        );
    }
}

pub fn announce_tick_state(
    mut pace: ResMut<TickPace>,
    mut packets: MessageWriter<OutboundPlayerPacket>,
) {
    if pace.bypass_change_detection().take_state_change() {
        packets.write(to_target(
            PacketTarget::AllPlayers,
            mcrs_minecraft_engine_shared::ticking_state(&pace),
        ));
    }
    if let Some(steps) = pace.bypass_change_detection().take_steps_change() {
        packets.write(to_target(
            PacketTarget::AllPlayers,
            mcrs_minecraft_engine_shared::ticking_step(steps),
        ));
    }
}

fn apply_host_edit(edit: On<ServerEdit>, mut commands: Commands) {
    let edit = *edit.event();
    commands.queue(move |world: &mut World| {
        mcrs_minecraft_engine_shared::apply_edit(world, edit);
        if let ServerEdit::GameRule {
            rule: GameRule::AdvanceTime,
            value,
        } = edit
            && let Some(mut advance) = world.get_resource_mut::<AdvanceTime>()
        {
            advance.set_if_neq(AdvanceTime(value != 0));
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use mcrs_minecraft_weather::WeatherKind;

    #[test]
    fn host_plugin_does_not_advance_weather_and_applies_weather_edits() {
        let mut app = App::new();
        app.add_message::<OutboundPlayerPacket>()
            .insert_resource(TickPace::new(20))
            .add_plugins(ServerStateHostPlugin);
        let init = Weather {
            clear_ticks: 5,
            raining: true,
            thundering: true,
            ..Weather::default()
        };
        app.insert_resource(init).update();
        assert_eq!(*app.world().resource::<Weather>(), init);
        let mut check = |edit, kind, ticks| {
            app.world_mut().trigger(edit);
            app.update();
            let got = app.world().resource::<Weather>().as_state();
            assert_eq!(
                got,
                mcrs_minecraft_weather::apply_weather_command(kind, ticks)
            );
        };
        check(
            ServerEdit::RainWeather { ticks: 1200 },
            WeatherKind::Rain,
            1200,
        );
        check(
            ServerEdit::ThunderWeather { ticks: 600 },
            WeatherKind::Thunder,
            600,
        );
        check(
            ServerEdit::ClearWeather { ticks: 2400 },
            WeatherKind::Clear,
            2400,
        );
    }
}
