use crate::furnace_station::RecipeId;

pub const TRACKED_RECIPE_CAPACITY: usize = 16;

#[non_exhaustive]
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RecipeUsage {
    pub recipe: RecipeId,
    pub count: u32,
    pub experience_per_craft: f32,
}

impl RecipeUsage {
    #[must_use]
    pub const fn new(recipe: RecipeId, count: u32, experience_per_craft: f32) -> Self {
        Self {
            recipe,
            count,
            experience_per_craft,
        }
    }
}

const EMPTY_USAGE: RecipeUsage = RecipeUsage::new(RecipeId(0), 0, 0.0);

#[cfg_attr(feature = "bevy", derive(bevy_ecs::component::Component))]
#[non_exhaustive]
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FurnaceExperience {
    entries: [RecipeUsage; TRACKED_RECIPE_CAPACITY],
    entry_count: u8,
    overflow_experience: f32,
}

impl Default for FurnaceExperience {
    fn default() -> Self {
        Self::new()
    }
}

impl FurnaceExperience {
    #[must_use]
    pub const fn new() -> Self {
        Self {
            entries: [EMPTY_USAGE; TRACKED_RECIPE_CAPACITY],
            entry_count: 0,
            overflow_experience: 0.0,
        }
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.entry_count == 0 && self.overflow_experience <= 0.0
    }

    #[must_use]
    pub fn entries(&self) -> &[RecipeUsage] {
        self.entries
            .get(..usize::from(self.entry_count))
            .unwrap_or(&[])
    }

    #[must_use]
    pub const fn overflow_experience(&self) -> f32 {
        self.overflow_experience
    }

    pub fn record(&mut self, recipe: RecipeId, experience_per_craft: f32) {
        let clean = if experience_per_craft.is_finite() && experience_per_craft > 0.0 {
            experience_per_craft
        } else {
            0.0
        };
        let count = usize::from(self.entry_count);
        for entry in self.entries.iter_mut().take(count) {
            if entry.recipe == recipe {
                entry.count = entry.count.saturating_add(1);
                return;
            }
        }
        if let Some(slot) = self.entries.get_mut(count) {
            *slot = RecipeUsage::new(recipe, 1, clean);
            self.entry_count = self.entry_count.saturating_add(1);
        } else {
            self.overflow_experience = (self.overflow_experience + clean).min(u32::MAX as f32);
        }
    }

    #[must_use]
    pub fn extract_experience(&mut self, mut next_random_unit: impl FnMut() -> f32) -> u32 {
        let mut awarded = 0u32;
        for entry in self.entries() {
            let total = (entry.count as f32) * entry.experience_per_craft;
            awarded = awarded.saturating_add(award_experience(total, next_random_unit()));
        }
        if self.overflow_experience > 0.0 {
            awarded = awarded.saturating_add(award_experience(
                self.overflow_experience,
                next_random_unit(),
            ));
        }
        self.clear();
        awarded
    }

    pub fn clear(&mut self) {
        self.entry_count = 0;
        self.overflow_experience = 0.0;
    }
}

#[must_use]
pub fn award_experience(experience: f32, random_unit: f32) -> u32 {
    if experience.is_nan() || experience <= 0.0 {
        return 0;
    }
    if experience >= u32::MAX as f32 {
        return u32::MAX;
    }
    let whole = libm::floorf(experience);
    let fraction = experience - whole;
    let unit = if random_unit.is_finite() {
        random_unit.clamp(0.0, 1.0)
    } else {
        1.0
    };
    (whole as u32).saturating_add(u32::from(fraction > 0.0 && unit < fraction))
}

const _: () = assert!(
    core::mem::size_of::<RecipeUsage>() == 12
        && core::mem::align_of::<RecipeUsage>() == 4
        && core::mem::size_of::<FurnaceExperience>() == 200
        && core::mem::align_of::<FurnaceExperience>() == 4,
    "RecipeUsage is 12 bytes with 4-byte alignment and FurnaceExperience is 200 bytes with 4-byte alignment"
);
