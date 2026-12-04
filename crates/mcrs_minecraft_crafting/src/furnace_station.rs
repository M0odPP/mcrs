#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct RecipeId(pub u16);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FurnaceStation {
    Furnace,
    Smoker,
    BlastFurnace,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum FurnaceSlot {
    Input = 0,
    Fuel = 1,
    Output = 2,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FurnaceInputKind {
    Standard,
    WetSponge,
}

const _: () = assert!(
    core::mem::size_of::<RecipeId>() == 2
        && core::mem::align_of::<RecipeId>() == 2
        && core::mem::size_of::<FurnaceStation>() == 1
        && core::mem::align_of::<FurnaceStation>() == 1
        && core::mem::size_of::<FurnaceSlot>() == 1
        && core::mem::align_of::<FurnaceSlot>() == 1
        && core::mem::size_of::<FurnaceInputKind>() == 1
        && core::mem::align_of::<FurnaceInputKind>() == 1,
    "RecipeId is 2 bytes with 2-byte alignment and station enums are 1 byte with 1-byte alignment"
);

pub(crate) fn sanitize_speed_multiplier(raw: f32) -> f32 {
    if raw > 0.0 && raw.is_finite() {
        raw
    } else {
        1.0
    }
}

impl FurnaceStation {
    pub const BASE_COOK_TIME: u16 = 200;

    #[must_use]
    pub const fn burn_divisor(self) -> u16 {
        match self {
            Self::Furnace => 1,
            Self::Smoker | Self::BlastFurnace => 2,
        }
    }

    #[must_use]
    pub const fn cook_speed_multiplier(self) -> f32 {
        match self {
            Self::Furnace => 1.0,
            Self::Smoker | Self::BlastFurnace => 2.0,
        }
    }

    #[must_use]
    pub const fn scaled_burn_time(self, base_burn_time: u16) -> u16 {
        base_burn_time / self.burn_divisor()
    }

    #[must_use]
    pub fn scaled_cook_time(self, base_cook_time: u16, fuel_speed_multiplier: f32) -> u16 {
        let speed = sanitize_speed_multiplier(fuel_speed_multiplier) * self.cook_speed_multiplier();
        let scaled = libm::floorf(f32::from(base_cook_time) / speed);
        if scaled.is_nan() || scaled < 1.0 {
            1
        } else if scaled >= f32::from(u16::MAX) {
            u16::MAX
        } else {
            scaled as u16
        }
    }
}

impl FurnaceSlot {
    #[must_use]
    pub const fn index(self) -> usize {
        self as usize
    }
}
