use alloc::boxed::Box;

#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub enum LevelValue {
    Constant(f32),
    Linear {
        base: f32,
        step: f32,
    },
    LevelsSquared {
        added: f32,
    },
    Clamped {
        inner: Box<Self>,
        minimum: f32,
        maximum: f32,
    },
    Fraction {
        numerator: Box<Self>,
        denominator: Box<Self>,
    },
    Exponent {
        base: Box<Self>,
        power: Box<Self>,
    },
    Lookup {
        values: Box<[f32]>,
        fallback: Box<Self>,
    },
}

impl LevelValue {
    #[must_use]
    pub fn calculate(&self, level: i32) -> f32 {
        match self {
            Self::Constant(value) => *value,
            Self::Linear { base, step } => base + step * (level.wrapping_sub(1) as f32),
            Self::LevelsSquared { added } => (level.wrapping_mul(level) as f32) + added,
            Self::Clamped {
                inner,
                minimum,
                maximum,
            } => clamp_finite(inner.calculate(level), *minimum, *maximum),
            Self::Fraction {
                numerator,
                denominator,
            } => {
                let divisor = denominator.calculate(level);
                if divisor == 0.0 {
                    0.0
                } else {
                    numerator.calculate(level) / divisor
                }
            }
            Self::Exponent { base, power } => {
                power_f32(base.calculate(level), power.calculate(level))
            }
            Self::Lookup { values, fallback } => usize::try_from(level)
                .ok()
                .and_then(|count| count.checked_sub(1))
                .and_then(|index| values.get(index).copied())
                .unwrap_or_else(|| fallback.calculate(level)),
        }
    }
}

pub trait ValueRandom {
    fn next_f32(&mut self) -> f32;
}

#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub enum ValueEffect {
    Add {
        value: LevelValue,
    },
    Multiply {
        factor: LevelValue,
    },
    Set {
        value: LevelValue,
    },
    Exponential {
        base: LevelValue,
        exponent: LevelValue,
    },
    RemoveBinomial {
        chance: LevelValue,
    },
    AllOf {
        effects: Box<[Self]>,
    },
}

impl ValueEffect {
    #[must_use]
    pub fn apply(&self, value: f32, level: i32, random: &mut impl ValueRandom) -> f32 {
        match self {
            Self::Add { value: amount } => value + amount.calculate(level),
            Self::Multiply { factor } => value * factor.calculate(level),
            Self::Set { value: replacement } => replacement.calculate(level),
            Self::Exponential { base, exponent } => {
                let scale = power_f64(base.calculate(level), exponent.calculate(level));
                (f64::from(value) * scale) as f32
            }
            Self::RemoveBinomial { chance } => {
                remove_binomial(value, chance.calculate(level), random)
            }
            Self::AllOf { effects } => effects
                .iter()
                .fold(value, |total, item| item.apply(total, level, random)),
        }
    }
}

#[must_use]
pub fn remove_binomial(value: f32, chance: f32, random: &mut impl ValueRandom) -> f32 {
    if !value.is_finite() || value <= 0.0 || chance.is_nan() || chance <= 0.0 {
        return value;
    }
    if value > 65536.0 {
        return value - libm::floorf(value * chance.clamp(0.0, 1.0));
    }
    let mut removed = 0_u32;
    let mut trial = 0_u32;
    while (trial as f32) < value {
        if random.next_f32() < chance {
            removed = removed.saturating_add(1);
        }
        trial = trial.saturating_add(1);
    }
    value - (removed as f32)
}

fn clamp_finite(value: f32, minimum: f32, maximum: f32) -> f32 {
    if value.is_nan() || minimum.is_nan() || maximum.is_nan() {
        return f32::NAN;
    }
    value.max(minimum).min(maximum)
}

fn power_f64(base: f32, exponent: f32) -> f64 {
    if exponent.is_nan() || (base.abs() == 1.0 && exponent.is_infinite()) {
        return f64::NAN;
    }
    libm::pow(f64::from(base), f64::from(exponent))
}

fn power_f32(base: f32, exponent: f32) -> f32 {
    power_f64(base, exponent) as f32
}
