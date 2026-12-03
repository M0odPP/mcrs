use bevy_ecs::prelude::*;
use mcrs_minecraft_dimension_environment::environment::WeatherLevel;
use mcrs_minecraft_engine_world::game_rules::GameRules;
use mcrs_minecraft_engine_world::tick_pace::TickPace;
use mcrs_minecraft_game_rule::GameRule;
use mcrs_minecraft_protocol::VarInt;
use mcrs_minecraft_protocol_game::clientbound::{ClientboundTickingState, ClientboundTickingStep};
use mcrs_minecraft_save::Difficulty;
use mcrs_minecraft_weather::{WeatherKind, WeatherState};
use rustc_hash::FxHashMap;

use crate::bus::PacketPayload;
use crate::server_difficulty::ServerDifficulty;

#[derive(Event, Clone, Copy, Debug, PartialEq)]
pub enum ServerEdit {
    GameRule { rule: GameRule, value: i32 },
    Difficulty { difficulty: Difficulty },
    ClearWeather { ticks: u32 },
    RainWeather { ticks: u32 },
    ThunderWeather { ticks: u32 },
    StartSprint { ticks: u64 },
    StopSprint,
    TickRate { rate: f32 },
    Freeze,
    Unfreeze,
    Step { ticks: u64 },
    StopStep,
}

#[derive(Resource, Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Weather {
    pub clear_ticks: u32,
    pub rain_ticks: u32,
    pub thunder_ticks: u32,
    pub raining: bool,
    pub thundering: bool,
}

impl Weather {
    #[must_use]
    pub const fn as_state(self) -> WeatherState {
        WeatherState {
            clear_ticks: self.clear_ticks,
            rain_ticks: self.rain_ticks,
            thunder_ticks: self.thunder_ticks,
            raining: self.raining,
            thundering: self.thundering,
        }
    }
}

#[derive(Resource, Clone, Debug, Default)]
pub struct DimensionWeatherLevels(FxHashMap<Entity, WeatherLevel>);

impl DimensionWeatherLevels {
    #[must_use]
    pub fn get(&self, dim: Entity) -> Option<WeatherLevel> {
        self.0.get(&dim).copied()
    }

    pub fn insert(&mut self, dim: Entity, level: WeatherLevel) {
        self.0.insert(dim, level);
    }

    pub fn remove(&mut self, dim: Entity) {
        self.0.remove(&dim);
    }
}

pub fn apply_edit(world: &mut World, edit: ServerEdit) {
    match edit {
        ServerEdit::GameRule { rule, value } => {
            if let Some(mut rules) = world.get_resource_mut::<GameRules>() {
                rules.set(rule, value);
            }
        }
        ServerEdit::Difficulty { difficulty } => {
            if let Some(mut current) = world.get_resource_mut::<ServerDifficulty>() {
                current.set_if_neq(ServerDifficulty(difficulty));
            }
        }
        ServerEdit::ClearWeather { ticks } => set_weather(world, WeatherKind::Clear, ticks),
        ServerEdit::RainWeather { ticks } => set_weather(world, WeatherKind::Rain, ticks),
        ServerEdit::ThunderWeather { ticks } => set_weather(world, WeatherKind::Thunder, ticks),
        ServerEdit::StartSprint { .. }
        | ServerEdit::StopSprint
        | ServerEdit::TickRate { .. }
        | ServerEdit::Freeze
        | ServerEdit::Unfreeze
        | ServerEdit::Step { .. }
        | ServerEdit::StopStep => {
            if let Some(mut pace) = world.get_resource_mut::<TickPace>() {
                edit_pace(&mut pace, edit);
            }
        }
    }
}

fn set_weather(world: &mut World, kind: WeatherKind, ticks: u32) {
    if let Some(mut weather) = world.get_resource_mut::<Weather>() {
        let state = mcrs_minecraft_weather::apply_weather_command(kind, ticks);
        weather.set_if_neq(Weather {
            clear_ticks: state.clear_ticks,
            rain_ticks: state.rain_ticks,
            thunder_ticks: state.thunder_ticks,
            raining: state.raining,
            thundering: state.thundering,
        });
    }
}

fn edit_pace(pace: &mut TickPace, edit: ServerEdit) {
    match edit {
        ServerEdit::StartSprint { ticks } => pace.start_sprint(ticks),
        ServerEdit::StopSprint => pace.stop_sprint(),
        ServerEdit::TickRate { rate } => pace.set_rate(rate),
        ServerEdit::Freeze => pace.freeze(),
        ServerEdit::Unfreeze => pace.unfreeze(),
        ServerEdit::Step { ticks } => pace.step(ticks),
        ServerEdit::StopStep => pace.stop_step(),
        ServerEdit::GameRule { .. }
        | ServerEdit::Difficulty { .. }
        | ServerEdit::ClearWeather { .. }
        | ServerEdit::RainWeather { .. }
        | ServerEdit::ThunderWeather { .. } => {}
    }
}

pub fn ticking_state(pace: &TickPace) -> PacketPayload {
    PacketPayload::TickingState(ClientboundTickingState {
        tick_rate: pace.rate(),
        frozen: pace.is_frozen(),
    })
}

pub fn ticking_step(steps: u64) -> PacketPayload {
    PacketPayload::TickingStep(ClientboundTickingStep {
        steps: VarInt(i32::try_from(steps).unwrap_or(i32::MAX)),
    })
}
