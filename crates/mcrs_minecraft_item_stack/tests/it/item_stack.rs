use std::sync::LazyLock;

use mcrs_minecraft_item_component::Builtin;
use mcrs_minecraft_item_component::Count;
use mcrs_minecraft_item_component::Damage;
use mcrs_minecraft_item_component::ItemTemplate;
use mcrs_minecraft_item_component::Kind;
use mcrs_minecraft_item_component::MaxDamage;
use mcrs_minecraft_item_component::Rarity;
use mcrs_minecraft_item_component::RepairCost;
use mcrs_minecraft_item_component::Unbreakable;
use mcrs_minecraft_item_stack::BreakBehavior;
use mcrs_minecraft_item_stack::DamageOutcome;
use mcrs_minecraft_item_stack::ItemStack;
use mcrs_minecraft_item_stack::Prototype;
use mcrs_minecraft_item_stack::Prototypes;
use mcrs_test_alloc::allocations;

static TABLE: LazyLock<[Prototype; 2]> = LazyLock::new(|| {
    [
        Prototype::new(Box::new([
            Builtin::Rarity(Rarity::Rare),
            Builtin::Damage(Damage(0)),
        ])),
        Prototype::new(Box::new([])),
    ]
});

fn count(count: u8) -> Count {
    Count::new(count).expect("the test counts are not zero")
}

fn stack(kind: u16, items: u8) -> ItemStack {
    ItemStack::new(Kind(kind), count(items))
}

#[test]
fn stk_eq_001_a_patch_that_restates_the_prototype_has_the_same_components_as_no_patch() {
    let restated = ItemTemplate::new(Kind(0), count(1)).set(Rarity::Rare);
    let restated = ItemStack::normalize(restated, &TABLE[..]);
    assert!(restated.same_components(&stack(0, 1)));
}

#[test]
fn stacks_compare_by_item_then_components_then_count() {
    let table = &TABLE[..];
    let cases: [(&str, ItemStack, ItemStack, [bool; 3]); 8] = [
        (
            "a set of the prototype value",
            stack(0, 1).set(Rarity::Rare, table),
            stack(0, 1),
            [true, true, true],
        ),
        (
            "a removal of a type that the prototype does not have",
            stack(0, 1).unset::<RepairCost>(table),
            stack(0, 1),
            [true, true, true],
        ),
        (
            "a removal of a prototype component",
            stack(0, 1).unset::<Rarity>(table),
            stack(0, 1),
            [true, false, false],
        ),
        (
            "a set back to the prototype value after a change",
            stack(0, 1).set(Damage(3), table).set(Damage(0), table),
            stack(0, 1),
            [true, true, true],
        ),
        (
            "different values of one type",
            stack(0, 1).set(Damage(1), table),
            stack(0, 1).set(Damage(2), table),
            [true, false, false],
        ),
        (
            "a value against a removal of one type",
            stack(1, 1).set(Damage(0), table),
            stack(1, 1).unset::<Damage>(table),
            [true, false, false],
        ),
        (
            "different counts",
            stack(0, 1),
            stack(0, 64),
            [true, true, false],
        ),
        (
            "different items",
            stack(0, 1),
            stack(1, 1),
            [false, false, false],
        ),
    ];
    for (name, left, right, expected) in cases {
        let compared = [
            left.same_item(&right),
            left.same_components(&right),
            left.exact(&right),
        ];
        assert_eq!(compared, expected, "{name}");
    }
}

#[test]
fn a_copy_of_a_stack_with_an_empty_patch_allocates_nothing() {
    let held = stack(0, 1);
    let before = allocations();
    let copy = held.clone();
    let allocated = allocations() - before;
    assert!(copy.exact(&held), "a copy is the same stack");
    assert_eq!(allocated, 0);
}

struct ToolPrototypes(Prototype);

impl Prototypes for ToolPrototypes {
    fn prototype(&self, _kind: Kind) -> Option<&Prototype> {
        Some(&self.0)
    }
}

fn tool_prototypes() -> ToolPrototypes {
    ToolPrototypes(Prototype::new(Box::new([
        Builtin::MaxDamage(MaxDamage(32)),
        Builtin::Damage(Damage(0)),
    ])))
}

#[test]
fn durability_predicates_and_defaults() {
    let defaults = tool_prototypes();
    let fresh = stack(7, 1);
    let unbreakable = fresh.clone().set(Unbreakable, &defaults);
    let no_damage = fresh.clone().unset::<Damage>(&defaults);
    let no_max = fresh.clone().unset::<MaxDamage>(&defaults);
    assert!(fresh.is_damageable(&defaults), "fresh tool is damageable");
    assert_eq!(fresh.max_damage(&defaults), 32, "max_damage default");
    assert_eq!(fresh.damage_value(&defaults), 0, "initial damage_value");
    assert!(!fresh.is_damaged(&defaults), "fresh stack is not damaged");
    assert!(!fresh.is_broken(&defaults), "fresh stack is not broken");
    assert!(
        !fresh.next_damage_will_break(&defaults),
        "fresh will not break"
    );
    assert!(
        !unbreakable.is_damageable(&defaults),
        "unbreakable not damageable"
    );
    assert!(
        !no_damage.is_damageable(&defaults),
        "no Damage not damageable"
    );
    assert!(
        !no_max.is_damageable(&defaults),
        "no MaxDamage not damageable"
    );
    assert!(!no_damage.is_damaged(&defaults), "no Damage not damaged");
}

#[test]
fn durability_damage_lifecycle_and_normalization() {
    use BreakBehavior::{BreakAtMax, ClampBelowMax};
    use DamageOutcome::{Broken, Damaged, Unchanged};

    let defaults = tool_prototypes();
    let fresh = stack(7, 1);

    let (damaged, outcome) = fresh.clone().apply_damage(10, BreakAtMax, &defaults);
    let damaged = damaged.expect("survives below max");
    assert_eq!(outcome, Damaged(10), "damaged outcome");
    assert!(
        damaged.is_damaged(&defaults),
        "damaged stack reports is_damaged"
    );
    assert_eq!(damaged.damage_value(&defaults), 10, "updated damage_value");

    let (repaired, outcome) = damaged.apply_damage(-20, BreakAtMax, &defaults);
    let repaired = repaired.expect("repair returns to zero");
    assert_eq!(outcome, Damaged(0), "repaired outcome");
    assert!(repaired.patch().is_empty(), "repair normalizes Damage(0)");

    let (clamped, outcome) = fresh.clone().apply_damage(99, ClampBelowMax, &defaults);
    let clamped = clamped.expect("clamp keeps alive");
    assert_eq!(outcome, Damaged(31), "clamped to max - 1");
    assert!(
        clamped.next_damage_will_break(&defaults),
        "max - 1 breaks next"
    );
    assert!(!clamped.is_broken(&defaults), "max - 1 is not broken");

    let (same, outcome) = clamped.clone().apply_damage(5, ClampBelowMax, &defaults);
    assert_eq!(outcome, Unchanged, "clamp at ceiling is Unchanged");
    assert_eq!(
        same.map(|stack| stack.damage_value(&defaults)),
        Some(31),
        "stays 31"
    );

    let (broken, outcome) = clamped.apply_damage(1, BreakAtMax, &defaults);
    assert!(broken.is_none(), "single stack breaks at max");
    assert_eq!(outcome, Broken(Kind(7)), "broken outcome");

    let (remaining, outcome) = stack(7, 3)
        .set(Damage(31), &defaults)
        .apply_damage(1, BreakAtMax, &defaults);
    let remaining = remaining.expect("stacked decrements");
    assert_eq!(
        (remaining.count().get(), remaining.damage_value(&defaults)),
        (2, 32),
        "count=2"
    );
    assert_eq!(outcome, Broken(Kind(7)), "stacked break outcome");

    let unbreakable = fresh.set(Unbreakable, &defaults);
    let (same, outcome) = unbreakable.clone().apply_damage(5, BreakAtMax, &defaults);
    assert_eq!(outcome, Unchanged, "unbreakable Unchanged");
    assert!(
        ItemStack::exact_option(same.as_ref(), Some(&unbreakable)),
        "unbreakable stack untouched"
    );

    let at_max = stack(7, 1).set(Damage(32), &defaults);
    assert!(at_max.is_broken(&defaults), "Damage(max) is broken");
    for behavior in [BreakAtMax, ClampBelowMax] {
        let (same, outcome) = at_max.clone().apply_damage(0, behavior, &defaults);
        assert_eq!(
            outcome, Unchanged,
            "STK-DMG-005 0-dmg Unchanged ({behavior:?})"
        );
        assert!(
            ItemStack::exact_option(same.as_ref(), Some(&at_max)),
            "STK-DMG-005 keeps max ({behavior:?})"
        );
    }
}
