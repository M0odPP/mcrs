use crate::bridge::OutboundFlush;
use crate::dim_inputs::DimInputs;
use crate::muxer_link::{self, Answers};
use crate::packet_delivery;
use bevy_ecs::entity::Entity;
use bevy_ecs::world::World;
use mcrs_minecraft_dimension_environment::environment::WeatherLevel;
use mcrs_minecraft_engine_host::{Destination, RoutedDeparture, ToDim};
use mcrs_minecraft_engine_player::{
    Departure, KeptPlayerData, PlayerTransfer, abilities, enter_level_packets, respawn_packet,
};
use mcrs_minecraft_engine_shared::{DimensionWeatherLevels, PacketPayload};
use mcrs_minecraft_engine_world::session::{
    Place, PlayerSession, SessionAnchors, SessionPlacement,
};
use mcrs_minecraft_engine_world::tick_pace::TickPace;

fn placed_anchor(host: &World, session: PlayerSession, source: Entity) -> Option<Entity> {
    host.get_resource::<SessionAnchors>()
        .and_then(|anchors| anchors.get(session))
        .filter(|&anchor| {
            host.get::<SessionPlacement>(anchor)
                .is_some_and(|placement| placement.place().dim() == Some(source))
        })
}

pub fn route_departure(host: &mut World, source: Entity, routed: RoutedDeparture) {
    let RoutedDeparture {
        mut departure,
        destination,
    } = routed;
    let anchor = placed_anchor(host, departure.session, source);
    let (Some(anchor), Some(destination)) = (anchor, destination) else {
        tracing::error!(
            to = %departure.to,
            session = ?departure.session,
            "a player did not change dimension and returns where it was"
        );
        send(host, source, PlayerTransfer::Return(departure));
        return;
    };
    let label = destination.label;
    announce(host, anchor, destination, &mut departure);
    send(host, label, PlayerTransfer::Arrive(departure));
}

fn send(host: &mut World, dim: Entity, transfer: PlayerTransfer) {
    let sent = host
        .get_resource_mut::<DimInputs>()
        .is_some_and(|mut inputs| inputs.send_control(dim, ToDim::Transfer(Box::new(transfer))));
    if !sent {
        tracing::error!(?dim, "a dimension that a player changes to takes no input");
    }
}

fn announce(host: &mut World, anchor: Entity, destination: Destination, departure: &mut Departure) {
    muxer_link::leave(host, departure.session);
    muxer_link::flush(host);
    muxer_link::deliver_answers(host, Answers::All);
    if let Err(error) = host.try_run_schedule(OutboundFlush) {
        tracing::warn!("the packets of a player leaving were not flushed: {error}");
    }
    if let Some(mut placement) = host.get_mut::<SessionPlacement>(anchor) {
        placement.set(Place::InDim(destination.label));
    }
    let session = departure.session;
    let pace = host.get_resource::<TickPace>().cloned();
    let weather = destination_weather(host, destination.label);
    let carried = &mut departure.carried;
    let teleport_id = carried.send_teleport(departure.arrival.transform);
    packet_delivery::deliver(
        host,
        mcrs_minecraft_engine_shared::to(
            session,
            respawn_packet(
                destination.dimension_type,
                destination.key,
                carried.game_mode(),
                KeptPlayerData::AttributesAndEntityData,
            ),
        ),
    );
    enter_level_packets(
        session,
        carried.op_level(),
        departure.arrival.position_packet(teleport_id),
        abilities(carried.game_mode(), carried.flying()),
        pace.as_ref(),
        weather,
        |packet| packet_delivery::deliver(host, packet),
    );
    if let Some(look_at) = departure.arrival.look_at.clone() {
        packet_delivery::deliver(
            host,
            mcrs_minecraft_engine_shared::to(session, PacketPayload::PlayerLookAt(look_at)),
        );
    }
}

fn destination_weather(host: &World, dest: Entity) -> Option<WeatherLevel> {
    host.get_resource::<DimensionWeatherLevels>()
        .and_then(|levels| levels.get(dest))
}

#[cfg(test)]
mod tests {
    use super::*;
    use mcrs_minecraft_engine_player::Arrival;
    use mcrs_minecraft_engine_shared::{PlayerFlying, PlayerOpLevel};
    use mcrs_minecraft_engine_world::entity::physics::Transform;
    use mcrs_minecraft_game_mode::GameMode;
    use mcrs_minecraft_protocol_game::clientbound::ClientboundGameEvent;

    #[test]
    fn destination_weather_drives_transfer_packet_order_before_chunk_load_start() {
        let mut host = World::new();
        let (wet, dry) = (host.spawn_empty().id(), host.spawn_empty().id());
        let lvl = WeatherLevel {
            rain: 0.8,
            thunder: 0.5,
        };
        host.get_resource_or_init::<DimensionWeatherLevels>()
            .insert(wet, lvl);
        assert_eq!(
            (
                destination_weather(&host, wet),
                destination_weather(&host, dry)
            ),
            (Some(lvl), None)
        );
        let pos = Arrival::absolute(Transform::default()).position_packet(1);
        let ab = abilities(GameMode::Survival, PlayerFlying(false));
        let mut got = Vec::new();
        let w = destination_weather(&host, wet);
        enter_level_packets(PlayerSession(1), PlayerOpLevel(0), pos, ab, None, w, |p| {
            if let PacketPayload::GameEvent(ClientboundGameEvent { game_event }) = p.data {
                got.push(format!("{game_event:?}"));
            }
        });
        assert_eq!(
            got.join(","),
            "BeginRaining,RainLevelChange(0.8),ThunderLevelChange(0.5),LevelChunksLoadStart"
        );
    }
}
