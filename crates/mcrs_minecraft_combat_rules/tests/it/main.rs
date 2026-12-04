use core::hint;
use std::borrow::Cow;

use glam::DVec3;
use mcrs_minecraft_combat_rules::{
    self as combat, BlockingOutcome, BlockingUseState, ReachBounds, ReachMode, ReachVerdict,
    TargetBounds,
};
use mcrs_minecraft_damage::{
    DamageSource, DamageTags, DamageTypeRules, Hit, HitOutcome, HitRecord, HitReport, Vitals,
};
use mcrs_minecraft_item_component::{
    AttackRange, BlocksAttacks, ConsumeEffect, DamageReduction, DamageTypeId, DamageTypeSet,
    DamageTypeTagId, DeathProtection, ItemDamage, MinimumAttackCharge, Weapon,
};
use mcrs_test_alloc::CountingAllocator;

#[global_allocator]
static GLOBAL: CountingAllocator = CountingAllocator;

const MELEE: u32 = 0;
const BYPASS: u32 = 1;
const VOID: u32 = 2;

fn hit(damage_kind: u32, amount: f32, position: Option<DVec3>) -> Hit {
    let mut source = DamageSource::of(damage_kind);
    source.position = position;
    Hit::new(amount, source)
}

fn tag_match(tag_id: u16, damage_kind: u32) -> bool {
    tag_id == 0 && damage_kind == BYPASS
}

fn hurt_at(rules: &DamageTypeRules, vitals: &mut Vitals, kind: u32, amount: f32) -> HitReport {
    let mut record = HitRecord::default();
    let incoming = hit(kind, amount, None);
    let armor = Default::default();
    let rule = Default::default();
    mcrs_minecraft_damage::hurt(vitals, &mut record, &armor, rules, &rule, incoming, 1)
}

fn target_box_at(offset_z: f64) -> TargetBounds {
    let min = DVec3::new(-0.3, 0.0, offset_z - 0.3);
    TargetBounds::new(min, DVec3::new(0.3, 1.8, offset_z + 0.3))
}

fn unblocked(remaining_damage: f32) -> BlockingOutcome {
    let mut outcome = BlockingOutcome::default();
    outcome.remaining_damage = remaining_damage;
    outcome
}

fn full_block(blocked: f32, wear: i32, disable: u32) -> BlockingOutcome {
    let mut outcome = BlockingOutcome::default();
    outcome.blocked_damage = blocked;
    outcome.item_damage = wear;
    outcome.disable_ticks = disable;
    outcome
}

fn verify_blocking(shield: &BlocksAttacks, axe: &Weapon) {
    let offset = |offset_x, offset_z| Some(DVec3::new(offset_x, 0.0, offset_z));
    let front = offset(0.0, 3.0);
    let side = offset(3.0, 0.0);
    let back = offset(0.0, -3.0);
    let weapon = Some(axe);
    let limit = f32::MAX;
    let delay_valid =
        combat::block_delay_ticks(0.25) == 5 && combat::block_delay_ticks(limit) == u32::MAX;
    let disable_valid = combat::shield_disable_ticks(5.0, 0.5) == 50
        && combat::shield_disable_ticks(limit, 2.0) == u32::MAX;
    let saturated = combat::shield_item_damage(0.0, limit, 1.0, limit);
    let wear_valid = combat::shield_item_damage(3.0, 1.0, 1.0, 3.0) == 4 && saturated == i32::MAX;
    let yaw_angle = combat::horizontal_attack_angle_degrees(DVec3::ZERO, 90.0, offset(-3.0, 0.0));
    let far_angle =
        combat::horizontal_attack_angle_degrees(DVec3::ZERO, 0.0, offset(1.0E308, 1.0E308));
    assert!(
        delay_valid && disable_valid && wear_valid && yaw_angle < 0.01 && far_angle == 180.0,
        "scalar shield delay, disable, wear, and yaw rules match"
    );

    let check = |blocks: &BlocksAttacks, state, incoming, expected| {
        let evaluate = combat::evaluate_blocks_attacks;
        let actual = evaluate(blocks, weapon, state, DVec3::ZERO, 0.0, incoming, tag_match);
        assert_eq!(actual, expected, "blocking outcome matches expected");
    };
    let early = BlockingUseState::Active(4);
    let active = BlockingUseState::Active(5);
    let disabled = BlockingUseState::Disabled;
    let side_hit = hit(MELEE, 2.9, side);
    check(shield, early, hit(MELEE, 8.0, front), unblocked(8.0));
    check(shield, disabled, hit(MELEE, 8.0, front), unblocked(8.0));
    check(shield, active, side_hit, full_block(2.9, 0, 100));
    check(shield, active, hit(MELEE, 8.0, back), unblocked(8.0));
    check(shield, active, hit(BYPASS, 8.0, front), unblocked(8.0));
    check(shield, active, hit(MELEE, 6.0, None), unblocked(6.0));

    let damage_set = |ids| Some(DamageTypeSet::Types(Cow::Borrowed(ids)));
    let mut layered = BlocksAttacks {
        disable_cooldown_scale: 0.5,
        bypassed_by: damage_set(&[DamageTypeId(2)]),
        damage_reductions: Vec::new(),
        ..Default::default()
    };
    for (kind, base) in [(damage_set(&[DamageTypeId(0)]), 4.0), (None, 6.0)] {
        let mut entry = DamageReduction::new();
        entry.kind = kind;
        entry.base = base;
        entry.factor = 0.0;
        layered.damage_reductions.push(entry);
    }
    let frontal = hit(MELEE, 8.0, front);
    check(&layered, active, frontal, full_block(8.0, 8, 50));
    check(&layered, active, hit(VOID, 8.0, front), unblocked(8.0));
    let mut entry = DamageReduction::new();
    entry.factor = 2.0;
    layered.damage_reductions.push(entry);
    let extreme = hit(MELEE, limit, front);
    check(&layered, active, extreme, full_block(limit, i32::MAX, 50));
}

fn verify_reach(spear: &AttackRange, totem: &DeathProtection, rules: &DamageTypeRules) {
    let eye = DVec3::new(0.0, 1.62, 0.0);
    let check_reach = |mode, offset_z, tolerance, expected| {
        let target = target_box_at(offset_z);
        let verdict = combat::evaluate_attack_range(spear, mode, eye, target, tolerance);
        assert_eq!(verdict, expected, "attack reach matches expected verdict");
    };
    check_reach(ReachMode::Survival, 0.0, 0.0, ReachVerdict::TooClose);
    check_reach(ReachMode::Survival, 4.7, 0.0, ReachVerdict::InRange);
    check_reach(ReachMode::Survival, 6.0, 0.0, ReachVerdict::TooFar);
    check_reach(ReachMode::Creative, 6.0, 0.0, ReachVerdict::InRange);
    check_reach(ReachMode::Mob, 2.5, 0.0, ReachVerdict::InRange);
    check_reach(ReachMode::Survival, 2.0, -1.0, ReachVerdict::InvalidRange);

    let valid_body =
        TargetBounds::of_body(DVec3::new(0.0, 0.0, 4.0), 0.6, 1.8) == Some(target_box_at(4.0));
    let invalid_body = TargetBounds::of_body(DVec3::ZERO, -0.1, 1.0)
        .or_else(|| TargetBounds::of_body(DVec3::ZERO, 0.6, f64::NAN));
    assert!(
        valid_body && invalid_body.is_none(),
        "of_body validates box dimensions"
    );

    let bounds = ReachBounds::new(0.0, 4.5, 0.3);
    let nan_box = TargetBounds::new(DVec3::splat(f64::NAN), DVec3::ONE);
    let flipped_box = TargetBounds::new(DVec3::ZERO, DVec3::new(-1.0, 1.0, 1.0));
    for target_bounds in [nan_box, flipped_box] {
        let verdict = combat::check_reach_bounds(bounds, eye, target_bounds, 0.0);
        let rejected =
            verdict == ReachVerdict::InvalidRange && target_bounds.nearest_distance(eye).is_nan();
        assert!(rejected, "invalid target bounds fail reach check");
    }

    let zero_speeds = [1.0E-40, 0.0, -1.0, f64::NAN]
        .into_iter()
        .all(|speed| combat::attack_strength_scale(4, speed) == 0.0);
    let scale_valid = zero_speeds
        && !combat::has_minimum_attack_charge(10, 1.0E-40, 0.5)
        && !combat::has_minimum_attack_charge(7, 20.0 / 13.0, 1.0)
        && combat::weapon_attack_item_damage(None) == 1;
    assert!(scale_valid, "weapon scale, charge, and default wear match");

    for (damage_kind, amount) in [(MELEE, 5.0), (VOID, 100.0)] {
        let mut vitals = Vitals::new(20.0);
        let mut report = hurt_at(rules, &mut vitals, damage_kind, amount);
        let outcome = combat::evaluate_death_protection_component(
            totem,
            &mut vitals,
            &mut report,
            damage_kind,
            rules,
        );
        assert!(!outcome.triggered, "death protection respects bypass rules");
    }

    let mut dead = Vitals::new(20.0);
    dead.health = 0.0;
    dead.death_time = Some(7);
    let mut rejected = hurt_at(rules, &mut dead, MELEE, 10.0);
    let revived =
        combat::evaluate_death_protection_component(totem, &mut dead, &mut rejected, MELEE, rules);
    let preserved = rejected.outcome == HitOutcome::Rejected
        && !revived.triggered
        && dead.death_time == Some(7);
    assert!(preserved, "rejected hit preserves existing death timer");
}

#[test]
fn combat_rules_and_zero_allocations() {
    let probe_before = mcrs_test_alloc::allocations();
    hint::black_box(vec![0_u8; 8]);
    assert!(
        mcrs_test_alloc::allocations() > probe_before,
        "counting allocator tracks heap activity"
    );

    let shield = BlocksAttacks {
        block_delay_seconds: 0.25,
        bypassed_by: Some(DamageTypeSet::Tag(DamageTypeTagId(0))),
        item_damage: ItemDamage {
            threshold: 3.0,
            base: 1.0,
            factor: 1.0,
        },
        ..Default::default()
    };
    let spear = AttackRange {
        min_reach: 2.0,
        max_reach: 4.5,
        max_creative_reach: 6.5,
        hitbox_margin: 0.125,
        mob_factor: 0.5,
        ..AttackRange::DEFAULT
    };
    let axe = Weapon {
        item_damage_per_attack: 2,
        disable_blocking_for_seconds: 5.0,
    };
    let empty_tags = DamageTags::empty();
    let void_tags = DamageTags::BYPASSES_INVULNERABILITY;
    let rules = DamageTypeRules::new([empty_tags, empty_tags, void_tags]);
    let eye = DVec3::new(0.0, 1.62, 0.0);
    let target = target_box_at(4.0);
    let frontal = hit(MELEE, 8.0, Some(DVec3::new(0.0, 0.0, 3.0)));
    let mut vitals = Vitals::new(20.0);
    let mut report = hurt_at(&rules, &mut vitals, MELEE, 25.0);
    let totem = DeathProtection {
        death_effects: vec![ConsumeEffect::ClearAllEffects],
    };
    let weapon = Some(&axe);
    let active_state = BlockingUseState::Active(5);
    let evaluate_block = combat::evaluate_blocks_attacks;
    let evaluate_death = combat::evaluate_death_protection_component;

    let before = mcrs_test_alloc::allocations();
    let blocked = evaluate_block(
        &shield,
        weapon,
        active_state,
        DVec3::ZERO,
        0.0,
        frontal,
        tag_match,
    );
    let reach = combat::evaluate_attack_range(&spear, ReachMode::Survival, eye, target, 0.0);
    let charged = combat::has_minimum_attack_charge(8, 20.0 / 13.0, MinimumAttackCharge(1.0).0);
    let scaled = combat::scaled_attack_damage(7.0, combat::attack_strength_scale(4, 4.0));
    let wear = combat::weapon_attack_item_damage(weapon);
    let saved = evaluate_death(&totem, &mut vitals, &mut report, MELEE, &rules);

    let allocated = mcrs_test_alloc::allocations() - before;
    assert_eq!(allocated, 0, "combat rule hot paths allocate nothing");

    let blocked = hint::black_box(blocked);
    let saved = hint::black_box(saved);
    assert_eq!(
        blocked,
        full_block(8.0, 9, 100),
        "frontal shield blocks melee"
    );
    let weapon_valid = (hint::black_box(scaled) - 5.936).abs() < 1.0E-4
        && hint::black_box(reach) == ReachVerdict::InRange
        && hint::black_box(charged)
        && hint::black_box(wear) == 2;
    let totem_valid = saved.triggered
        && !report.died
        && vitals.is_alive()
        && vitals.health == combat::SURVIVAL_HEALTH
        && saved.entity_event == Some(combat::TOTEM_ENTITY_EVENT)
        && saved.death_effects.len() == 1;
    assert!(
        weapon_valid && totem_valid,
        "weapon and totem hot path outcomes match"
    );

    verify_blocking(&shield, &axe);
    verify_reach(&spear, &totem, &rules);
}
