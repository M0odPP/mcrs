use crate::furnace_experience::FurnaceExperience;
use crate::furnace_fuel::FurnaceFuel;
use crate::furnace_slots::{BucketFill, FurnaceSlots, SmeltingRecipe, SmeltingRules};
use crate::furnace_station::{FurnaceStation, RecipeId};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum LitTransition {
    #[default]
    Unchanged,
    Lit,
    Extinguished,
}

#[non_exhaustive]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct FurnaceTickOutcome {
    pub lit_transition: LitTransition,
    pub fuel_consumed: bool,
    pub completed_recipe: Option<RecipeId>,
    pub bucket_fill: BucketFill,
}

#[cfg_attr(feature = "bevy", derive(bevy_ecs::component::Component))]
#[non_exhaustive]
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FurnaceState {
    pub burn_time_left: u16,
    pub burn_duration: u16,
    pub cook_progress: u16,
    pub cook_total: u16,
    pub fuel_speed_multiplier: f32,
}

impl Default for FurnaceState {
    fn default() -> Self {
        Self::new()
    }
}

impl FurnaceState {
    #[must_use]
    pub const fn new() -> Self {
        Self {
            burn_time_left: 0,
            burn_duration: 0,
            cook_progress: 0,
            cook_total: 0,
            fuel_speed_multiplier: FurnaceFuel::DEFAULT_SPEED_MULTIPLIER,
        }
    }

    #[must_use]
    pub const fn is_lit(&self) -> bool {
        self.burn_time_left > 0
    }

    #[must_use]
    pub fn container_properties(&self) -> [i16; 4] {
        [
            self.burn_time_left,
            self.burn_duration,
            self.cook_progress,
            self.cook_total,
        ]
        .map(|value| i16::try_from(value).unwrap_or(i16::MAX))
    }

    pub fn on_input_changed(&mut self, station: FurnaceStation, recipe: Option<SmeltingRecipe>) {
        self.cook_progress = 0;
        self.cook_total = recipe.map_or(0, |candidate| {
            station.scaled_cook_time(candidate.base_cook_time, self.fuel_speed_multiplier)
        });
    }

    #[must_use]
    pub fn tick(
        &mut self,
        station: FurnaceStation,
        slots: &mut FurnaceSlots,
        recipe: Option<SmeltingRecipe>,
        experience: &mut FurnaceExperience,
        rules: &impl SmeltingRules,
    ) -> FurnaceTickOutcome {
        let was_lit = self.is_lit();
        let mut outcome = FurnaceTickOutcome::default();
        self.burn_time_left = self.burn_time_left.saturating_sub(1);
        if self.burn_time_left == 0 {
            self.fuel_speed_multiplier = FurnaceFuel::DEFAULT_SPEED_MULTIPLIER;
        }
        let active_recipe = recipe.filter(|candidate| slots.can_smelt(candidate));
        if self.burn_time_left == 0
            && active_recipe.is_some()
            && let Some(fuel) = slots.consume_fuel(station, rules)
        {
            let burn = fuel.burn_time_for_station(station);
            (self.burn_time_left, self.burn_duration) = (burn, burn);
            self.fuel_speed_multiplier = fuel.clean_speed_multiplier();
            outcome.fuel_consumed = true;
        }
        self.cook_total = recipe.filter(|_| slots.has_input()).map_or(0, |candidate| {
            station.scaled_cook_time(candidate.base_cook_time, self.fuel_speed_multiplier)
        });
        match active_recipe {
            Some(active) if self.burn_time_left > 0 => {
                self.cook_progress = self.cook_progress.saturating_add(1);
                if self.cook_progress >= self.cook_total {
                    self.cook_progress = 0;
                    outcome.bucket_fill = slots.complete_smelt(&active, rules);
                    outcome.completed_recipe = Some(active.recipe);
                    experience.record(active.recipe, active.experience);
                }
            }
            Some(_) => {
                self.cook_progress = self.cook_progress.saturating_sub(2).min(self.cook_total);
            }
            None => self.cook_progress = 0,
        }
        outcome.lit_transition = match (was_lit, self.is_lit()) {
            (false, true) => LitTransition::Lit,
            (true, false) => LitTransition::Extinguished,
            _ => LitTransition::Unchanged,
        };
        outcome
    }
}

const _: () = assert!(
    core::mem::size_of::<LitTransition>() == 1
        && core::mem::align_of::<LitTransition>() == 1
        && core::mem::size_of::<FurnaceTickOutcome>() == 8
        && core::mem::align_of::<FurnaceTickOutcome>() == 2
        && core::mem::size_of::<FurnaceState>() == 12
        && core::mem::align_of::<FurnaceState>() == 4,
    "LitTransition is 1 byte with 1-byte alignment, FurnaceTickOutcome is 8 bytes with 2-byte alignment, and FurnaceState is 12 bytes with 4-byte alignment"
);
