use std::num::NonZeroU8;

use mcrs_minecraft_enchantment_effects::{
    AttributeEffect, AttributeOperation, ConditionEvaluator, EnchantmentEffectRegistry,
    EnchantmentEntry, EnchantmentInstance, EnchantmentSlot, EnchantmentTagMask, LevelValue,
    MINING_EFFICIENCY_ATTRIBUTE_ID, SlotEnchantments, SlotMask, ValueComponent, ValueEffect,
    ValueEffectEntry, ValueRandom,
};
use mcrs_test_alloc::CountingAllocator;

#[global_allocator]
static GLOBAL: CountingAllocator = CountingAllocator;

const SUBMERGED_MINING_SPEED_ID: u16 = 34;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Predicate {
    Active,
    Inactive,
    MinimumLevel(i32),
}

#[derive(Clone, Copy)]
struct TestDriver {
    random: f32,
    evaluations: usize,
}

impl ConditionEvaluator<Predicate> for TestDriver {
    fn matches(&mut self, condition: &Predicate, level: i32) -> bool {
        self.evaluations += 1;
        match *condition {
            Predicate::Active => true,
            Predicate::Inactive => false,
            Predicate::MinimumLevel(required) => level >= required,
        }
    }
}

impl ValueRandom for TestDriver {
    fn next_f32(&mut self) -> f32 {
        self.random
    }
}

fn instance(id: u16, level: u8) -> EnchantmentInstance {
    EnchantmentInstance {
        id,
        level: NonZeroU8::new(level).unwrap_or(NonZeroU8::MIN),
    }
}

fn slot(slot: EnchantmentSlot, enchantments: &[EnchantmentInstance]) -> SlotEnchantments<'_> {
    SlotEnchantments { slot, enchantments }
}

fn sample_registry() -> EnchantmentEffectRegistry<Predicate> {
    use AttributeOperation::{AddMultipliedBase, AddMultipliedTotal, AddValue};
    use LevelValue::{Constant, Fraction, LevelsSquared, Linear};
    use ValueComponent::{
        ArmorEffectiveness, BlockExperience, DamageProtection, ItemDamage, RepairWithXp,
    };
    use ValueEffect::{Add, Multiply, RemoveBinomial, Set};
    let empty = EnchantmentTagMask::EMPTY;
    let linear = |base, step| Linear { base, step };
    let add = |base, step| Add {
        value: linear(base, step),
    };
    let effect = |attribute_id, operation, amount| AttributeEffect {
        attribute_id,
        operation,
        amount,
    };
    let make = |slots, tags, attributes: &[AttributeEffect], effects, immunity| {
        let mask = SlotMask::from_bits(slots);
        EnchantmentEntry::new(mask, tags, attributes.into(), effects, immunity)
    };
    let value = |slots, tags, component, requirements, effect| {
        let item = ValueEffectEntry {
            component,
            requirements,
            effect,
        };
        make(slots, tags, &[], Box::new([item]), Box::new([]))
    };
    let chance = Fraction {
        numerator: Box::new(linear(1.0, 1.0)),
        denominator: Box::new(linear(2.0, 1.0)),
    };
    let silk =
        EnchantmentTagMask::PREVENTS_ICE_MELTING.union(EnchantmentTagMask::PREVENTS_BEE_SPAWNS);
    let frost = make(
        4,
        empty,
        &[],
        Box::new([]),
        Box::new([Some(Predicate::Active), Some(Predicate::Inactive)]),
    );
    let active = Some(Predicate::Active);
    let zero = Set {
        value: Constant(0.0),
    };
    let efficiency = effect(
        MINING_EFFICIENCY_ATTRIBUTE_ID,
        AddValue,
        LevelsSquared { added: 1.0 },
    );
    let aqua = effect(
        SUBMERGED_MINING_SPEED_ID,
        AddMultipliedTotal,
        linear(4.0, 4.0),
    );
    let sequential = [
        effect(40, AddMultipliedTotal, Constant(0.25)),
        effect(40, AddMultipliedTotal, Constant(0.5)),
        effect(40, AddMultipliedBase, Constant(0.25)),
        effect(40, AddMultipliedBase, Constant(0.25)),
        effect(40, AddValue, Constant(0.5)),
    ];
    let mending_requirement = Some(Predicate::MinimumLevel(1));
    let double = Multiply {
        factor: Constant(2.0),
    };
    let infinite = Add {
        value: Constant(f32::INFINITY),
    };
    EnchantmentEffectRegistry::new(Box::new([
        make(1, empty, &[efficiency], Box::new([]), Box::new([])),
        make(32, empty, &[aqua], Box::new([]), Box::new([])),
        value(60, empty, DamageProtection, None, add(1.0, 1.0)),
        value(60, empty, DamageProtection, active, add(3.0, 3.0)),
        value(u8::MAX, empty, ItemDamage, None, RemoveBinomial { chance }),
        value(1, empty, ArmorEffectiveness, None, add(-0.15, -0.15)),
        value(1, silk, BlockExperience, None, zero.clone()),
        frost,
        value(u8::MAX, empty, RepairWithXp, mending_requirement, double),
        value(
            60,
            empty,
            DamageProtection,
            Some(Predicate::Inactive),
            add(99.0, 0.0),
        ),
        make(1, empty, &sequential, Box::new([]), Box::new([])),
        value(1, empty, BlockExperience, active, zero),
        value(1, empty, ArmorEffectiveness, None, infinite),
    ]))
}

#[test]
fn enchantment_effects_rules_and_zero_allocation() {
    let registry = sample_registry();
    verify_level_values_and_value_effects();
    verify_dispatch_and_zero_allocation(&registry);
}

fn verify_level_values_and_value_effects() {
    use LevelValue::{Clamped, Constant, Exponent, Fraction, LevelsSquared, Linear, Lookup};
    use ValueEffect::{Add, AllOf, Exponential, Multiply, RemoveBinomial, Set};
    let mut driver = TestDriver {
        random: 0.5,
        evaluations: 0,
    };
    let boxed = |value| Box::new(Constant(value));
    let fallback = Exponent {
        base: boxed(2.0),
        power: boxed(2.0),
    };
    let lookup = Lookup {
        values: Box::new([1.0, 2.0]),
        fallback: Box::new(fallback),
    };
    let ratio = Fraction {
        numerator: Box::new(LevelsSquared { added: 0.0 }),
        denominator: boxed(3.0),
    };
    let clamped = Clamped {
        inner: Box::new(lookup.clone()),
        minimum: 0.0,
        maximum: 2.0,
    };
    let linear = Linear {
        base: 1.0,
        step: 2.0,
    };
    let chained = AllOf {
        effects: Box::new([
            Set {
                value: Constant(4.0),
            },
            Add { value: linear },
            Multiply { factor: ratio },
            Exponential {
                base: Constant(2.0),
                exponent: clamped,
            },
        ]),
    };
    let zero_fraction = Fraction {
        numerator: boxed(5.0),
        denominator: boxed(0.0),
    };
    let exponential = |base, exponent| Exponential {
        base: Constant(base),
        exponent: Constant(exponent),
    };
    let remove =
        |v, c, s: &mut TestDriver| mcrs_minecraft_enchantment_effects::remove_binomial(v, c, s);
    let checks = [
        chained.apply(0.0, 3, &mut driver) == 108.0,
        exponential(1.1, 3.0).apply(5.0, 1, &mut driver).to_bits() == 6.655_f32.to_bits(),
        (exponential(10.0, 40.0).apply(1e-30, 1, &mut driver) - 1e10_f32).abs() < 1e4_f32,
        lookup.calculate(1) == 1.0 && lookup.calculate(0) == 4.0 && lookup.calculate(5) == 4.0,
        zero_fraction.calculate(1) == 0.0
            && RemoveBinomial {
                chance: Constant(0.75),
            }
            .apply(4.0, 1, &mut driver)
                == 0.0,
        remove(-2.0, 0.5, &mut driver) == -2.0 && remove(100_000.0, 0.25, &mut driver) == 75_000.0,
        remove(100_000.0, f32::NAN, &mut driver) == 100_000.0,
        remove(65_537.0, 0.5, &mut driver) == 32_769.0,
        ConditionEvaluator::matches(&mut (), &(), 1),
    ];
    assert_eq!(
        checks, [true; 9],
        "level values and value effect chains evaluate according to specification"
    );
}

fn verify_dispatch_and_zero_allocation(registry: &EnchantmentEffectRegistry<Predicate>) {
    use EnchantmentSlot::{Chest, Feet, Head, Legs, MainHand, OffHand, Saddle};
    use ValueComponent::{BlockExperience, DamageProtection, RepairWithXp};
    let delta =
        |kind, level| registry.mining_efficiency_delta(&[slot(kind, &[instance(0, level)])]);
    let water = |kind| {
        registry.evaluate_attribute_id(
            &[slot(kind, &[instance(1, 1)])],
            SUBMERGED_MINING_SPEED_ID,
            0.2,
        )
    };
    let mending = [instance(8, 1)];
    let mut visited = [Saddle; 2];
    let mut count = 0_usize;
    registry.visit_active_slots(
        &[slot(Head, &mending), slot(MainHand, &mending)],
        |kind, _, _| {
            if let Some(target) = visited.get_mut(count) {
                *target = kind;
                count += 1;
            }
        },
    );
    let protection = [instance(2, 4)];
    let feet = [instance(2, 4), instance(3, 4), instance(9, 1)];
    let full = [
        slot(Head, &protection),
        slot(Chest, &protection),
        slot(Legs, &protection),
        slot(Feet, &feet),
    ];
    let wrong = [slot(MainHand, &feet)];
    let (frost_items, efficiency_items) = ([instance(7, 1)], [instance(0, 5)]);
    let sequential_items = [instance(10, 1)];
    let (frost, efficiency) = (
        [slot(Feet, &frost_items)],
        [slot(MainHand, &efficiency_items)],
    );
    let sequential = [slot(MainHand, &sequential_items)];
    let (unbreaking, silk) = ([instance(4, 3)], [instance(6, 1)]);
    let (breach_one, breach_four) = ([instance(5, 1)], [instance(5, 4)]);
    let mut driver = TestDriver {
        random: 0.5,
        evaluations: 0,
    };
    let mut immune = driver;
    let before = mcrs_test_alloc::allocations();
    let factor = registry.dispatch_equipment_value(&full, DamageProtection, 0.0, &mut driver);
    let scaled = mcrs_minecraft_enchantment_effects::apply_damage_protection(10.0, factor);
    let armor_one = registry.modify_armor_absorption(&breach_one, 0.304, &mut driver);
    let armor_four = registry.modify_armor_absorption(&breach_four, 0.304, &mut driver);
    let combined_bits = registry
        .evaluate_attribute_id(&sequential, 40, 1.5)
        .to_bits();
    let observed = core::hint::black_box([
        delta(MainHand, 1) == 2.0 && delta(MainHand, 3) == 10.0 && delta(OffHand, 5) == 0.0,
        water(Head) == 1.0 && water(MainHand) == 0.2 && visited == [MainHand, Head] && count == 2,
        registry.mining_efficiency_delta(&efficiency) == 26.0
            && combined_bits == 5.625_f64.to_bits(),
        factor == 28.0
            && registry.dispatch_equipment_value(&wrong, DamageProtection, 0.0, &mut driver) == 0.0
            && (scaled - 2.0).abs() < 1e-6,
        registry.reduce_item_damage(&unbreaking, 10, &mut driver) == 0
            && (armor_one - 0.154).abs() < 1e-6
            && armor_four == 0.0
            && registry.modify_armor_absorption(&[], f32::NAN, &mut driver) == 0.0
            && registry.modify_armor_absorption(&[instance(12, 1)], 0.2, &mut driver) == 1.0,
        registry.dispatch_item_value(&silk, BlockExperience, 1.0, &mut driver) == 0.0
            && registry.dispatch_item_value(&mending, RepairWithXp, 1.0, &mut driver) == 2.0
            && registry.is_damage_immune(&frost, &mut immune)
            && immune.evaluations == 1
            && registry.has_silk_touch_effect(&silk)
            && !registry.has_silk_touch_effect(&unbreaking)
            && !registry.has_silk_touch_effect(&[instance(11, 1)]),
    ]);
    let allocated = mcrs_test_alloc::allocations() - before;
    assert!(
        allocated == 0 && observed == [true; 6],
        "enchantment dispatch hot paths compute exact results with zero heap allocation"
    );
}
