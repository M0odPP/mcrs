use mcrs_minecraft_item_component::BuiltinKey;
use mcrs_minecraft_item_component::Count;
use mcrs_minecraft_item_component::Damage;
use mcrs_minecraft_item_component::ItemComponent;
use mcrs_minecraft_item_component::ItemTemplate;
use mcrs_minecraft_item_component::Kind;
use mcrs_minecraft_item_component::MaxDamage;
use mcrs_minecraft_item_component::PatchEntry;

use crate::BreakBehavior;
use crate::DamageOutcome;
use crate::Prototype;
use crate::Prototypes;

#[derive(Clone, Debug, Hash)]
pub struct ItemStack {
    template: ItemTemplate,
}

impl ItemStack {
    #[must_use]
    pub fn new(kind: Kind, count: Count) -> Self {
        Self {
            template: ItemTemplate::new(kind, count),
        }
    }

    #[must_use]
    pub fn normalize(mut template: ItemTemplate, prototypes: &(impl Prototypes + ?Sized)) -> Self {
        let prototype = prototypes.prototype(template.kind);
        template.retain(|entry| has_effect(entry, prototype));
        Self { template }
    }

    #[must_use]
    pub fn kind(&self) -> Kind {
        self.template.kind
    }

    #[must_use]
    pub fn count(&self) -> Count {
        self.template.count
    }

    pub fn set_count(&mut self, count: Count) {
        self.template.count = count;
    }

    #[must_use]
    pub fn patch(&self) -> &[PatchEntry] {
        self.template.patch()
    }

    #[must_use]
    pub fn as_template(&self) -> &ItemTemplate {
        &self.template
    }

    #[must_use]
    pub fn into_template(self) -> ItemTemplate {
        self.template
    }

    #[must_use]
    pub fn set<T: ItemComponent>(
        mut self,
        value: T,
        prototypes: &(impl Prototypes + ?Sized),
    ) -> Self {
        let prototype = prototypes.prototype(self.kind());
        if prototype.and_then(Prototype::get::<T>) == Some(&value) {
            self.template.retain(|entry| !T::is_entry_of(entry));
        } else {
            self.template = self.template.set(value);
        }
        self
    }

    #[must_use]
    pub fn unset<T: ItemComponent>(mut self, prototypes: &(impl Prototypes + ?Sized)) -> Self {
        let prototype = prototypes.prototype(self.kind());
        if prototype.and_then(Prototype::get::<T>).is_some() {
            self.template = self.template.unset::<T>();
        } else {
            self.template.retain(|entry| !T::is_entry_of(entry));
        }
        self
    }

    #[must_use]
    pub fn effective<'a, T: ItemComponent>(
        &'a self,
        prototypes: &'a (impl Prototypes + ?Sized),
    ) -> Option<&'a T> {
        match self
            .template
            .patch()
            .iter()
            .find(|entry| T::is_entry_of(entry))
        {
            Some(PatchEntry::Value(value)) => T::from_builtin(value),
            Some(
                PatchEntry::Removal(_)
                | PatchEntry::Undecoded(_)
                | PatchEntry::UndecodedRemoval(_)
                | PatchEntry::UndecodedWire(_)
                | PatchEntry::Custom(_),
            ) => None,
            None => prototypes.prototype(self.kind())?.get(),
        }
    }

    #[must_use]
    pub fn has_effective(&self, prototypes: &(impl Prototypes + ?Sized), key: BuiltinKey) -> bool {
        if let Some(entry) = self
            .template
            .patch()
            .iter()
            .find(|entry| entry.builtin_key() == Some(key))
        {
            return !matches!(
                entry,
                PatchEntry::Removal(_) | PatchEntry::UndecodedRemoval(_)
            );
        }
        prototypes
            .prototype(self.kind())
            .is_some_and(|prototype| prototype.component(key).is_some())
    }

    #[must_use]
    pub fn is_damageable(&self, prototypes: &(impl Prototypes + ?Sized)) -> bool {
        self.has_effective(prototypes, BuiltinKey::MaxDamage)
            && self.has_effective(prototypes, BuiltinKey::Damage)
            && !self.has_effective(prototypes, BuiltinKey::Unbreakable)
    }

    #[must_use]
    pub fn max_damage(&self, prototypes: &(impl Prototypes + ?Sized)) -> i32 {
        self.effective::<MaxDamage>(prototypes)
            .map_or(0, |max| max.0)
    }

    #[must_use]
    pub fn damage_value(&self, prototypes: &(impl Prototypes + ?Sized)) -> i32 {
        let damage = self
            .effective::<Damage>(prototypes)
            .map_or(0, |damage| damage.0);
        damage.min(self.max_damage(prototypes)).max(0)
    }

    pub fn set_damage(&mut self, damage: i32, prototypes: &(impl Prototypes + ?Sized)) {
        let clamped = damage.min(self.max_damage(prototypes)).max(0);
        let value = Damage(clamped);
        let prototype = prototypes.prototype(self.kind());
        if prototype.and_then(Prototype::get::<Damage>) == Some(&value) {
            self.template.retain(|entry| !Damage::is_entry_of(entry));
        } else {
            self.template.put_entry(value.into_entry());
        }
    }

    #[must_use]
    pub fn is_damaged(&self, prototypes: &(impl Prototypes + ?Sized)) -> bool {
        self.is_damageable(prototypes) && self.damage_value(prototypes) > 0
    }

    #[must_use]
    pub fn is_broken(&self, prototypes: &(impl Prototypes + ?Sized)) -> bool {
        self.is_damageable(prototypes)
            && self.damage_value(prototypes) >= self.max_damage(prototypes)
    }

    #[must_use]
    pub fn next_damage_will_break(&self, prototypes: &(impl Prototypes + ?Sized)) -> bool {
        self.is_damageable(prototypes)
            && self.damage_value(prototypes) >= self.max_damage(prototypes).saturating_sub(1)
    }

    #[must_use]
    pub fn apply_damage(
        mut self,
        amount: i32,
        behavior: BreakBehavior,
        prototypes: &(impl Prototypes + ?Sized),
    ) -> (Option<Self>, DamageOutcome) {
        if !self.is_damageable(prototypes) || amount == 0 {
            return (Some(self), DamageOutcome::Unchanged);
        }
        let current = self.damage_value(prototypes);
        let max = self.max_damage(prototypes);
        let sum = current.saturating_add(amount);
        match behavior {
            BreakBehavior::ClampBelowMax => {
                let ceiling = max.saturating_sub(1).max(0);
                let target = sum.clamp(0, ceiling);
                self.set_damage(target, prototypes);
                let next = self.damage_value(prototypes);
                let outcome = if next == current {
                    DamageOutcome::Unchanged
                } else {
                    DamageOutcome::Damaged(next)
                };
                (Some(self), outcome)
            }
            BreakBehavior::BreakAtMax => {
                self.set_damage(sum, prototypes);
                if self.is_broken(prototypes) {
                    let kind = self.kind();
                    let remaining = self.count().get().saturating_sub(1);
                    let next_stack = Count::new(remaining).map(|count| {
                        self.set_count(count);
                        self
                    });
                    (next_stack, DamageOutcome::Broken(kind))
                } else {
                    let next = self.damage_value(prototypes);
                    let outcome = if next == current {
                        DamageOutcome::Unchanged
                    } else {
                        DamageOutcome::Damaged(next)
                    };
                    (Some(self), outcome)
                }
            }
        }
    }

    #[must_use]
    pub fn same_item(&self, other: &Self) -> bool {
        self.kind() == other.kind()
    }

    #[must_use]
    pub fn same_components(&self, other: &Self) -> bool {
        self.same_item(other) && self.patch() == other.patch()
    }

    #[must_use]
    pub fn exact(&self, other: &Self) -> bool {
        self.same_components(other) && self.count() == other.count()
    }

    #[must_use]
    pub fn exact_option(left: Option<&Self>, right: Option<&Self>) -> bool {
        match (left, right) {
            (Some(left), Some(right)) => left.exact(right),
            (None, None) => true,
            (Some(_), None) | (None, Some(_)) => false,
        }
    }
}

fn has_effect(entry: &PatchEntry, prototype: Option<&Prototype>) -> bool {
    match entry {
        PatchEntry::Value(value) => {
            prototype.and_then(|prototype| prototype.component(value.key())) != Some(value)
        }
        PatchEntry::Removal(key) => {
            prototype.is_some_and(|prototype| prototype.component(*key).is_some())
        }
        PatchEntry::Custom(_)
        | PatchEntry::Undecoded(_)
        | PatchEntry::UndecodedRemoval(_)
        | PatchEntry::UndecodedWire(_) => true,
    }
}
