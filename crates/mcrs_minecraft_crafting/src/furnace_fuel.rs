use crate::furnace_station::{self, FurnaceStation};

#[non_exhaustive]
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FurnaceFuel {
    pub burn_time: u16,
    pub speed_multiplier: f32,
}

const _: () = assert!(
    core::mem::size_of::<FurnaceFuel>() == 8 && core::mem::align_of::<FurnaceFuel>() == 4,
    "FurnaceFuel is 8 bytes with 4-byte alignment"
);

impl FurnaceFuel {
    pub const DEFAULT_SPEED_MULTIPLIER: f32 = 1.0;

    #[must_use]
    pub const fn new(burn_time: u16, speed_multiplier: f32) -> Self {
        Self {
            burn_time,
            speed_multiplier,
        }
    }

    #[must_use]
    pub const fn standard(burn_time: u16) -> Self {
        Self::new(burn_time, Self::DEFAULT_SPEED_MULTIPLIER)
    }

    #[must_use]
    pub const fn burn_time_for_station(self, station: FurnaceStation) -> u16 {
        station.scaled_burn_time(self.burn_time)
    }

    #[must_use]
    pub fn clean_speed_multiplier(self) -> f32 {
        furnace_station::sanitize_speed_multiplier(self.speed_multiplier)
    }
}
