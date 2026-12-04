use crate::crafting_rules::ItemId;
use crate::furnace_fuel::FurnaceFuel;
use crate::furnace_station::{FurnaceInputKind, FurnaceSlot, FurnaceStation, RecipeId};

const fn non_zero_limit(limit: u8) -> u8 {
    if limit == 0 { 1 } else { limit }
}

#[non_exhaustive]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FurnaceStack {
    pub item: ItemId,
    pub count: u8,
    pub max_stack_size: u8,
}

impl FurnaceStack {
    #[must_use]
    pub const fn new(item: ItemId, count: u8, max_stack_size: u8) -> Self {
        Self {
            item,
            count,
            max_stack_size,
        }
    }

    #[must_use]
    pub const fn can_merge(self, item: ItemId, amount: u8) -> bool {
        if amount == 0 || self.item.0 != item.0 {
            return false;
        }
        matches!(
            self.count.checked_add(amount),
            Some(total) if total <= non_zero_limit(self.max_stack_size)
        )
    }
}

#[non_exhaustive]
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SmeltingRecipe {
    pub recipe: RecipeId,
    pub result_item: ItemId,
    pub result_count: u8,
    pub result_max_stack_size: u8,
    pub base_cook_time: u16,
    pub experience: f32,
    pub input_kind: FurnaceInputKind,
}

impl SmeltingRecipe {
    #[must_use]
    pub const fn new(
        recipe: RecipeId,
        result_item: ItemId,
        base_cook_time: u16,
        experience: f32,
    ) -> Self {
        Self {
            recipe,
            result_item,
            result_count: 1,
            result_max_stack_size: 64,
            base_cook_time,
            experience,
            input_kind: FurnaceInputKind::Standard,
        }
    }

    #[must_use]
    pub const fn with_output_stack(mut self, result_count: u8, result_max_stack_size: u8) -> Self {
        self.result_count = result_count;
        self.result_max_stack_size = result_max_stack_size;
        self
    }

    #[must_use]
    pub const fn with_input_kind(mut self, input_kind: FurnaceInputKind) -> Self {
        self.input_kind = input_kind;
        self
    }
}

pub trait SmeltingRules {
    fn cooking_fuel(&self, item: ItemId) -> Option<FurnaceFuel>;
    fn fuel_remainder(&self, _item: ItemId) -> Option<FurnaceStack> {
        None
    }
    fn is_empty_bucket(&self, _item: ItemId) -> bool {
        false
    }
    fn water_bucket(&self) -> Option<FurnaceStack> {
        None
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum BucketFill {
    #[default]
    Unchanged,
    FilledWater,
}

#[non_exhaustive]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct FurnaceSlots {
    pub input: Option<FurnaceStack>,
    pub fuel: Option<FurnaceStack>,
    pub output: Option<FurnaceStack>,
}

impl FurnaceSlots {
    #[must_use]
    pub const fn new() -> Self {
        Self {
            input: None,
            fuel: None,
            output: None,
        }
    }

    #[must_use]
    pub const fn has_input(&self) -> bool {
        matches!(self.input, Some(stack) if stack.count > 0)
    }

    #[must_use]
    pub const fn can_accept_output(&self, recipe: &SmeltingRecipe) -> bool {
        if recipe.result_count == 0 {
            return false;
        }
        match self.output {
            Some(existing) => existing.can_merge(recipe.result_item, recipe.result_count),
            None => recipe.result_count <= non_zero_limit(recipe.result_max_stack_size),
        }
    }

    #[must_use]
    pub const fn can_smelt(&self, recipe: &SmeltingRecipe) -> bool {
        self.has_input() && self.can_accept_output(recipe)
    }

    #[must_use]
    pub fn can_place_in_slot(slot: FurnaceSlot, item: ItemId, rules: &impl SmeltingRules) -> bool {
        match slot {
            FurnaceSlot::Input => true,
            FurnaceSlot::Fuel => rules.cooking_fuel(item).is_some() || rules.is_empty_bucket(item),
            FurnaceSlot::Output => false,
        }
    }

    #[must_use]
    pub fn slot_max_stack_size(
        slot: FurnaceSlot,
        item: ItemId,
        item_max_stack_size: u8,
        rules: &impl SmeltingRules,
    ) -> u8 {
        if slot == FurnaceSlot::Fuel && rules.is_empty_bucket(item) {
            1
        } else {
            item_max_stack_size.max(1)
        }
    }

    pub(crate) fn consume_fuel(
        &mut self,
        station: FurnaceStation,
        rules: &impl SmeltingRules,
    ) -> Option<FurnaceFuel> {
        let mut stack = self.fuel.filter(|entry| entry.count > 0)?;
        let fuel = rules
            .cooking_fuel(stack.item)
            .filter(|entry| entry.burn_time_for_station(station) > 0)?;
        self.fuel = if stack.count <= 1 {
            rules.fuel_remainder(stack.item)
        } else {
            stack.count -= 1;
            Some(stack)
        };
        Some(fuel)
    }

    pub(crate) fn complete_smelt(
        &mut self,
        recipe: &SmeltingRecipe,
        rules: &impl SmeltingRules,
    ) -> BucketFill {
        if let Some(stack) = self.input.as_mut() {
            if stack.count <= 1 {
                self.input = None;
            } else {
                stack.count -= 1;
            }
        }
        let limit = self
            .output
            .map_or(recipe.result_max_stack_size, |stack| stack.max_stack_size)
            .max(1);
        let count = self
            .output
            .map_or(0, |stack| stack.count)
            .saturating_add(recipe.result_count)
            .min(limit);
        self.output = Some(FurnaceStack::new(recipe.result_item, count, limit));
        if recipe.input_kind == FurnaceInputKind::WetSponge
            && let Some(fuel_stack) = self.fuel
            && fuel_stack.count == 1
            && rules.is_empty_bucket(fuel_stack.item)
            && let Some(water) = rules.water_bucket()
        {
            self.fuel = Some(water);
            return BucketFill::FilledWater;
        }
        BucketFill::Unchanged
    }
}

const _: () = assert!(
    core::mem::size_of::<FurnaceStack>() == 4
        && core::mem::align_of::<FurnaceStack>() == 2
        && core::mem::size_of::<SmeltingRecipe>() == 16
        && core::mem::align_of::<SmeltingRecipe>() == 4
        && core::mem::size_of::<BucketFill>() == 1
        && core::mem::align_of::<BucketFill>() == 1
        && core::mem::size_of::<FurnaceSlots>() == 18
        && core::mem::align_of::<FurnaceSlots>() == 2,
    "FurnaceStack is 4 bytes with 2-byte alignment, SmeltingRecipe is 16 bytes with 4-byte alignment, BucketFill is 1 byte with 1-byte alignment, and FurnaceSlots is 18 bytes with 2-byte alignment"
);
