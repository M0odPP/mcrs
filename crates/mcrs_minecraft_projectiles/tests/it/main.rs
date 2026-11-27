use glam::DVec3;
use mcrs_minecraft_entity_key::EntityId;
use mcrs_minecraft_projectiles::{
    ARROW_DESPAWN_TICKS, ArrowHitOutcome, CollectorAccess, ENDER_PEARL_FALL_DAMAGE, EntityTarget,
    FlightCategory, LaunchInput, PickupOutcome, PickupPolicy, ProjectileAabb, ProjectileKind,
    ProjectileState, ProjectileWorld, StepOutcome, TridentReturnOutcome,
};
use mcrs_minecraft_random::legacy::LegacyRandom;
use mcrs_minecraft_random::xoroshiro::XoroshiroRandom;
use mcrs_test_alloc::CountingAllocator;
use mcrs_voxel::{BlockPos, BlockStateId};

#[global_allocator]
static GLOBAL: CountingAllocator = CountingAllocator;

struct Wall(Option<BlockPos>);

impl ProjectileWorld for Wall {
    fn block_state(&self, position: BlockPos) -> BlockStateId {
        if self.0 == Some(position) {
            return BlockStateId::checked(1, 2).unwrap_or(BlockStateId::AIR);
        }
        BlockStateId::AIR
    }

    fn visit_block_boxes(&self, block: BlockPos, mut visit: impl FnMut(ProjectileAabb) -> bool) {
        if self.0 == Some(block) {
            let _ = visit(ProjectileAabb::new(DVec3::ZERO, DVec3::ONE));
        }
    }
}

fn target(id: u64, coordinate_x: f64, coordinate_z: f64) -> EntityTarget {
    let position = DVec3::new(coordinate_x, 64.0, coordinate_z);
    let bounds = ProjectileAabb::of_body(position, 0.6, 1.8);
    EntityTarget::new(EntityId(id), bounds, position)
}

fn owner_target(id: u64, coordinate_x: f64, coordinate_z: f64) -> EntityTarget {
    let mut entry = target(id, coordinate_x, coordinate_z);
    entry.in_owner_group = true;
    entry
}

fn arrow(coordinate_x: f64, coordinate_y: f64, speed_x: f64) -> ProjectileState {
    let origin = DVec3::new(coordinate_x, coordinate_y, 0.5);
    ProjectileState::new(ProjectileKind::Arrow, origin, DVec3::X * speed_x, None)
}

fn step(state: &mut ProjectileState, world: &Wall, list: &[EntityTarget]) -> StepOutcome {
    mcrs_minecraft_projectiles::step_projectile(state, world, list, &mut LegacyRandom::new(1))
}

#[test]
fn projectile_rules_and_zero_allocation() {
    let empty = Wall(None);
    verify_launch_and_specifications();
    verify_flight_and_collision(&empty);
    verify_arrow_and_potion_hit_rules(&empty);
    verify_trident_and_pickup_rules();
    verify_zero_allocation_hot_paths(&empty);
}

fn verify_launch_and_specifications() {
    use FlightCategory::{Arrow as ArrowFlight, Thrown as ThrownFlight};
    use ProjectileKind::{
        Arrow, Egg, EnderPearl, LingeringPotion, Snowball, SpectralArrow, SplashPotion, Trident,
    };
    let arrow_specification = Arrow.spec();
    let snowball_specification = Snowball.spec();
    let potion_specification = SplashPotion.spec();
    let specifications_valid = arrow_specification == SpectralArrow.spec()
        && snowball_specification == Egg.spec()
        && snowball_specification == EnderPearl.spec()
        && potion_specification == LingeringPotion.spec()
        && (arrow_specification.air_drag, arrow_specification.water_drag) == (0.99, 0.6)
        && arrow_specification.base_damage == 2.0
        && snowball_specification.gravity == 0.03
        && snowball_specification.width == 0.25
        && snowball_specification.water_drag == 0.8
        && (
            arrow_specification.category,
            snowball_specification.category,
        ) == (ArrowFlight, ThrownFlight)
        && (potion_specification.category, potion_specification.gravity) == (ThrownFlight, 0.05)
        && (Trident.spec().water_drag, Trident.spec().base_damage) == (0.99, 8.0);
    let full_charge = mcrs_minecraft_projectiles::bow_launch(20)
        .unwrap_or(mcrs_minecraft_projectiles::thrown_launch(Arrow));
    let mut input = LaunchInput::new(Arrow, DVec3::new(0.0, 64.0, 0.0), full_charge);
    (input.shooter_eye_height, input.shooter_velocity) = (1.62, DVec3::new(0.1, -0.5, 0.2));
    input.owner = Some(EntityId(1));
    let shot = mcrs_minecraft_projectiles::launch_projectile(&input, &mut LegacyRandom::new(7));
    (input.kind, input.profile) = (
        EnderPearl,
        mcrs_minecraft_projectiles::thrown_launch(EnderPearl),
    );
    let pearl = mcrs_minecraft_projectiles::launch_projectile(&input, &mut XoroshiroRandom::new(7));
    (input.shooter_yaw, input.shooter_position) = (f32::NAN, DVec3::splat(f64::INFINITY));
    let safe = mcrs_minecraft_projectiles::launch_projectile(&input, &mut LegacyRandom::new(7));
    let eye_height = 64.0 + f64::from(1.62_f32) - f64::from(0.1_f32);
    let checks = [
        specifications_valid && full_charge.critical && !pearl.left_owner,
        mcrs_minecraft_projectiles::bow_launch(2).is_none()
            && mcrs_minecraft_projectiles::trident_launch(9).is_none()
            && mcrs_minecraft_projectiles::trident_launch(10).is_some(),
        mcrs_minecraft_projectiles::bow_launch(3)
            .is_some_and(|profile| (profile.speed - 0.3225).abs() < 1e-4),
        (full_charge.speed - 3.0).abs() < 1e-6
            && mcrs_minecraft_projectiles::thrown_launch(SplashPotion).pitch_offset == -20.0,
        (shot.position.y - eye_height).abs() < 1e-12 && (shot.velocity.z - 3.2).abs() < 0.2,
        safe.position.is_finite() && safe.velocity.is_finite(),
    ];
    assert_eq!(
        checks, [true; 6],
        "projectile specifications and launch rules match expected values"
    );
}

fn verify_flight_and_collision(empty: &Wall) {
    use ProjectileKind::{Snowball, SpectralArrow};
    let mut world = Wall(Some(BlockPos::new(5, 65, 0)));
    let (owner, enemy) = (owner_target(1, 0.0, 0.0), target(2, 2.5, 0.5));
    let mut owned = arrow(0.0, 65.0, 2.0);
    (owned.owner, owned.left_owner) = (Some(EntityId(1)), false);
    let near_owner = step(&mut owned, &world, &[owner]) == StepOutcome::Flew && !owned.left_owner;
    let cleared_owner = step(&mut owned, &world, &[owner]) == StepOutcome::Flew && owned.left_owner;
    let mut snowball = arrow(1.0, 64.5, 2.0);
    (snowball.kind, snowball.age_ticks) = (Snowball, 7);
    let edge = enemy.bounds.min.x - f64::from(0.3_f32);
    let within_tolerance = |value: f64| (value - edge).abs() < 1e-12;
    let snowball_hit_valid = matches!(
        step(&mut snowball, empty, &[enemy]),
        StepOutcome::HitEntity { hit, next_position }
            if within_tolerance(hit.point.x) && within_tolerance(next_position.x)
    ) && within_tolerance(snowball.position.x);
    let mut graze = arrow(1.0, 64.5, 3.0);
    (graze.position.z, graze.age_ticks) = (-0.05, 7);
    let mut blocked = graze;
    let grazed = step(&mut graze, empty, &[enemy]);
    let (mut inside, mut stuck) = (arrow(5.5, 65.5, 0.0), arrow(4.5, 65.5, 1.0));
    inside.despawn_ticks = 99;
    let stuck_inside = matches!(step(&mut inside, &world, &[]), StepOutcome::StuckInBlock(_));
    let stuck_wall = matches!(step(&mut stuck, &world, &[]), StepOutcome::StuckInBlock(_));
    let stuck_flags = stuck.in_ground
        && stuck.shake_ticks == 7
        && inside.shake_ticks == 0
        && inside.despawn_ticks == 0;
    for _ in 0..7 {
        let _ = step(&mut stuck, &world, &[]);
    }
    world.0 = None;
    let released = step(&mut stuck, &world, &[]) == StepOutcome::ReleasedFromGround;
    (stuck.in_ground, stuck.in_block_state) = (true, None);
    let saved_released = step(&mut stuck, &world, &[]) == StepOutcome::ReleasedFromGround;
    (stuck.in_ground, stuck.in_block_state) = (true, Some(BlockStateId::AIR));
    stuck.despawn_ticks = ARROW_DESPAWN_TICKS - 1;
    let despawned = step(&mut stuck, &world, &[]) == StepOutcome::DespawnedInGround;
    world.0 = Some(BlockPos::new(2, 64, 0));
    let sight_blocked = step(&mut blocked, &world, &[enemy]) == StepOutcome::Flew;
    let far_position = BlockPos::new(1_000_000_001, 64, 0);
    let far_ray = DVec3::new(1e9, 64.5, 0.5);
    let far_hit = mcrs_minecraft_projectiles::raycast_blocks(
        &Wall(Some(far_position)),
        far_ray,
        far_ray + DVec3::X * 3.0,
    );
    let clip = |min, max| ProjectileAabb::new(min, max).clip_segment(DVec3::ZERO, DVec3::ONE);
    let (start, end) = (DVec3::new(0.0, 65.0, 0.0), DVec3::new(4.0, 65.0, 0.0));
    let inverted_bounds =
        ProjectileAabb::new(DVec3::new(1.6, 64.0, 0.0), DVec3::new(1.5, 65.8, 0.6));
    let inverted_target =
        EntityTarget::new(EntityId(9), inverted_bounds, DVec3::new(1.55, 64.0, 0.3));
    let inverted_none = mcrs_minecraft_projectiles::sweep_entity_hit(
        &snowball,
        empty,
        &[inverted_target],
        start,
        end,
    )
    .is_none();
    let mut pierced = ProjectileState::new(SpectralArrow, DVec3::ZERO, DVec3::X, None);
    pierced.pierce_level = 1;
    pierced.pierced[0] = Some(EntityId(10));
    pierced.pierced_count = 1;
    let targets = [target(10, 1.5, 0.0), target(11, 2.5, 0.0)];
    let next_entity_id =
        mcrs_minecraft_projectiles::sweep_entity_hit(&pierced, empty, &targets, start, end)
            .map(|hit| hit.entity_id);
    let checks = [
        near_owner && cleared_owner && (owned.velocity.x - 1.9602).abs() < 1e-6,
        (
            mcrs_minecraft_projectiles::hit_margin(2),
            mcrs_minecraft_projectiles::hit_margin(8),
        ) == (0.0, f64::from(0.3_f32))
            && snowball_hit_valid
            && inverted_none,
        matches!(grazed, StepOutcome::HitEntity { .. }) && sight_blocked,
        stuck_inside
            && stuck_wall
            && stuck_flags
            && released
            && stuck.shake_ticks == 0
            && saved_released,
        despawned && stuck.removed && far_hit.is_some_and(|hit| hit.block_position == far_position),
        clip(DVec3::ONE, DVec3::ZERO).is_none() && clip(DVec3::NAN, DVec3::ONE).is_none(),
        mcrs_minecraft_projectiles::raycast_blocks(empty, DVec3::ZERO, DVec3::MAX).is_none()
            && next_entity_id == Some(EntityId(11)),
    ];
    assert_eq!(
        checks, [true; 7],
        "flight physics, grid traversal, and collision rules match expected outcomes"
    );
}

fn verify_arrow_and_potion_hit_rules(empty: &Wall) {
    use ProjectileKind::SpectralArrow;
    let mut random = XoroshiroRandom::new(9);
    let mut damage_arrow = arrow(0.0, 0.0, 3.00000005);
    let base_damage = mcrs_minecraft_projectiles::arrow_damage(&damage_arrow, &mut random);
    damage_arrow.critical = true;
    let critical_damage = mcrs_minecraft_projectiles::arrow_damage(&damage_arrow, &mut random);
    damage_arrow.base_damage = f64::NAN;
    let non_finite_damage = mcrs_minecraft_projectiles::arrow_damage(&damage_arrow, &mut random);
    let mut pierce = ProjectileState::new(SpectralArrow, DVec3::ZERO, DVec3::X, None);
    pierce.pierce_level = 1;
    let targets = [target(10, 1.5, 0.0), target(11, 2.5, 0.0)];
    let (start, end) = (DVec3::new(0.0, 65.0, 0.0), DVec3::new(4.0, 65.0, 0.0));
    let first_hit = mcrs_minecraft_projectiles::resolve_arrow_entity_hit(&mut pierce, EntityId(10));
    let same_hit = mcrs_minecraft_projectiles::resolve_arrow_entity_hit(&mut pierce, EntityId(10));
    let next_entity_id =
        mcrs_minecraft_projectiles::sweep_entity_hit(&pierce, empty, &targets, start, end)
            .map(|hit| hit.entity_id);
    let second_hit =
        mcrs_minecraft_projectiles::resolve_arrow_entity_hit(&mut pierce, EntityId(11));
    let mut single = arrow(0.0, 65.0, 1.0);
    let single_hit =
        mcrs_minecraft_projectiles::resolve_arrow_entity_hit(&mut single, EntityId(10));
    let mut slow = arrow(0.0, 64.0, 0.001);
    slow.pickup = PickupPolicy::Allowed;
    let slow_drop = mcrs_minecraft_projectiles::bounce_arrow(&mut slow, &mut random);
    let checks = [
        base_damage == 6.0 && (6.0..=10.0).contains(&critical_damage) && non_finite_damage == 0.0,
        ENDER_PEARL_FALL_DAMAGE == 5.0,
        first_hit == ArrowHitOutcome::Pierced
            && same_hit == ArrowHitOutcome::Pierced
            && next_entity_id == Some(EntityId(11))
            && second_hit == ArrowHitOutcome::StoppedConsumed
            && pierce.removed
            && single_hit == ArrowHitOutcome::StoppedInBody
            && single.removed,
        mcrs_minecraft_projectiles::potion_splash_scale(DVec3::ZERO, DVec3::X * 2.0) == Some(0.5)
            && mcrs_minecraft_projectiles::potion_splash_scale(DVec3::ZERO, DVec3::X * 4.0)
                .is_none()
            && mcrs_minecraft_projectiles::potion_splash_scale(DVec3::NAN, DVec3::ZERO).is_none(),
        slow_drop == ArrowHitOutcome::BouncedAndDropped && slow.removed,
    ];
    assert_eq!(
        checks, [true; 5],
        "arrow damage, piercing, bounce, and potion splash rules match expected outcomes"
    );
}

fn verify_trident_and_pickup_rules() {
    use ProjectileKind::Trident;
    let origin = DVec3::new(5.0, 64.0, 0.0);
    let owner_box = ProjectileAabb::of_body(origin - DVec3::Y * 0.5, 1.0, 2.0);
    let mut trident = ProjectileState::new(Trident, origin + DVec3::X * 0.8, DVec3::ZERO, None);
    trident.loyalty_level = 3;
    let mut drop_trident = ProjectileState::new(Trident, origin, DVec3::ZERO, None);
    (drop_trident.loyalty_level, drop_trident.pickup) = (1, PickupPolicy::Allowed);
    let mut discard_trident = ProjectileState::new(Trident, origin, DVec3::ZERO, None);
    (discard_trident.loyalty_level, discard_trident.pickup) = (1, PickupPolicy::CreativeOnly);
    let mut hit_trident = ProjectileState::new(Trident, origin, DVec3::new(2.0, -1.0, 2.0), None);
    hit_trident.loyalty_level = 1;
    let mut max_trident = ProjectileState::new(Trident, origin, DVec3::ZERO, None);
    max_trident.base_damage = f64::from(f32::MAX);
    let non_finite_loyalty = mcrs_minecraft_projectiles::step_trident_loyalty(
        &mut trident,
        Some(DVec3::NAN),
        Some(&owner_box),
    );
    let loyalty_return = mcrs_minecraft_projectiles::step_trident_loyalty(
        &mut trident,
        Some(origin),
        Some(&owner_box),
    );
    let dropped_loyalty =
        mcrs_minecraft_projectiles::step_trident_loyalty(&mut drop_trident, None, None);
    let discarded_loyalty =
        mcrs_minecraft_projectiles::step_trident_loyalty(&mut discard_trident, None, None);
    let trident_hit_damage =
        mcrs_minecraft_projectiles::resolve_trident_entity_hit(&mut hit_trident, 2.5);
    let trident_hit_velocity_matches = hit_trident.returning
        && !hit_trident.removed
        && (hit_trident.velocity - DVec3::new(-0.02, 0.1, -0.02)).length() < 1e-12;
    let trident_non_finite_bonus =
        mcrs_minecraft_projectiles::resolve_trident_entity_hit(&mut hit_trident, f32::NAN);
    let trident_overflow =
        mcrs_minecraft_projectiles::resolve_trident_entity_hit(&mut max_trident, f32::MAX);
    let mut pickup = arrow(5.0, 64.0, 0.0);
    (pickup.in_ground, pickup.pickup) = (true, PickupPolicy::CreativeOnly);
    let survival_pickup = mcrs_minecraft_projectiles::can_pickup_arrow(
        &pickup,
        &owner_box,
        CollectorAccess::SurvivalOwner,
    );
    let creative_pickup = mcrs_minecraft_projectiles::can_pickup_arrow(
        &pickup,
        &owner_box,
        CollectorAccess::Creative,
    );
    pickup.removed = true;
    let removed_pickup = mcrs_minecraft_projectiles::can_pickup_arrow(
        &pickup,
        &owner_box,
        CollectorAccess::Creative,
    );
    let mut trident_pickup = ProjectileState::new(Trident, origin, DVec3::ZERO, None);
    (trident_pickup.in_ground, trident_pickup.pickup) = (true, PickupPolicy::Allowed);
    let trident_other_pickup = mcrs_minecraft_projectiles::can_pickup_arrow(
        &trident_pickup,
        &owner_box,
        CollectorAccess::SurvivalOther,
    );
    let trident_owner_pickup = mcrs_minecraft_projectiles::can_pickup_arrow(
        &trident_pickup,
        &owner_box,
        CollectorAccess::SurvivalOwner,
    );
    let checks = [
        non_finite_loyalty == TridentReturnOutcome::InFlight
            && loyalty_return == TridentReturnOutcome::ReturnedToOwner
            && trident.removed,
        dropped_loyalty == TridentReturnOutcome::DroppedItem
            && drop_trident.removed
            && discarded_loyalty == TridentReturnOutcome::Discarded
            && discard_trident.removed
            && !discard_trident.returning,
        trident_hit_damage == 10.5
            && trident_hit_velocity_matches
            && trident_non_finite_bonus == 8.0
            && trident_overflow == f32::MAX
            && !max_trident.returning,
        survival_pickup == PickupOutcome::None
            && creative_pickup == PickupOutcome::CreativeDestroy
            && removed_pickup == PickupOutcome::None,
        (trident_other_pickup, trident_owner_pickup)
            == (PickupOutcome::None, PickupOutcome::GiveItem),
    ];
    assert_eq!(
        checks, [true; 5],
        "trident hit, loyalty return, and ground pickup rules match expected outcomes"
    );
}

fn verify_zero_allocation_hot_paths(empty: &Wall) {
    use ProjectileKind::Trident;
    let mut random = XoroshiroRandom::new(9);
    let targets = [target(10, 1.5, 0.0), target(11, 2.5, 0.0)];
    let end = DVec3::new(4.0, 65.0, 0.0);
    let origin = DVec3::new(5.0, 64.0, 0.0);
    let owner_box = ProjectileAabb::of_body(origin - DVec3::Y * 0.5, 1.0, 2.0);
    let mut trident_pickup = ProjectileState::new(Trident, origin, DVec3::ZERO, None);
    (trident_pickup.in_ground, trident_pickup.pickup) = (true, PickupPolicy::Allowed);
    let mut hot_arrow = arrow(0.0, 65.0, 4.0);
    let mut hot_trident = ProjectileState::new(Trident, origin + DVec3::X * 0.8, DVec3::X, None);
    hot_trident.loyalty_level = 2;
    hot_arrow.position.z = 0.0;
    let before = mcrs_test_alloc::allocations();
    let outcome = core::hint::black_box(step(&mut hot_arrow, empty, &targets));
    mcrs_minecraft_projectiles::finish_arrow_flight_step(&mut hot_arrow, end);
    let damage_outcome = core::hint::black_box(mcrs_minecraft_projectiles::arrow_damage(
        &hot_arrow,
        &mut random,
    ));
    let resolved = core::hint::black_box(mcrs_minecraft_projectiles::resolve_arrow_entity_hit(
        &mut hot_arrow,
        EntityId(11),
    ));
    let bounced = core::hint::black_box(mcrs_minecraft_projectiles::bounce_arrow(
        &mut hot_arrow,
        &mut random,
    ));
    let splash_scale = core::hint::black_box(mcrs_minecraft_projectiles::potion_splash_scale(
        DVec3::ZERO,
        DVec3::X,
    ));
    let trident_damage = core::hint::black_box(
        mcrs_minecraft_projectiles::resolve_trident_entity_hit(&mut hot_trident, 1.0),
    );
    let trident_return = core::hint::black_box(mcrs_minecraft_projectiles::step_trident_loyalty(
        &mut hot_trident,
        Some(origin),
        Some(&owner_box),
    ));
    let pickup_outcome = core::hint::black_box(mcrs_minecraft_projectiles::can_pickup_arrow(
        &trident_pickup,
        &owner_box,
        CollectorAccess::SurvivalOwner,
    ));
    let zero_allocation_verified = mcrs_test_alloc::allocations() - before == 0
        && matches!(outcome, StepOutcome::HitEntity { .. })
        && damage_outcome > 0.0
        && resolved == ArrowHitOutcome::StoppedInBody
        && bounced == ArrowHitOutcome::Bounced
        && splash_scale.is_some()
        && trident_damage == 9.0
        && trident_return == TridentReturnOutcome::ReturnedToOwner
        && pickup_outcome == PickupOutcome::GiveItem;
    assert!(
        zero_allocation_verified,
        "projectile flight and hit hot paths allocate zero heap memory"
    );
}
