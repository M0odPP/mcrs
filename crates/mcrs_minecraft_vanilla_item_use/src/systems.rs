use std::mem;

use bevy_ecs::change_detection::{DetectChangesMut, Mut};
use bevy_ecs::component::Component;
use bevy_ecs::entity::Entity;
use bevy_ecs::message::{Message, MessageReader, MessageWriter};
use bevy_ecs::query::{Has, QueryData, With, Without};
use bevy_ecs::system::{Commands, Populated, Query, Res, SystemParam};
use mcrs_minecraft_damage::Vitals;
use mcrs_minecraft_engine_damage::{Died, RespawnRequest};
use mcrs_minecraft_engine_item::{ItemCommandsExt, Selected, Slots, StackCommandsExt, Stacks};
use mcrs_minecraft_engine_player::{
    self as engine_player, LivingFlags, PlayerFileState, PlayerSprinting, UnloadedClient, UsingItem,
};
use mcrs_minecraft_engine_registries::RegistryNames;
use mcrs_minecraft_engine_shared::{self as engine_shared, OutboundPlayerPacket, PacketPayload};
use mcrs_minecraft_engine_world::birth_clock::BirthClock;
use mcrs_minecraft_engine_world::entity::physics::Transform;
use mcrs_minecraft_engine_world::session::{Owner, PlayerSession};
use mcrs_minecraft_game_mode::{GameMode, PlayerGameMode};
use mcrs_minecraft_inventory_player::{
    self as inventory_player, HOTBAR, INVENTORY_SLOTS, MAIN, OFF_HAND, Slot, Stacking,
};
use mcrs_minecraft_item_component::{
    BlocksAttacks, Consumable, ConsumeEffect, Count, Food, Kind, MaxStackSize, UseCooldown,
    UseEffects, UseRemainder,
};
use mcrs_minecraft_item_stack::{ItemStack, NameLookup, NameTable};
use mcrs_minecraft_item_table::ItemTable;
use mcrs_minecraft_item_use::{
    self as item_use, ConsumeMode, CooldownMap, RemainderOutcome, SprintPolicy, UseHand, UseKind,
    UseOutcome, UseSpec, cancel_on_slot_change, release_use, start_use, tick_use,
};
use mcrs_minecraft_player_holders::PlayerHolders;
use mcrs_minecraft_protocol::VarInt;
use mcrs_minecraft_protocol_game::Hand;
use mcrs_minecraft_protocol_game::clientbound::{ClientboundCooldown, ClientboundEntityEvent};
use mcrs_minecraft_registries::CurrentRegistries;
use mcrs_minecraft_resource::{ResourceLocation, ResourceLocationBuf};
use mcrs_minecraft_sound::sound_event_keys::SoundEvent;
use smallvec::SmallVec;

use crate::effects::{apply_consume_effects, apply_food};
use crate::sounds::{SoundSink, consume_tick_pitch, default_consume_sound, resolve_sound};
use crate::{CarriedSlotChanged, ReleaseUseItem, StartUseItem};

const MAX_FOOD_LEVEL: i32 = 20;
const TICK_EFFECT_VOLUME: f32 = 0.5;
const FINISH_SOUND_VOLUME: f32 = 1.0;
const BURP_SOUND_VOLUME: f32 = 0.5;

#[derive(Component, Clone, Copy, Debug, PartialEq, Eq)]
#[component(storage = "SparseSet")]
pub(crate) struct UsingTarget {
    stack: Entity,
    kind: Kind,
}

#[derive(Message, Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct TickConsumeSound {
    actor: Entity,
    stack: Entity,
    pitch_step: u8,
}

#[derive(Message, Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct FinishUseItem {
    player: Entity,
    stack: Entity,
    hand: UseHand,
    hotbar_slot: u8,
    kind: Kind,
}

const _: () = {
    assert!(
        size_of::<UsingTarget>() == 16 && align_of::<UsingTarget>() == 8,
        "UsingTarget stores Entity and Kind within 16 bytes"
    );
    assert!(
        size_of::<TickConsumeSound>() == 24 && align_of::<TickConsumeSound>() == 8,
        "TickConsumeSound stores actor, stack, and pitch step within 24 bytes"
    );
    assert!(
        size_of::<FinishUseItem>() == 24 && align_of::<FinishUseItem>() == 8,
        "FinishUseItem stores player, stack, hand, slot, and kind within 24 bytes"
    );
};

type InputPlayerRow<'a> = (
    Option<&'a UsingItem>,
    &'a mut LivingFlags,
    Option<&'a mut PlayerSprinting>,
    &'a Slots,
    &'a Selected,
    Option<&'a PlayerGameMode>,
    Option<&'a Vitals>,
    Has<UnloadedClient>,
    &'a PlayerFileState,
    Option<&'a CooldownMap>,
);

type TickPlayerRow<'a> = (
    Entity,
    &'a mut UsingItem,
    &'a UsingTarget,
    &'a mut LivingFlags,
    Option<&'a mut PlayerSprinting>,
    &'a Slots,
    &'a Selected,
    Option<&'a PlayerGameMode>,
    Option<&'a Vitals>,
    Has<UnloadedClient>,
);

type FinishPlayerRow<'a> = (
    &'a Owner,
    &'a Transform,
    &'a Slots,
    &'a Selected,
    &'a mut PlayerFileState,
    Option<&'a mut Vitals>,
    Option<&'a PlayerGameMode>,
    Has<UnloadedClient>,
    &'a mut CooldownMap,
);

#[derive(SystemParam)]
pub(crate) struct UseInputMessages<'w, 's> {
    starts: MessageReader<'w, 's, StartUseItem>,
    releases: MessageReader<'w, 's, ReleaseUseItem>,
    slot_changes: MessageReader<'w, 's, CarriedSlotChanged>,
}

#[derive(SystemParam)]
pub(crate) struct FinishContext<'w, 's> {
    stacks: Stacks<'w, 's>,
    table: Res<'w, ItemTable>,
    registries: Option<Res<'w, CurrentRegistries>>,
    clock: Option<Res<'w, BirthClock>>,
    sounds: SoundSink<'w, 's>,
    commands: Commands<'w, 's>,
}

pub(crate) fn handle_use_item_inputs(
    mut inputs: UseInputMessages<'_, '_>,
    mut players: Query<InputPlayerRow<'_>, With<PlayerHolders>>,
    mut stacks: Stacks<'_, '_>,
    table: Option<Res<ItemTable>>,
    clock: Option<Res<BirthClock>>,
    mut finishes: MessageWriter<FinishUseItem>,
    mut commands: Commands,
) {
    let released: SmallVec<[Entity; 4]> = inputs
        .releases
        .read()
        .map(|message| message.player)
        .collect();
    let changed_slots: SmallVec<[(Entity, u8); 4]> = inputs
        .slot_changes
        .read()
        .map(|message| (message.player, message.slot))
        .collect();
    let stopped = clear_cancelled_uses(
        &released,
        &changed_slots,
        players.reborrow(),
        commands.reborrow(),
    );
    let tick = clock.map_or(0, |value| value.0);
    let mut started: SmallVec<[Entity; 4]> = SmallVec::new();
    for &start in inputs.starts.read() {
        if started.contains(&start.player) {
            continue;
        }
        let Ok((
            active,
            mut flags,
            sprinting,
            slots,
            selected,
            game_mode,
            vitals,
            unloaded,
            file_state,
            cooldown_map,
        )) = players.get_mut(start.player)
        else {
            continue;
        };
        if active.is_some_and(|_| !stopped.contains(&start.player))
            || !can_act(unloaded, vitals, game_mode)
        {
            continue;
        }
        let Some((use_hand, hotbar_slot, slot_index)) = hand_slot(start.hand, selected.0) else {
            continue;
        };
        let Some(stack) = slots.get(usize::from(slot_index)) else {
            continue;
        };
        let Some(kind) = stacks.kind(stack) else {
            continue;
        };
        let cooldown = stacks.get::<UseCooldown>(stack);
        if let (Some(entries), Some(items)) = (cooldown_map, table.as_deref())
            && is_stack_on_cooldown(entries, cooldown, kind, items, tick)
        {
            continue;
        }
        let Some(spec) = classify_use_spec(&mut stacks, stack, is_creative(game_mode), file_state)
        else {
            continue;
        };
        started.push(start.player);
        let Some(state) = start_use(None, use_hand, hotbar_slot, spec) else {
            continue;
        };
        if released.contains(&start.player)
            || changed_slots.iter().any(|&(player, slot)| {
                player == start.player && cancel_on_slot_change(state, slot).is_none()
            })
        {
            continue;
        }
        if spec.kind == UseKind::Consumable && spec.use_duration_ticks == 0 {
            finishes.write(FinishUseItem {
                player: start.player,
                stack,
                hand: use_hand,
                hotbar_slot,
                kind,
            });
            continue;
        }
        clear_sprint_if_disallowed(spec.sprint_policy, sprinting);
        flags.set_if_neq(flags.with_active_hand(Some(use_hand)));
        commands
            .entity(start.player)
            .insert((UsingItem(state), UsingTarget { stack, kind }));
    }
}

fn clear_cancelled_uses(
    released: &[Entity],
    changed_slots: &[(Entity, u8)],
    mut players: Query<InputPlayerRow<'_>, With<PlayerHolders>>,
    mut commands: Commands,
) -> SmallVec<[Entity; 4]> {
    let mut stopped: SmallVec<[Entity; 4]> = SmallVec::new();
    for &player in released {
        if !stopped.contains(&player)
            && let Ok((Some(active), flags, ..)) = players.get_mut(player)
            && release_use(Some(active.0)).is_some()
        {
            stopped.push(player);
            clear_active_use(player, flags, commands.reborrow());
        }
    }
    for &(player, slot) in changed_slots {
        if !stopped.contains(&player)
            && let Ok((Some(active), flags, ..)) = players.get_mut(player)
            && cancel_on_slot_change(active.0, slot).is_none()
        {
            stopped.push(player);
            clear_active_use(player, flags, commands.reborrow());
        }
    }
    stopped
}

pub(crate) fn tick_using_items(
    mut players: Populated<TickPlayerRow<'_>, With<PlayerHolders>>,
    stacks: Stacks<'_, '_>,
    mut tick_sounds: MessageWriter<TickConsumeSound>,
    mut finishes: MessageWriter<FinishUseItem>,
    mut commands: Commands,
) {
    for (
        player,
        mut using,
        target,
        flags,
        sprinting,
        slots,
        selected,
        game_mode,
        vitals,
        unloaded,
    ) in &mut players
    {
        let slot_index = active_slot_index(using.0.hand, using.0.slot);
        let valid = can_act(unloaded, vitals, game_mode)
            && cancel_on_slot_change(using.0, selected.0).is_some()
            && slots.get(usize::from(slot_index)) == Some(target.stack)
            && stacks.kind(target.stack) == Some(target.kind);
        if !valid {
            clear_active_use(player, flags, commands.reborrow());
            continue;
        }
        let (next_state, tick_effects, elapsed_ticks) = match tick_use(using.0) {
            UseOutcome::Continuing {
                state,
                tick_effects,
            } => (Some(state), tick_effects, state.elapsed_ticks),
            UseOutcome::Completed {
                state,
                tick_effects,
            } => (None, tick_effects, state.elapsed_ticks),
        };
        if tick_effects {
            tick_sounds.write(TickConsumeSound {
                actor: player,
                stack: target.stack,
                pitch_step: (elapsed_ticks % 5) as u8,
            });
        }
        if let Some(state) = next_state {
            clear_sprint_if_disallowed(state.sprint_policy, sprinting);
            using.set_if_neq(UsingItem(state));
        } else {
            clear_active_use(player, flags, commands.reborrow());
            finishes.write(FinishUseItem {
                player,
                stack: target.stack,
                hand: using.0.hand,
                hotbar_slot: using.0.slot,
                kind: target.kind,
            });
        }
    }
}

pub(crate) fn finish_use_items(
    mut tick_sounds: MessageReader<TickConsumeSound>,
    mut finishes: MessageReader<FinishUseItem>,
    mut players: Query<FinishPlayerRow<'_>, With<PlayerHolders>>,
    mut context: FinishContext<'_, '_>,
) {
    for &tick_sound in tick_sounds.read() {
        emit_tick_sound(tick_sound, &players, &mut context);
    }
    for &finish in finishes.read() {
        complete_use(finish, players.reborrow(), &mut context);
    }
}

fn emit_tick_sound(
    tick_sound: TickConsumeSound,
    players: &Query<FinishPlayerRow<'_>, With<PlayerHolders>>,
    context: &mut FinishContext<'_, '_>,
) {
    let (Some(consumable), Some(registries), Ok((_, actor_transform, ..))) = (
        context.stacks.get::<Consumable>(tick_sound.stack),
        context.registries.as_deref(),
        players.get(tick_sound.actor),
    ) else {
        return;
    };
    let names = RegistryNames::new(registries, &context.table);
    let fallback = default_consume_sound(consumable.animation);
    if let Some(resolved) = resolve_sound(consumable.sound.as_ref(), fallback, &names, registries) {
        context.sounds.emit(
            tick_sound.actor,
            actor_transform,
            resolved,
            TICK_EFFECT_VOLUME,
            consume_tick_pitch(tick_sound.pitch_step),
        );
    }
}

#[derive(Clone, Copy)]
struct FinishActor {
    player: Entity,
    session: PlayerSession,
    origin: Transform,
    slot_index: u16,
    selected_slot: u8,
    mode: ConsumeMode,
    tick: u64,
}

fn complete_use(
    finish: FinishUseItem,
    mut players: Query<FinishPlayerRow<'_>, With<PlayerHolders>>,
    context: &mut FinishContext<'_, '_>,
) {
    if context.stacks.kind(finish.stack) != Some(finish.kind) {
        return;
    }
    let stack_count = context.stacks.count(finish.stack).map_or(1, Count::get);
    let remainder = context
        .stacks
        .get::<UseRemainder>(finish.stack)
        .map(|entry| ItemStack::normalize(entry.0.clone(), &*context.table));
    let food = context.stacks.get::<Food>(finish.stack).copied();
    let consumable = context.stacks.get::<Consumable>(finish.stack).cloned();
    let use_cooldown = context.stacks.get::<UseCooldown>(finish.stack).cloned();
    let Ok((
        owner,
        actor_transform,
        slots,
        selected,
        mut file_state,
        mut vitals,
        game_mode,
        unloaded,
        cooldowns,
    )) = players.get_mut(finish.player)
    else {
        return;
    };
    let slot_index = active_slot_index(finish.hand, finish.hotbar_slot);
    if !can_act(unloaded, vitals.as_deref(), game_mode)
        || (finish.hand == UseHand::Main && selected.0 != finish.hotbar_slot)
        || slots.get(usize::from(slot_index)) != Some(finish.stack)
    {
        return;
    }
    let actor = FinishActor {
        player: finish.player,
        session: owner.0,
        origin: *actor_transform,
        slot_index,
        selected_slot: selected.0,
        mode: if is_creative(game_mode) {
            ConsumeMode::Creative
        } else {
            ConsumeMode::Survival
        },
        tick: context.clock.as_deref().map_or(0, |value| value.0),
    };
    context.sounds.packets.write(engine_shared::to(
        actor.session,
        PacketPayload::EntityEvent(ClientboundEntityEvent {
            entity_id: engine_player::player_network_id(actor.session),
            entity_status: ClientboundEntityEvent::USE_ITEM_FINISH,
        }),
    ));
    let outcome = item_use::compute_consume_remainder(stack_count, actor.mode, remainder);
    apply_remainder(actor, finish.stack, slots, outcome, context);
    if let (Some(consumable), Some(registries)) =
        (consumable.as_ref(), context.registries.as_deref())
    {
        let names = RegistryNames::new(registries, &context.table);
        emit_completion_sounds(
            actor.player,
            &actor.origin,
            consumable,
            food.as_ref(),
            &names,
            registries,
            &mut context.sounds,
        );
        let seed = context.sounds.next_seed(actor.player) as u64;
        apply_consume_effects(
            &consumable.on_consume_effects,
            seed,
            &names,
            registries,
            file_state.reborrow(),
            vitals.as_mut().map(Mut::reborrow),
        );
    }
    if let Some(food) = food.as_ref() {
        apply_food(food, file_state);
    }
    if let Some(cooldown) = use_cooldown.as_ref()
        && let Some(group) = resolved_cooldown_group(Some(cooldown), finish.kind, &context.table)
    {
        apply_cooldown(
            cooldowns,
            &mut context.sounds.packets,
            actor.session,
            group,
            actor.tick,
            item_use::cooldown_ticks(cooldown.seconds),
        );
    }
}

fn build_remainder_slot_table(
    consumed_stack: Entity,
    slots: &Slots,
    stacks: &mut Stacks<'_, '_>,
    remainder: &ItemStack,
    max_stack: u8,
) -> [Slot; INVENTORY_SLOTS as usize] {
    let mut probe = remainder.clone();
    let mut slot_table = [Slot::Other; INVENTORY_SLOTS as usize];
    let candidate_slots = MAIN.chain([OFF_HAND]);
    for slot_index in candidate_slots {
        let index = usize::from(slot_index);
        let Some(entry) = slot_table.get_mut(index) else {
            continue;
        };
        *entry = match slots.get(index) {
            None => Slot::Empty,
            Some(existing) => {
                if let Some(count) = stacks.count(existing)
                    && {
                        probe.set_count(count);
                        stacks.equals_value(existing, &probe)
                    }
                {
                    let effective_count = if existing == consumed_stack {
                        count.get().saturating_sub(1)
                    } else {
                        count.get()
                    };
                    Slot::Alike {
                        room: max_stack.saturating_sub(effective_count),
                    }
                } else {
                    Slot::Other
                }
            }
        };
    }
    slot_table
}

fn apply_remainder(
    actor: FinishActor,
    stack: Entity,
    slots: &Slots,
    outcome: RemainderOutcome<ItemStack>,
    context: &mut FinishContext<'_, '_>,
) {
    let remainder = match outcome {
        RemainderOutcome::Unchanged => return,
        RemainderOutcome::EmptySlot | RemainderOutcome::DecrementSource { .. } => {
            context.commands.entity(stack).consume(1);
            return;
        }
        RemainderOutcome::ReplaceSlot { remainder } => {
            context.commands.entity(stack).consume(1);
            context
                .commands
                .spawn_stack(remainder)
                .put_at(actor.player, actor.slot_index);
            return;
        }
        RemainderOutcome::DecrementAndGive { remainder, .. } => {
            context.commands.entity(stack).consume(1);
            remainder
        }
    };
    let max_stack = Count::capacity(remainder.effective::<MaxStackSize>(&*context.table));
    let stacking = if max_stack > 1 && !remainder.is_damaged(&*context.table) {
        Stacking::Stacks
    } else {
        Stacking::Alone
    };
    let mut slot_table =
        build_remainder_slot_table(stack, slots, &mut context.stacks, &remainder, max_stack);
    let commands = &mut context.commands;
    let mut remaining = remainder.count().get();
    while remaining > 0 {
        let insertion = inventory_player::insert(
            remaining,
            max_stack,
            stacking,
            actor.selected_slot,
            |index| {
                slot_table
                    .get(usize::from(index))
                    .copied()
                    .unwrap_or(Slot::Other)
            },
            |index, moved| {
                let slot_index = usize::from(index);
                if let Some(Slot::Alike { room }) = slot_table.get(slot_index).copied()
                    && let Some(target) = slots.get(slot_index)
                    && let Some(next) = max_stack
                        .saturating_sub(room)
                        .checked_add(moved)
                        .and_then(Count::new)
                {
                    commands.entity(target).insert(next).touch();
                }
            },
        );
        for entry in &mut slot_table {
            if matches!(*entry, Slot::Alike { .. }) {
                *entry = Slot::Other;
            }
        }
        if let (Some(slot), Some(count)) = (insertion.empty, Count::new(insertion.filled)) {
            let mut copy = remainder.clone();
            copy.set_count(count);
            commands.spawn_stack(copy).put_at(actor.player, slot);
            if let Some(entry) = slot_table.get_mut(usize::from(slot)) {
                *entry = Slot::Other;
            }
            remaining = insertion.rest;
        } else {
            remaining = insertion.rest;
            break;
        }
    }
    while remaining > 0 {
        let chunk = remaining.min(max_stack).max(1);
        if let Some(count) = Count::new(chunk) {
            let mut copy = remainder.clone();
            copy.set_count(count);
            commands.spawn_stack(copy).drop_at(actor.origin.translation);
        }
        remaining -= chunk;
    }
}

fn emit_completion_sounds(
    player: Entity,
    actor_transform: &Transform,
    consumable: &Consumable,
    food: Option<&Food>,
    names: &RegistryNames<'_>,
    registries: &CurrentRegistries,
    sounds: &mut SoundSink<'_, '_>,
) {
    let fallback = default_consume_sound(consumable.animation);
    if let Some(resolved) = resolve_sound(consumable.sound.as_ref(), fallback, names, registries) {
        sounds.emit_neutral(player, actor_transform, resolved, FINISH_SOUND_VOLUME);
    }
    if food.is_some()
        && let Some(burp) = resolve_sound(None, SoundEvent::EntityPlayerBurp, names, registries)
    {
        sounds.emit_neutral(player, actor_transform, burp, BURP_SOUND_VOLUME);
    }
    for effect in &consumable.on_consume_effects {
        if let ConsumeEffect::PlaySound(sound_ref) = effect
            && let Some(resolved) = resolve_sound(Some(sound_ref), fallback, names, registries)
        {
            sounds.emit_neutral(player, actor_transform, resolved, FINISH_SOUND_VOLUME);
        }
    }
}

fn classify_use_spec(
    stacks: &mut Stacks<'_, '_>,
    stack: Entity,
    creative: bool,
    file_state: &PlayerFileState,
) -> Option<UseSpec> {
    let use_effects = stacks.get::<UseEffects>(stack).copied().unwrap_or_default();
    let sprint_policy = if use_effects.can_sprint {
        SprintPolicy::Allow
    } else {
        SprintPolicy::Forbid
    };
    if let Some(consumable) = stacks.get::<Consumable>(stack) {
        let consume_seconds = consumable.consume_seconds;
        let food = stacks.get::<Food>(stack);
        if !creative
            && food.is_some_and(|food| !food.can_always_eat)
            && file_state.food_level >= MAX_FOOD_LEVEL
        {
            return None;
        }
        return Some(UseSpec::consumable(
            consume_seconds,
            use_effects.speed_multiplier,
            sprint_policy,
        ));
    }
    stacks
        .get::<BlocksAttacks>(stack)
        .is_some()
        .then(|| UseSpec::continuous(use_effects.speed_multiplier, sprint_policy))
}

fn can_act(unloaded: bool, vitals: Option<&Vitals>, game_mode: Option<&PlayerGameMode>) -> bool {
    !unloaded
        && vitals.is_none_or(|health| health.is_alive() && health.has_health())
        && game_mode.is_none_or(|mode| mode.0 != GameMode::Spectator)
}

fn is_creative(game_mode: Option<&PlayerGameMode>) -> bool {
    game_mode.is_some_and(|mode| mode.0 == GameMode::Creative)
}

fn clear_sprint_if_disallowed(
    sprint_policy: SprintPolicy,
    sprinting: Option<Mut<PlayerSprinting>>,
) {
    if sprint_policy == SprintPolicy::Forbid
        && let Some(mut sprint) = sprinting
    {
        sprint.set_if_neq(PlayerSprinting(false));
    }
}

fn hand_slot(hand: Hand, selected: u8) -> Option<(UseHand, u8, u16)> {
    match hand {
        Hand::Main if HOTBAR.contains(&u16::from(selected)) => {
            Some((UseHand::Main, selected, u16::from(selected)))
        }
        Hand::Main => None,
        Hand::Off => Some((UseHand::Off, 0, OFF_HAND)),
    }
}

fn active_slot_index(hand: UseHand, hotbar_slot: u8) -> u16 {
    match hand {
        UseHand::Main => u16::from(hotbar_slot),
        UseHand::Off => OFF_HAND,
    }
}

fn clear_active_use(player: Entity, mut flags: Mut<LivingFlags>, mut commands: Commands) {
    flags.set_if_neq(flags.with_active_hand(None));
    commands.entity(player).remove::<(UsingItem, UsingTarget)>();
}

#[derive(Message, Clone, Debug, PartialEq, Eq)]
pub struct StartItemCooldown {
    pub player: Entity,
    pub cooldown_group: ResourceLocationBuf,
    pub duration_ticks: u32,
}

const _: () = assert!(
    mem::size_of::<StartItemCooldown>() == 40 && mem::align_of::<StartItemCooldown>() == 8,
    "StartItemCooldown stores player, group, and duration within 40 bytes at 8-byte alignment"
);

fn resolved_cooldown_location<'a>(
    use_cooldown: Option<&'a UseCooldown>,
    kind: Kind,
    table: &'a ItemTable,
) -> Option<ResourceLocation<'a>> {
    use_cooldown
        .and_then(UseCooldown::cooldown_group)
        .or_else(|| table.name(NameTable::Item, kind.0))
}

#[must_use]
pub fn resolved_cooldown_group(
    use_cooldown: Option<&UseCooldown>,
    kind: Kind,
    table: &ItemTable,
) -> Option<ResourceLocationBuf> {
    resolved_cooldown_location(use_cooldown, kind, table).map(ResourceLocation::to_buf)
}

#[must_use]
pub fn is_stack_on_cooldown(
    cooldowns: &CooldownMap,
    use_cooldown: Option<&UseCooldown>,
    kind: Kind,
    table: &ItemTable,
    current_tick: u64,
) -> bool {
    let Some(group) = resolved_cooldown_location(use_cooldown, kind, table) else {
        return false;
    };
    cooldowns
        .iter_active(current_tick)
        .any(|entry| group == entry.group.as_str())
}

fn apply_cooldown(
    mut cooldowns: Mut<'_, CooldownMap>,
    packets: &mut MessageWriter<OutboundPlayerPacket>,
    session: PlayerSession,
    cooldown_group: ResourceLocationBuf,
    tick: u64,
    duration_ticks: u32,
) {
    let was_active = cooldowns.is_on_cooldown(cooldown_group.as_str(), tick);
    if duration_ticks == 0 && !was_active {
        return;
    }
    cooldowns.start_cooldown(cooldown_group.as_str(), tick, duration_ticks);
    let duration = VarInt(i32::try_from(duration_ticks).unwrap_or(i32::MAX));
    packets.write(engine_shared::to(
        session,
        PacketPayload::Cooldown(ClientboundCooldown {
            cooldown_group,
            duration,
        }),
    ));
}

#[derive(QueryData)]
#[query_data(mutable)]
pub(crate) struct StartCooldownQuery {
    owner: &'static Owner,
    cooldowns: &'static mut CooldownMap,
    vitals: Option<&'static Vitals>,
}

pub(crate) fn handle_start_cooldowns(
    mut requests: MessageReader<StartItemCooldown>,
    mut players: Query<StartCooldownQuery, (With<PlayerHolders>, Without<UnloadedClient>)>,
    clock: Option<Res<BirthClock>>,
    mut packets: MessageWriter<OutboundPlayerPacket>,
) {
    let tick = clock.map_or(0, |value| value.0);
    for request in requests.read() {
        if let Ok(player) = players.get_mut(request.player)
            && player
                .vitals
                .is_none_or(|health| health.is_alive() && health.has_health())
        {
            apply_cooldown(
                player.cooldowns,
                &mut packets,
                player.owner.0,
                request.cooldown_group.clone(),
                tick,
                request.duration_ticks,
            );
        }
    }
}

pub(crate) fn clear_cooldowns_on_death_or_respawn(
    mut died: MessageReader<Died>,
    mut respawns: MessageReader<RespawnRequest>,
    mut players: Query<
        (
            &Owner,
            &mut CooldownMap,
            Has<UsingItem>,
            &mut LivingFlags,
            Has<UnloadedClient>,
        ),
        With<PlayerHolders>,
    >,
    clock: Option<Res<BirthClock>>,
    mut packets: MessageWriter<OutboundPlayerPacket>,
    mut commands: Commands,
) {
    let tick = clock.map_or(0, |value| value.0);
    let mut entities: SmallVec<[Entity; 4]> = died.read().map(|event| event.target).collect();
    entities.extend(respawns.read().map(|event| event.player));
    let mut cleared: SmallVec<[Entity; 4]> = SmallVec::new();
    for entity in entities {
        if cleared.contains(&entity) {
            continue;
        }
        cleared.push(entity);
        let Ok((owner, mut cooldowns, using, flags, unloaded)) = players.get_mut(entity) else {
            continue;
        };
        if using {
            clear_active_use(entity, flags, commands.reborrow());
        }
        if !unloaded {
            for entry in cooldowns.iter_active(tick) {
                if let Ok(cooldown_group) = ResourceLocationBuf::read(&entry.group) {
                    packets.write(engine_shared::to(
                        owner.0,
                        PacketPayload::Cooldown(ClientboundCooldown {
                            cooldown_group,
                            duration: VarInt(0),
                        }),
                    ));
                }
            }
        }
        if *cooldowns != CooldownMap::new() {
            cooldowns.clear();
        }
    }
}
