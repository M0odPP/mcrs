use alloc::boxed::Box;
use core::num::NonZeroU8;

use crate::value::{LevelValue, ValueEffect, ValueRandom};

pub const MINING_EFFICIENCY_ATTRIBUTE_ID: u16 = 24;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[repr(u8)]
#[non_exhaustive]
pub enum EnchantmentSlot {
    MainHand = 0,
    OffHand = 1,
    Feet = 2,
    Legs = 3,
    Chest = 4,
    Head = 5,
    Body = 6,
    Saddle = 7,
}

impl EnchantmentSlot {
    pub const ALL: [Self; 8] = {
        use EnchantmentSlot::{Body, Chest, Feet, Head, Legs, MainHand, OffHand, Saddle};
        [MainHand, OffHand, Feet, Legs, Chest, Head, Body, Saddle]
    };
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct SlotMask(u8);

impl SlotMask {
    pub const EMPTY: Self = Self(0);

    #[must_use]
    pub const fn from_bits(bits: u8) -> Self {
        Self(bits)
    }

    #[must_use]
    pub const fn bits(self) -> u8 {
        self.0
    }

    #[must_use]
    pub const fn contains(self, slot: EnchantmentSlot) -> bool {
        (self.0 & (1_u8 << (slot as u8))) != 0
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct EnchantmentInstance {
    pub id: u16,
    pub level: NonZeroU8,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SlotEnchantments<'a> {
    pub slot: EnchantmentSlot,
    pub enchantments: &'a [EnchantmentInstance],
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[repr(u8)]
#[non_exhaustive]
pub enum AttributeOperation {
    AddValue = 0,
    AddMultipliedBase = 1,
    AddMultipliedTotal = 2,
}

#[derive(Clone, Debug, PartialEq)]
pub struct AttributeEffect {
    pub attribute_id: u16,
    pub operation: AttributeOperation,
    pub amount: LevelValue,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[repr(u8)]
#[non_exhaustive]
pub enum ValueComponent {
    DamageProtection,
    Damage,
    SmashDamagePerFallenBlock,
    Knockback,
    ArmorEffectiveness,
    ItemDamage,
    AmmoUse,
    ProjectilePiercing,
    ProjectileSpread,
    ProjectileCount,
    BlockExperience,
    MobExperience,
    EquipmentDrops,
    TridentReturnAcceleration,
    FishingTimeReduction,
    FishingLuckBonus,
    RepairWithXp,
    CrossbowChargeTime,
    TridentSpinAttackStrength,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct EnchantmentTagMask(u8);

impl EnchantmentTagMask {
    pub const EMPTY: Self = Self(0);
    pub const PREVENTS_BEE_SPAWNS: Self = Self(1 << 0);
    pub const PREVENTS_DECORATED_POT_SHATTERING: Self = Self(1 << 1);
    pub const PREVENTS_ICE_MELTING: Self = Self(1 << 2);
    pub const PREVENTS_INFESTED_SPAWNS: Self = Self(1 << 3);
    pub const SMELTS_LOOT: Self = Self(1 << 4);
    pub const CURSE: Self = Self(1 << 5);
    pub const SILK_TOUCH: Self = Self(0b0000_1111);

    #[must_use]
    pub const fn union(self, other: Self) -> Self {
        Self(self.0 | other.0)
    }

    #[must_use]
    pub const fn intersects(self, other: Self) -> bool {
        (self.0 & other.0) != 0
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct ValueEffectEntry<C> {
    pub component: ValueComponent,
    pub requirements: Option<C>,
    pub effect: ValueEffect,
}

pub trait ConditionEvaluator<C> {
    fn matches(&mut self, condition: &C, level: i32) -> bool;
}

impl ConditionEvaluator<()> for () {
    fn matches(&mut self, _condition: &(), _level: i32) -> bool {
        true
    }
}

pub trait EffectDriver<C>: ConditionEvaluator<C> + ValueRandom {}
impl<C, T: ConditionEvaluator<C> + ValueRandom> EffectDriver<C> for T {}

#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub struct EnchantmentEntry<C> {
    pub slots: SlotMask,
    pub tags: EnchantmentTagMask,
    pub attributes: Box<[AttributeEffect]>,
    pub value_effects: Box<[ValueEffectEntry<C>]>,
    pub damage_immunity: Box<[Option<C>]>,
}

impl<C> EnchantmentEntry<C> {
    #[must_use]
    pub const fn new(
        slots: SlotMask,
        tags: EnchantmentTagMask,
        attributes: Box<[AttributeEffect]>,
        value_effects: Box<[ValueEffectEntry<C>]>,
        damage_immunity: Box<[Option<C>]>,
    ) -> Self {
        Self {
            slots,
            tags,
            attributes,
            value_effects,
            damage_immunity,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct EnchantmentEffectRegistry<C>(Box<[EnchantmentEntry<C>]>);

fn apply_entries<C>(
    entries: &[ValueEffectEntry<C>],
    kind: ValueComponent,
    level: i32,
    value: &mut f32,
    driver: &mut impl EffectDriver<C>,
) {
    for item in entries {
        if item.component == kind
            && item
                .requirements
                .as_ref()
                .is_none_or(|condition| driver.matches(condition, level))
        {
            *value = item.effect.apply(*value, level, driver);
        }
    }
}

impl<C> EnchantmentEffectRegistry<C> {
    #[must_use]
    pub const fn new(entries: Box<[EnchantmentEntry<C>]>) -> Self {
        Self(entries)
    }

    #[must_use]
    pub fn entry(&self, id: u16) -> Option<&EnchantmentEntry<C>> {
        self.0.get(usize::from(id))
    }

    pub fn visit_active_slots(
        &self,
        slots: &[SlotEnchantments<'_>],
        mut visit: impl FnMut(EnchantmentSlot, i32, &EnchantmentEntry<C>),
    ) {
        for canonical in EnchantmentSlot::ALL {
            for active in slots {
                if active.slot != canonical {
                    continue;
                }
                for instance in active.enchantments {
                    if let Some(entry) = self.entry(instance.id)
                        && entry.slots.contains(canonical)
                    {
                        visit(canonical, i32::from(instance.level.get()), entry);
                    }
                }
            }
        }
    }

    #[must_use]
    pub fn dispatch_item_value(
        &self,
        items: &[EnchantmentInstance],
        kind: ValueComponent,
        mut value: f32,
        driver: &mut impl EffectDriver<C>,
    ) -> f32 {
        for item in items {
            if let Some(entry) = self.entry(item.id) {
                let level = i32::from(item.level.get());
                apply_entries(&entry.value_effects, kind, level, &mut value, driver);
            }
        }
        value
    }

    #[must_use]
    pub fn dispatch_equipment_value(
        &self,
        slots: &[SlotEnchantments<'_>],
        kind: ValueComponent,
        mut value: f32,
        driver: &mut impl EffectDriver<C>,
    ) -> f32 {
        self.visit_active_slots(slots, |_, level, entry| {
            apply_entries(&entry.value_effects, kind, level, &mut value, driver);
        });
        value
    }

    #[must_use]
    pub fn evaluate_attribute_id(&self, slots: &[SlotEnchantments<'_>], id: u16, base: f64) -> f64 {
        let mut sum = base;
        let mut result = base;
        for operation in [
            AttributeOperation::AddValue,
            AttributeOperation::AddMultipliedBase,
            AttributeOperation::AddMultipliedTotal,
        ] {
            if operation == AttributeOperation::AddMultipliedBase {
                result = sum;
            }
            self.visit_active_slots(slots, |_, level, entry| {
                for effect in &entry.attributes {
                    if effect.attribute_id == id && effect.operation == operation {
                        let amount = f64::from(effect.amount.calculate(level));
                        match operation {
                            AttributeOperation::AddValue => sum += amount,
                            AttributeOperation::AddMultipliedBase => result += sum * amount,
                            AttributeOperation::AddMultipliedTotal => result *= 1.0 + amount,
                        }
                    }
                }
            });
        }
        result
    }

    #[must_use]
    pub fn mining_efficiency_delta(&self, slots: &[SlotEnchantments<'_>]) -> f32 {
        self.evaluate_attribute_id(slots, MINING_EFFICIENCY_ATTRIBUTE_ID, 0.0) as f32
    }

    #[must_use]
    pub fn reduce_item_damage(
        &self,
        items: &[EnchantmentInstance],
        base_wear: i32,
        driver: &mut impl EffectDriver<C>,
    ) -> i32 {
        if base_wear <= 0 {
            return 0;
        }
        let wear =
            self.dispatch_item_value(items, ValueComponent::ItemDamage, base_wear as f32, driver);
        if wear.is_finite() {
            wear.max(0.0) as i32
        } else {
            0
        }
    }

    #[must_use]
    pub fn has_silk_touch_effect(&self, items: &[EnchantmentInstance]) -> bool {
        items.iter().any(|item| {
            self.entry(item.id).is_some_and(|entry| {
                let zeroes_experience = entry.value_effects.iter().any(|effect| {
                    effect.component == ValueComponent::BlockExperience
                        && effect.requirements.is_none()
                        && matches!(
                            effect.effect,
                            ValueEffect::Set {
                                value: LevelValue::Constant(amount)
                            } if amount == 0.0
                        )
                });
                entry.tags.intersects(EnchantmentTagMask::SILK_TOUCH) || zeroes_experience
            })
        })
    }

    #[must_use]
    pub fn modify_armor_absorption(
        &self,
        items: &[EnchantmentInstance],
        base: f32,
        driver: &mut impl EffectDriver<C>,
    ) -> f32 {
        let modified =
            self.dispatch_item_value(items, ValueComponent::ArmorEffectiveness, base, driver);
        let resolved = if !modified.is_nan() {
            modified
        } else if !base.is_nan() {
            base
        } else {
            0.0
        };
        resolved.clamp(0.0, 1.0)
    }

    #[must_use]
    pub fn is_damage_immune(
        &self,
        slots: &[SlotEnchantments<'_>],
        evaluator: &mut impl ConditionEvaluator<C>,
    ) -> bool {
        let mut immune = false;
        self.visit_active_slots(slots, |_, level, entry| {
            if immune {
                return;
            }
            for requirement in &entry.damage_immunity {
                if requirement
                    .as_ref()
                    .is_none_or(|condition| evaluator.matches(condition, level))
                {
                    immune = true;
                    break;
                }
            }
        });
        immune
    }
}

#[must_use]
pub fn apply_damage_protection(damage: f32, factor: f32) -> f32 {
    if damage.is_finite() && factor.is_finite() {
        damage * (1.0 - factor.clamp(0.0, 20.0) / 25.0)
    } else {
        damage
    }
}

const fn has_layout<T>(bytes: usize, alignment: usize) -> bool {
    core::mem::size_of::<T>() == bytes && core::mem::align_of::<T>() == alignment
}

const _: () = assert!(
    has_layout::<EnchantmentSlot>(1, 1)
        && has_layout::<SlotMask>(1, 1)
        && has_layout::<EnchantmentInstance>(4, 2)
        && has_layout::<AttributeOperation>(1, 1)
        && has_layout::<ValueComponent>(1, 1)
        && has_layout::<EnchantmentTagMask>(1, 1),
    "enchantment dispatch value types must preserve exact byte size and alignment"
);
