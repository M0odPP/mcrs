use core::mem;
use core::ops::RangeInclusive;

use mcrs_minecraft_item_component::AttackAnimation;
use mcrs_minecraft_item_component::AttackRange;
use mcrs_minecraft_item_component::AttributeModifier;
use mcrs_minecraft_item_component::AttributeModifiers;
use mcrs_minecraft_item_component::BannerLayer;
use mcrs_minecraft_item_component::BannerPatterns;
use mcrs_minecraft_item_component::Bees;
use mcrs_minecraft_item_component::BlockSet;
use mcrs_minecraft_item_component::BlocksAttacks;
use mcrs_minecraft_item_component::Builtin;
use mcrs_minecraft_item_component::BuiltinKey;
use mcrs_minecraft_item_component::BundleContents;
use mcrs_minecraft_item_component::ChargedProjectiles;
use mcrs_minecraft_item_component::ComponentType;
use mcrs_minecraft_item_component::Consumable;
use mcrs_minecraft_item_component::ConsumeEffect;
use mcrs_minecraft_item_component::Container;
use mcrs_minecraft_item_component::ContainerLoot;
use mcrs_minecraft_item_component::CustomData;
use mcrs_minecraft_item_component::CustomModelData;
use mcrs_minecraft_item_component::CustomName;
use mcrs_minecraft_item_component::Damage;
use mcrs_minecraft_item_component::DamageReduction;
use mcrs_minecraft_item_component::DamageTypeId;
use mcrs_minecraft_item_component::DamageTypeSet;
use mcrs_minecraft_item_component::DeathProtection;
use mcrs_minecraft_item_component::DyedColor;
use mcrs_minecraft_item_component::EffectDetails;
use mcrs_minecraft_item_component::EffectInstance;
use mcrs_minecraft_item_component::Enchantable;
use mcrs_minecraft_item_component::EnchantmentGlintOverride;
use mcrs_minecraft_item_component::Enchantments;
use mcrs_minecraft_item_component::EntityData;
use mcrs_minecraft_item_component::EntityTypeSet;
use mcrs_minecraft_item_component::Equippable;
use mcrs_minecraft_item_component::FireworkExplosion;
use mcrs_minecraft_item_component::Fireworks;
use mcrs_minecraft_item_component::Food;
use mcrs_minecraft_item_component::Identifier;
use mcrs_minecraft_item_component::InlineInstrument;
use mcrs_minecraft_item_component::Instrument;
use mcrs_minecraft_item_component::InstrumentId;
use mcrs_minecraft_item_component::InteractAnimation;
use mcrs_minecraft_item_component::ItemDamage;
use mcrs_minecraft_item_component::ItemName;
use mcrs_minecraft_item_component::ItemTemplate;
use mcrs_minecraft_item_component::LodestoneTracker;
use mcrs_minecraft_item_component::Lore;
use mcrs_minecraft_item_component::MapDecorations;
use mcrs_minecraft_item_component::MapId;
use mcrs_minecraft_item_component::MaxDamage;
use mcrs_minecraft_item_component::MaxStackSize;
use mcrs_minecraft_item_component::MinimumAttackCharge;
use mcrs_minecraft_item_component::MobEffectId;
use mcrs_minecraft_item_component::MobEffectSet;
use mcrs_minecraft_item_component::ModifierDisplay;
use mcrs_minecraft_item_component::OminousBottleAmplifier;
use mcrs_minecraft_item_component::PaintingVariant;
use mcrs_minecraft_item_component::PaintingVariantId;
use mcrs_minecraft_item_component::PatchEntry;
use mcrs_minecraft_item_component::PiercingWeapon;
use mcrs_minecraft_item_component::PotionContents;
use mcrs_minecraft_item_component::RegistryValue;
use mcrs_minecraft_item_component::RepairCost;
use mcrs_minecraft_item_component::SlotGroup;
use mcrs_minecraft_item_component::SoundEventRef;
use mcrs_minecraft_item_component::StewEffect;
use mcrs_minecraft_item_component::StoredEnchantments;
use mcrs_minecraft_item_component::SuspiciousStewEffects;
use mcrs_minecraft_item_component::SwingAnimation;
use mcrs_minecraft_item_component::Tool;
use mcrs_minecraft_item_component::ToolRule;
use mcrs_minecraft_item_component::TooltipDisplay;
use mcrs_minecraft_item_component::Trim;
use mcrs_minecraft_item_component::Unbreakable;
use mcrs_minecraft_item_component::UseAnimation;
use mcrs_minecraft_item_component::UseCooldown;
use mcrs_minecraft_item_component::UseEffects;
use mcrs_minecraft_item_component::UseRemainder;
use mcrs_minecraft_item_component::Weapon;
use mcrs_minecraft_item_component::data_component_type_keys::DataComponentType;
use mcrs_minecraft_resource::ResourceLocation;
use mcrs_minecraft_text::Text;

use crate::HashError;
use crate::NameLookup;
use crate::NameTable;
use crate::SavedError;
use crate::WireError;
use crate::check_saved_form::NOT_NEGATIVE;
use crate::check_saved_form::OMINOUS_AMPLIFIER;
use crate::check_saved_form::POSITIVE;
use crate::check_saved_form::STACK_SIZE;
use crate::nbt_depth::DIRECT_TEMPLATE_LEVELS;
use crate::nbt_depth::LIST_TEMPLATE_LEVELS;
use crate::nbt_depth::SLOT_TEMPLATE_LEVELS;
use crate::nbt_depth::STACK_LEVEL;
use crate::saved::decode;
use crate::saved::is_air;
use crate::saved_sink::Field;
use crate::saved_sink::KeyedEntry;
use crate::saved_sink::Leaf;
use crate::saved_sink::MapKey;
use crate::saved_sink::NamedEntry;
use crate::saved_sink::SavedSink;
use crate::saved_sink::WireOnly;
use mcrs_minecraft_nbt::MAX_DEPTH;

pub(crate) const DISPLAY_DEFAULT: &str = "default";
pub(crate) const DISPLAY_HIDDEN: &str = "hidden";
pub(crate) const DISPLAY_OVERRIDE: &str = "override";

const DEFAULT_MINING_SPEED: f32 = 1.0;
const DEFAULT_DAMAGE_PER_BLOCK: i32 = 1;

#[derive(Clone, Copy, Debug)]
pub(crate) enum Fault {
    BadValue(BuiltinKey),
    OutOfRange(BuiltinKey),
    UnnamedId {
        component: BuiltinKey,
        table: NameTable,
    },
    TooDeep,
    WireValueOnly {
        component: BuiltinKey,
        component_type: ComponentType,
    },
}

impl Fault {
    pub(crate) fn into_saved(self) -> SavedError {
        match self {
            Self::BadValue(component) => SavedError::BadValue(component),
            Self::OutOfRange(component) => SavedError::OutOfRange(component),
            Self::UnnamedId { table, .. } => SavedError::UnnamedId(table),
            Self::TooDeep => SavedError::TooDeep,
            Self::WireValueOnly { component_type, .. } => SavedError::WireValueOnly(component_type),
        }
    }

    pub(crate) fn into_hash(self) -> HashError {
        match self {
            Self::BadValue(component) => HashError::BadValue(component),
            Self::OutOfRange(component) => HashError::OutOfRange(component),
            Self::UnnamedId { component, table } => HashError::UnknownEntry { component, table },
            Self::TooDeep => HashError::TooDeep,
            Self::WireValueOnly { component_type, .. } => {
                HashError::UndecodedComponent(component_type)
            }
        }
    }

    pub(crate) fn into_wire(self) -> WireError {
        match self {
            Self::BadValue(component) => WireError::BadValue(component),
            Self::OutOfRange(component) => WireError::OutOfRange(component),
            Self::UnnamedId { component, table } => WireError::UnknownEntry { component, table },
            Self::TooDeep => WireError::TooDeep,
            Self::WireValueOnly { component, .. } => WireError::BadValue(component),
        }
    }
}

pub(crate) fn saved_form<S: SavedSink, L: NameLookup>(
    value: &Builtin,
    names: &L,
    sink: &mut S,
) -> Result<S::Node, Fault> {
    saved_form_at(value, names, sink, STACK_LEVEL)
}

fn saved_form_at<S: SavedSink, L: NameLookup>(
    value: &Builtin,
    names: &L,
    sink: &mut S,
    depth: u32,
) -> Result<S::Node, Fault> {
    let walk = Walk {
        component: value.key(),
        names,
        depth,
    };
    match value {
        Builtin::ChargedProjectiles(ChargedProjectiles(projectiles)) => {
            if projectiles.len() > ChargedProjectiles::MAX_PROJECTILES {
                return Err(Fault::OutOfRange(walk.component));
            }
            sink.list(projectiles.iter(), |sink, stack| {
                walk.template(sink, stack, LIST_TEMPLATE_LEVELS)
            })
        }
        Builtin::BundleContents(BundleContents(stacks)) => sink
            .list(stacks.iter(), |sink, stack| {
                walk.template(sink, stack, LIST_TEMPLATE_LEVELS)
            }),
        Builtin::UseRemainder(UseRemainder(stack)) => {
            walk.template(sink, stack, DIRECT_TEMPLATE_LEVELS)
        }
        Builtin::Container(container) => walk.container(sink, container),
        _ => flat_saved_form(&walk, value, sink),
    }
}

#[inline(never)]
fn flat_saved_form<S: SavedSink, L: NameLookup>(
    walk: &Walk<'_, L>,
    value: &Builtin,
    sink: &mut S,
) -> Result<S::Node, Fault> {
    match value {
        Builtin::MaxStackSize(MaxStackSize(size)) => walk.int(sink, *size, STACK_SIZE),
        Builtin::MaxDamage(MaxDamage(damage)) => walk.int(sink, *damage, POSITIVE),
        Builtin::Damage(Damage(damage)) => walk.int(sink, *damage, NOT_NEGATIVE),
        Builtin::RepairCost(RepairCost(cost)) => walk.int(sink, *cost, NOT_NEGATIVE),
        Builtin::MapId(MapId(id)) => Ok(sink.leaf(Leaf::Int(*id))),
        Builtin::MapDecorations(decorations) => walk.map_decorations(sink, decorations),
        Builtin::Profile(profile) => sink.profile(profile).ok_or(Fault::BadValue(walk.component)),
        Builtin::Unbreakable(Unbreakable) => Ok(sink.fields([])),
        Builtin::ItemModel(model) => Ok(sink.leaf(Leaf::Name(model.get()))),
        Builtin::Rarity(rarity) => Ok(sink.leaf(Leaf::String(rarity.name()))),
        Builtin::Enchantments(enchantments)
        | Builtin::StoredEnchantments(StoredEnchantments(enchantments)) => {
            walk.enchantments(sink, enchantments)
        }
        Builtin::PaintingVariant(PaintingVariant(PaintingVariantId(id))) => {
            walk.entry(sink, NameTable::PaintingVariant, *id)
        }
        Builtin::AttributeModifiers(modifiers) => walk.attribute_modifiers(sink, modifiers),
        Builtin::TooltipDisplay(display) => walk.tooltip_display(sink, display),
        Builtin::Food(food) => walk.food(sink, food),
        Builtin::Consumable(consumable) => walk.consumable(sink, consumable),
        Builtin::Tool(tool) => walk.tool(sink, tool),
        Builtin::Equippable(equippable) => walk.equippable(sink, equippable),
        Builtin::AttackRange(range) => Ok(walk.attack_range(sink, range)),
        Builtin::PiercingWeapon(weapon) => walk.piercing_weapon(sink, weapon),
        Builtin::AttackAnimation(AttackAnimation(swing))
        | Builtin::InteractAnimation(InteractAnimation(swing)) => walk.swing_animation(sink, swing),
        Builtin::Weapon(weapon) => walk.weapon(sink, weapon),
        Builtin::MinimumAttackCharge(MinimumAttackCharge(charge)) => walk.charge(sink, *charge),
        Builtin::DeathProtection(protection) => walk.death_protection(sink, protection),
        Builtin::UseEffects(effects) => walk.use_effects(sink, effects),
        Builtin::UseCooldown(cooldown) => walk.use_cooldown(sink, cooldown),
        Builtin::BlocksAttacks(blocks) => walk.blocks_attacks(sink, blocks),
        Builtin::CustomName(CustomName(text)) | Builtin::ItemName(ItemName(text)) => {
            walk.text(sink, text)
        }
        Builtin::Lore(lore) => walk.lore(sink, lore),
        Builtin::DyedColor(DyedColor(color)) => Ok(sink.leaf(Leaf::Int(color.0))),
        Builtin::CustomModelData(data) => walk.custom_model_data(sink, data),
        Builtin::EnchantmentGlintOverride(EnchantmentGlintOverride(value)) => {
            Ok(sink.leaf(Leaf::Boolean(*value)))
        }
        Builtin::BlockState(state) => sink.keyed_map(state.properties(), |sink, property| {
            Ok(KeyedEntry {
                key: MapKey::String(&property.name),
                value: sink.leaf(Leaf::String(&property.value)),
            })
        }),
        Builtin::LodestoneTracker(tracker) => Ok(walk.lodestone_tracker(sink, tracker)),
        Builtin::Trim(trim) => walk.trim(sink, trim),
        Builtin::PotionContents(contents) => walk.potion_contents(sink, contents),
        Builtin::CustomData(CustomData(compound)) => sink
            .compound(compound)
            .ok_or(Fault::BadValue(walk.component)),
        Builtin::SuspiciousStewEffects(SuspiciousStewEffects(effects)) => {
            sink.list(effects.iter(), |sink, effect| {
                let id = walk.entry(sink, NameTable::MobEffect, effect.effect.0)?;
                let duration = (effect.duration != StewEffect::DEFAULT_DURATION)
                    .then(|| sink.leaf(Leaf::Int(effect.duration)));
                Ok(sink.fields([Field::optional("duration", duration), Field::new("id", id)]))
            })
        }
        Builtin::OminousBottleAmplifier(OminousBottleAmplifier(amplifier)) => {
            walk.int(sink, *amplifier, OMINOUS_AMPLIFIER)
        }
        Builtin::Instrument(Instrument(instrument)) => walk.instrument(sink, instrument),
        Builtin::ChargedProjectiles(_)
        | Builtin::BundleContents(_)
        | Builtin::Container(_)
        | Builtin::UseRemainder(_) => saved_form_at(value, walk.names, sink, walk.depth),
        Builtin::FireworkExplosion(explosion) => walk.firework_explosion(sink, explosion),
        Builtin::Fireworks(fireworks) => walk.fireworks(sink, fireworks),
        Builtin::BannerPatterns(BannerPatterns(layers)) => {
            sink.list(layers.iter(), |sink, layer| walk.banner_layer(sink, layer))
        }
        Builtin::Bees(Bees(occupants)) => sink.list(occupants.iter(), |sink, occupant| {
            let entity_data = walk.entity_data(sink, &occupant.entity_data)?;
            Ok(sink.fields([
                Field::new("entity_data", entity_data),
                Field::new(
                    "ticks_in_hive",
                    sink.leaf(Leaf::Int(occupant.ticks_in_hive)),
                ),
                Field::new(
                    "min_ticks_in_hive",
                    sink.leaf(Leaf::Int(occupant.min_ticks_in_hive)),
                ),
            ]))
        }),
        Builtin::ContainerLoot(loot) => Ok(walk.container_loot(sink, loot)),
        Builtin::Enchantable(Enchantable(value)) => {
            Ok(sink.fields([Field::new("value", walk.int(sink, *value, POSITIVE)?)]))
        }
        Builtin::AdditionalTradeCost(_) => Err(Fault::WireValueOnly {
            component: walk.component,
            component_type: ComponentType(DataComponentType::AdditionalTradeCost.id().number()),
        }),
    }
}

pub(crate) fn is_use_duration(value: f32) -> bool {
    value.total_cmp(&0.0).is_ge() && value <= f32::MAX
}

pub(crate) fn is_instrument_range(value: f32) -> bool {
    value.total_cmp(&0.0).is_gt() && value <= f32::MAX
}

pub(crate) fn is_unit_float(value: f32) -> bool {
    value.total_cmp(&0.0).is_ge() && value.total_cmp(&1.0).is_le()
}

enum HolderSetReference<'entries, E> {
    Tag(u16),
    Entries(&'entries [E]),
}

const _: () = {
    assert!(
        mem::size_of::<HolderSetReference<'static, u16>>() == 2 * mem::size_of::<usize>(),
        "HolderSetReference niches the tag variant inside the slice pointer"
    );
    assert!(
        mem::align_of::<HolderSetReference<'static, u16>>() == mem::align_of::<usize>(),
        "HolderSetReference alignment matches pointer width"
    );
};

#[derive(Clone, Copy)]
pub(crate) struct EffectFields<'hidden> {
    pub(crate) amplifier: u8,
    pub(crate) duration: i32,
    pub(crate) ambient: bool,
    pub(crate) show_particles: bool,
    pub(crate) show_icon: bool,
    pub(crate) hidden_effect: Option<&'hidden EffectDetails>,
}

const _: () = {
    assert!(
        mem::size_of::<EffectFields<'static>>() == 8 + mem::size_of::<usize>(),
        "EffectFields borrows optional child without allocation"
    );
    assert!(
        mem::align_of::<EffectFields<'static>>() == mem::align_of::<EffectDetails>(),
        "EffectFields matches EffectDetails alignment"
    );
};

impl<'hidden> EffectFields<'hidden> {
    #[must_use]
    pub(crate) fn from_instance(effect: &'hidden EffectInstance) -> Self {
        Self {
            amplifier: effect.amplifier,
            duration: effect.duration,
            ambient: effect.ambient,
            show_particles: effect.show_particles,
            show_icon: effect.show_icon,
            hidden_effect: effect.hidden_effect.as_deref(),
        }
    }

    #[must_use]
    pub(crate) fn from_details(details: &'hidden EffectDetails) -> Self {
        Self {
            amplifier: details.amplifier,
            duration: details.duration,
            ambient: details.ambient,
            show_particles: details.show_particles,
            show_icon: details.show_icon,
            hidden_effect: details.hidden_effect.as_deref(),
        }
    }
}

#[derive(Clone, Copy)]
enum HiddenEffects {
    Include,
    Strip,
}

fn listed<S: SavedSink, T>(
    sink: &mut S,
    items: &[T],
    element: impl FnMut(&mut S, &T) -> Result<S::Node, Fault>,
) -> Result<Option<S::Node>, Fault> {
    if items.is_empty() {
        return Ok(None);
    }
    sink.list(items.iter(), element).map(Some)
}

struct Walk<'names, L> {
    component: BuiltinKey,
    names: &'names L,
    depth: u32,
}

impl<L: NameLookup> Walk<'_, L> {
    fn int<S: SavedSink>(
        &self,
        sink: &S,
        value: i32,
        range: RangeInclusive<i32>,
    ) -> Result<S::Node, Fault> {
        if range.contains(&value) {
            Ok(sink.leaf(Leaf::Int(value)))
        } else {
            Err(Fault::OutOfRange(self.component))
        }
    }

    fn name(&self, table: NameTable, id: u16) -> Result<ResourceLocation<'_>, Fault> {
        self.names.name(table, id).ok_or(Fault::UnnamedId {
            component: self.component,
            table,
        })
    }

    fn entry<S: SavedSink>(&self, sink: &S, table: NameTable, id: u16) -> Result<S::Node, Fault> {
        Ok(sink.leaf(Leaf::Name(self.name(table, id)?)))
    }

    fn text<S: SavedSink>(&self, sink: &mut S, text: &Text) -> Result<S::Node, Fault> {
        sink.text(text).ok_or(Fault::BadValue(self.component))
    }

    fn lore<S: SavedSink>(&self, sink: &mut S, lore: &Lore) -> Result<S::Node, Fault> {
        if lore.lines.len() > Lore::MAX_LINES {
            return Err(Fault::OutOfRange(self.component));
        }
        sink.list(lore.lines.iter(), |sink, line| self.text(sink, line))
    }

    fn enchantments<S: SavedSink>(
        &self,
        sink: &mut S,
        enchantments: &Enchantments,
    ) -> Result<S::Node, Fault> {
        sink.named_map(enchantments.entries().iter().map(|entry| {
            Ok(NamedEntry {
                name: self.name(NameTable::Enchantment, entry.enchantment.0)?,
                value: Leaf::Int(i32::from(entry.level.get())),
            })
        }))
    }

    fn attribute_modifiers<S: SavedSink>(
        &self,
        sink: &mut S,
        modifiers: &AttributeModifiers,
    ) -> Result<S::Node, Fault> {
        sink.list(modifiers.modifiers.iter(), |sink, modifier| {
            self.attribute_modifier(sink, modifier)
        })
    }

    fn attribute_modifier<S: SavedSink>(
        &self,
        sink: &mut S,
        modifier: &AttributeModifier,
    ) -> Result<S::Node, Fault> {
        let attribute = self.entry(sink, NameTable::Attribute, modifier.attribute.0)?;
        let display = match &modifier.display {
            ModifierDisplay::Default => None,
            ModifierDisplay::Hidden => {
                let kind = sink.leaf(Leaf::String(DISPLAY_HIDDEN));
                Some(sink.fields([Field::new("type", kind)]))
            }
            ModifierDisplay::Override(text) => {
                let kind = sink.leaf(Leaf::String(DISPLAY_OVERRIDE));
                let value = self.text(sink, text)?;
                Some(sink.fields([Field::new("type", kind), Field::new("value", value)]))
            }
        };
        let slot = (modifier.slot != SlotGroup::Any)
            .then(|| sink.leaf(Leaf::String(modifier.slot.name())));
        Ok(sink.fields([
            Field::new("type", attribute),
            Field::new("id", sink.leaf(Leaf::Name(modifier.id()))),
            Field::new("amount", sink.leaf(Leaf::Double(modifier.amount))),
            Field::new(
                "operation",
                sink.leaf(Leaf::String(modifier.operation.as_str())),
            ),
            Field::optional("slot", slot),
            Field::optional("display", display),
        ]))
    }

    fn tooltip_display<S: SavedSink>(
        &self,
        sink: &mut S,
        display: &TooltipDisplay,
    ) -> Result<S::Node, Fault> {
        let hide_tooltip = display.hide_tooltip.then(|| sink.leaf(Leaf::Boolean(true)));
        let hidden = display.hidden_components();
        let hidden_components = if hidden.is_empty() {
            None
        } else {
            Some(sink.list(hidden, |sink, component_type| {
                self.entry(sink, NameTable::ComponentType, component_type.0)
            })?)
        };
        Ok(sink.fields([
            Field::optional("hide_tooltip", hide_tooltip),
            Field::optional("hidden_components", hidden_components),
        ]))
    }

    fn food<S: SavedSink>(&self, sink: &S, food: &Food) -> Result<S::Node, Fault> {
        let nutrition = self.int(sink, food.nutrition, NOT_NEGATIVE)?;
        let can_always_eat = food.can_always_eat.then(|| sink.leaf(Leaf::Boolean(true)));
        Ok(sink.fields([
            Field::new("nutrition", nutrition),
            Field::new("saturation", sink.leaf(Leaf::Float(food.saturation))),
            Field::optional("can_always_eat", can_always_eat),
        ]))
    }

    fn tool<S: SavedSink>(&self, sink: &mut S, tool: &Tool) -> Result<S::Node, Fault> {
        let rules = sink.list(tool.rules.iter(), |sink, rule| self.tool_rule(sink, rule))?;
        let default_mining_speed = (tool.default_mining_speed.to_bits()
            != DEFAULT_MINING_SPEED.to_bits())
        .then(|| sink.leaf(Leaf::Float(tool.default_mining_speed)));
        let damage_per_block = if tool.damage_per_block == DEFAULT_DAMAGE_PER_BLOCK {
            None
        } else {
            Some(self.int(sink, tool.damage_per_block, NOT_NEGATIVE)?)
        };
        let can_destroy_blocks_in_creative =
            (!tool.can_destroy_blocks_in_creative).then(|| sink.leaf(Leaf::Boolean(false)));
        Ok(sink.fields([
            Field::new("rules", rules),
            Field::optional("default_mining_speed", default_mining_speed),
            Field::optional("damage_per_block", damage_per_block),
            Field::optional(
                "can_destroy_blocks_in_creative",
                can_destroy_blocks_in_creative,
            ),
        ]))
    }

    fn tool_rule<S: SavedSink>(&self, sink: &mut S, rule: &ToolRule) -> Result<S::Node, Fault> {
        let blocks = self.block_set(sink, &rule.blocks)?;
        let speed = rule.speed().map(|speed| sink.leaf(Leaf::Float(speed)));
        let correct_for_drops = rule
            .correct_for_drops
            .map(|correct_for_drops| sink.leaf(Leaf::Boolean(correct_for_drops)));
        Ok(sink.fields([
            Field::new("blocks", blocks),
            Field::optional("speed", speed),
            Field::optional("correct_for_drops", correct_for_drops),
        ]))
    }

    fn map_decorations<S: SavedSink>(
        &self,
        sink: &mut S,
        decorations: &MapDecorations,
    ) -> Result<S::Node, Fault> {
        sink.keyed_map(decorations.decorations(), |sink, decoration| {
            let kind = self.entry(sink, NameTable::MapDecorationType, decoration.kind.0)?;
            let value = sink.fields([
                Field::new("type", kind),
                Field::new("x", sink.leaf(Leaf::Double(decoration.x))),
                Field::new("z", sink.leaf(Leaf::Double(decoration.z))),
                Field::new("rotation", sink.leaf(Leaf::Float(decoration.rotation))),
            ]);
            Ok(KeyedEntry {
                key: MapKey::String(&decoration.key),
                value,
            })
        })
    }

    fn holder_set<S: SavedSink, E>(
        &self,
        sink: &mut S,
        tag_table: NameTable,
        entry_table: NameTable,
        set: HolderSetReference<'_, E>,
        entry_id: impl Fn(&E) -> u16,
    ) -> Result<S::Node, Fault> {
        match set {
            HolderSetReference::Tag(tag) => {
                let name = self.name(tag_table, tag)?;
                Ok(sink.leaf(Leaf::TagName(name)))
            }
            HolderSetReference::Entries([only]) => self.entry(sink, entry_table, entry_id(only)),
            HolderSetReference::Entries(entries) => sink.list(entries.iter(), |sink, entry| {
                self.entry(sink, entry_table, entry_id(entry))
            }),
        }
    }

    fn block_set<S: SavedSink>(&self, sink: &mut S, blocks: &BlockSet) -> Result<S::Node, Fault> {
        let set = match blocks {
            BlockSet::Tag(block_tag) => HolderSetReference::Tag(block_tag.0),
            BlockSet::Blocks(blocks) => HolderSetReference::Entries(blocks.as_ref()),
        };
        self.holder_set(sink, NameTable::BlockTag, NameTable::Block, set, |block| {
            block.0
        })
    }

    fn damage_type_set<S: SavedSink>(
        &self,
        sink: &mut S,
        damage_types: &DamageTypeSet,
    ) -> Result<S::Node, Fault> {
        let set = match damage_types {
            DamageTypeSet::Tag(tag) => HolderSetReference::Tag(tag.0),
            DamageTypeSet::Types(types) => HolderSetReference::Entries(types.as_ref()),
        };
        self.holder_set(
            sink,
            NameTable::DamageTypeTag,
            NameTable::DamageType,
            set,
            |damage_type: &DamageTypeId| damage_type.0,
        )
    }

    fn equippable<S: SavedSink>(
        &self,
        sink: &mut S,
        equippable: &Equippable,
    ) -> Result<S::Node, Fault> {
        let equip_sound = (equippable.equip_sound.as_ref())
            .map(|sound| self.sound_event(sink, sound))
            .transpose()?;
        let allowed_entities = (equippable.allowed_entities.as_ref())
            .map(|entity_types| self.entity_type_set(sink, entity_types))
            .transpose()?;
        let shearing_sound = (equippable.shearing_sound.as_ref())
            .map(|sound| self.sound_event(sink, sound))
            .transpose()?;
        let name = |name: ResourceLocation<'_>| sink.leaf(Leaf::Name(name));
        let flag =
            |value: bool, absent: bool| (value != absent).then(|| sink.leaf(Leaf::Boolean(value)));
        Ok(sink.fields([
            Field::new("slot", sink.leaf(Leaf::String(equippable.slot.name()))),
            Field::optional("equip_sound", equip_sound),
            Field::optional(
                "asset_id",
                equippable
                    .asset_id
                    .as_ref()
                    .map(Identifier::as_location)
                    .map(name),
            ),
            Field::optional(
                "camera_overlay",
                (equippable.camera_overlay.as_ref())
                    .map(Identifier::as_location)
                    .map(name),
            ),
            Field::optional("allowed_entities", allowed_entities),
            Field::optional("dispensable", flag(equippable.dispensable, true)),
            Field::optional("swappable", flag(equippable.swappable, true)),
            Field::optional("damage_on_hurt", flag(equippable.damage_on_hurt, true)),
            Field::optional(
                "equip_on_interact",
                flag(equippable.equip_on_interact, false),
            ),
            Field::optional("can_be_sheared", flag(equippable.can_be_sheared, false)),
            Field::optional("shearing_sound", shearing_sound),
        ]))
    }

    fn sound_event<S: SavedSink>(&self, sink: &S, sound: &SoundEventRef) -> Result<S::Node, Fault> {
        match sound {
            SoundEventRef::Reference(id) => self.entry(sink, NameTable::SoundEvent, id.0),
            SoundEventRef::Inline(inline) => {
                let range = inline.range.map(|range| sink.leaf(Leaf::Float(range)));
                Ok(sink.fields([
                    Field::new(
                        "sound_id",
                        sink.leaf(Leaf::Name(inline.sound_id.as_location())),
                    ),
                    Field::optional("range", range),
                ]))
            }
        }
    }

    fn custom_model_data<S: SavedSink>(
        &self,
        sink: &mut S,
        data: &CustomModelData,
    ) -> Result<S::Node, Fault> {
        let floats = listed(sink, &data.floats, |sink, value| {
            Ok(sink.leaf(Leaf::Float(*value)))
        })?;
        let flags = listed(sink, &data.flags, |sink, value| {
            Ok(sink.leaf(Leaf::Boolean(*value)))
        })?;
        let strings = listed(sink, &data.strings, |sink, value| {
            Ok(sink.leaf(Leaf::String(value)))
        })?;
        let colors = listed(sink, &data.colors, |sink, color| {
            Ok(sink.leaf(Leaf::Int(color.0)))
        })?;
        Ok(sink.fields([
            Field::optional("floats", floats),
            Field::optional("flags", flags),
            Field::optional("strings", strings),
            Field::optional("colors", colors),
        ]))
    }

    fn lodestone_tracker<S: SavedSink>(&self, sink: &S, tracker: &LodestoneTracker) -> S::Node {
        let target = tracker.target.as_ref().map(|target| {
            let pos = [target.pos.x, target.pos.y, target.pos.z];
            sink.fields([
                Field::new("dimension", sink.leaf(Leaf::Name(target.dimension()))),
                Field::new("pos", sink.leaf(Leaf::IntArray(&pos))),
            ])
        });
        let tracked = (!tracker.tracked).then(|| sink.leaf(Leaf::Boolean(false)));
        sink.fields([
            Field::optional("target", target),
            Field::optional("tracked", tracked),
        ])
    }

    fn trim<S: SavedSink>(&self, sink: &mut S, trim: &Trim) -> Result<S::Node, Fault> {
        let material = match &trim.material {
            RegistryValue::Reference(id) => self.entry(sink, NameTable::TrimMaterial, id.0)?,
            RegistryValue::Inline(material) => {
                let description = self.text(sink, &material.description)?;
                sink.fields([
                    Field::new(
                        "palette_id",
                        sink.leaf(Leaf::Name(material.palette_id.as_location())),
                    ),
                    Field::new("description", description),
                ])
            }
        };
        let pattern = match &trim.pattern {
            RegistryValue::Reference(id) => self.entry(sink, NameTable::TrimPattern, id.0)?,
            RegistryValue::Inline(pattern) => {
                let description = self.text(sink, &pattern.description)?;
                sink.fields([
                    Field::new(
                        "asset_id",
                        sink.leaf(Leaf::Name(pattern.asset_id.as_location())),
                    ),
                    Field::new("description", description),
                    Field::new("decal", sink.leaf(Leaf::Boolean(pattern.decal))),
                ])
            }
        };
        Ok(sink.fields([
            Field::new("material", material),
            Field::new("pattern", pattern),
        ]))
    }

    fn potion_contents<S: SavedSink>(
        &self,
        sink: &mut S,
        contents: &PotionContents,
    ) -> Result<S::Node, Fault> {
        let potion = (contents.potion)
            .map(|potion| self.entry(sink, NameTable::Potion, potion.0))
            .transpose()?;
        let effect_depth = self.depth.saturating_add(4);
        let custom_effects = listed(sink, &contents.custom_effects, |sink, effect| {
            self.effect_instance(sink, effect, effect_depth, HiddenEffects::Strip)
        })?;
        let custom_color = (contents.custom_color).map(|color| sink.leaf(Leaf::Int(color)));
        let custom_name =
            (contents.custom_name.as_deref()).map(|name| sink.leaf(Leaf::String(name)));
        Ok(sink.fields([
            Field::optional("potion", potion),
            Field::optional("custom_color", custom_color),
            Field::optional("custom_effects", custom_effects),
            Field::optional("custom_name", custom_name),
        ]))
    }

    fn mob_effect_set<S: SavedSink>(
        &self,
        sink: &mut S,
        effects: &MobEffectSet,
    ) -> Result<S::Node, Fault> {
        let set = match effects {
            MobEffectSet::Tag(tag) => HolderSetReference::Tag(tag.0),
            MobEffectSet::Effects(effects) => HolderSetReference::Entries(effects.as_ref()),
        };
        self.holder_set(
            sink,
            NameTable::MobEffectTag,
            NameTable::MobEffect,
            set,
            |effect: &MobEffectId| effect.0,
        )
    }

    fn consumable<S: SavedSink>(
        &self,
        sink: &mut S,
        consumable: &Consumable,
    ) -> Result<S::Node, Fault> {
        if !is_use_duration(consumable.consume_seconds) {
            return Err(Fault::OutOfRange(self.component));
        }
        let consume_seconds = (consumable.consume_seconds.to_bits()
            != Consumable::DEFAULT_CONSUME_SECONDS.to_bits())
        .then(|| sink.leaf(Leaf::Float(consumable.consume_seconds)));
        let animation = (consumable.animation != UseAnimation::Eat)
            .then(|| sink.leaf(Leaf::String(consumable.animation.name())));
        let sound = consumable
            .sound
            .as_ref()
            .map(|sound| self.sound_event(sink, sound))
            .transpose()?;
        let has_consume_particles =
            (!consumable.has_consume_particles).then(|| sink.leaf(Leaf::Boolean(false)));
        let on_consume_effects = listed(sink, &consumable.on_consume_effects, |sink, effect| {
            self.consume_effect(sink, effect)
        })?;
        Ok(sink.fields([
            Field::optional("consume_seconds", consume_seconds),
            Field::optional("animation", animation),
            Field::optional("sound", sound),
            Field::optional("has_consume_particles", has_consume_particles),
            Field::optional("on_consume_effects", on_consume_effects),
        ]))
    }

    fn consume_effect<S: SavedSink>(
        &self,
        sink: &mut S,
        effect: &ConsumeEffect,
    ) -> Result<S::Node, Fault> {
        match effect {
            ConsumeEffect::ApplyEffects {
                effects,
                probability,
            } => {
                if !is_unit_float(*probability) {
                    return Err(Fault::OutOfRange(self.component));
                }
                let effect_depth = self.depth.saturating_add(6);
                let effects = sink.list(effects.iter(), |sink, entry| {
                    self.effect_instance(sink, entry, effect_depth, HiddenEffects::Include)
                })?;
                let probability = (probability.to_bits()
                    != ConsumeEffect::DEFAULT_PROBABILITY.to_bits())
                .then(|| sink.leaf(Leaf::Float(*probability)));
                Ok(sink.fields([
                    Field::new("effects", effects),
                    Field::optional("probability", probability),
                    Field::new("type", sink.leaf(Leaf::String("minecraft:apply_effects"))),
                ]))
            }
            ConsumeEffect::RemoveEffects(effects) => {
                let effects = self.mob_effect_set(sink, effects)?;
                Ok(sink.fields([
                    Field::new("effects", effects),
                    Field::new("type", sink.leaf(Leaf::String("minecraft:remove_effects"))),
                ]))
            }
            ConsumeEffect::ClearAllEffects => Ok(sink.fields([Field::new(
                "type",
                sink.leaf(Leaf::String("minecraft:clear_all_effects")),
            )])),
            ConsumeEffect::TeleportRandomly {
                diameter,
                directional_particles,
            } => {
                if !is_instrument_range(*diameter) {
                    return Err(Fault::OutOfRange(self.component));
                }
                let diameter = (diameter.to_bits()
                    != ConsumeEffect::DEFAULT_TELEPORT_DIAMETER.to_bits())
                .then(|| sink.leaf(Leaf::Float(*diameter)));
                let directional_particles =
                    (!*directional_particles).then(|| sink.leaf(Leaf::Boolean(false)));
                Ok(sink.fields([
                    Field::optional("diameter", diameter),
                    Field::optional("directional_particles", directional_particles),
                    Field::new(
                        "type",
                        sink.leaf(Leaf::String("minecraft:teleport_randomly")),
                    ),
                ]))
            }
            ConsumeEffect::PlaySound(sound) => {
                let sound = self.sound_event(sink, sound)?;
                Ok(sink.fields([
                    Field::new("sound", sound),
                    Field::new("type", sink.leaf(Leaf::String("minecraft:play_sound"))),
                ]))
            }
        }
    }

    fn effect_instance<S: SavedSink>(
        &self,
        sink: &mut S,
        effect: &EffectInstance,
        depth: u32,
        hidden: HiddenEffects,
    ) -> Result<S::Node, Fault> {
        let id = self.entry(sink, NameTable::MobEffect, effect.effect.0)?;
        self.effect_fields(
            sink,
            EffectFields::from_instance(effect),
            Some(id),
            depth,
            hidden,
        )
    }

    fn effect_fields<S: SavedSink>(
        &self,
        sink: &mut S,
        details: EffectFields<'_>,
        id: Option<S::Node>,
        depth: u32,
        hidden: HiddenEffects,
    ) -> Result<S::Node, Fault> {
        if depth > MAX_DEPTH {
            return Err(Fault::TooDeep);
        }
        let amplifier = (details.amplifier != 0)
            .then(|| sink.leaf(Leaf::Byte(details.amplifier.cast_signed())));
        let duration = (details.duration != 0).then(|| sink.leaf(Leaf::Int(details.duration)));
        let ambient = details.ambient.then(|| sink.leaf(Leaf::Boolean(true)));
        let show_particles = (!details.show_particles).then(|| sink.leaf(Leaf::Boolean(false)));
        let hidden_effect = match hidden {
            HiddenEffects::Include => details
                .hidden_effect
                .map(|nested| {
                    self.effect_fields(
                        sink,
                        EffectFields::from_details(nested),
                        None,
                        depth.saturating_add(1),
                        hidden,
                    )
                })
                .transpose()?,
            HiddenEffects::Strip => None,
        };
        Ok(sink.fields([
            Field::optional("id", id),
            Field::optional("amplifier", amplifier),
            Field::optional("duration", duration),
            Field::optional("ambient", ambient),
            Field::optional("show_particles", show_particles),
            Field::new("show_icon", sink.leaf(Leaf::Boolean(details.show_icon))),
            Field::optional("hidden_effect", hidden_effect),
        ]))
    }

    fn instrument<S: SavedSink>(
        &self,
        sink: &mut S,
        instrument: &RegistryValue<InstrumentId, InlineInstrument>,
    ) -> Result<S::Node, Fault> {
        let inline = match instrument {
            RegistryValue::Reference(id) => {
                return self.entry(sink, NameTable::Instrument, id.0);
            }
            RegistryValue::Inline(inline) => inline,
        };
        if !is_use_duration(inline.use_duration)
            || !is_instrument_range(inline.range)
            || inline.durability_damage < 0
        {
            return Err(Fault::OutOfRange(self.component));
        }
        let description = self.text(sink, &inline.description)?;
        let sound_event = self.sound_event(sink, &inline.sound_event)?;
        let durability_damage =
            (inline.durability_damage != 0).then(|| sink.leaf(Leaf::Int(inline.durability_damage)));
        Ok(sink.fields([
            Field::new("sound_event", sound_event),
            Field::new("use_duration", sink.leaf(Leaf::Float(inline.use_duration))),
            Field::new("range", sink.leaf(Leaf::Float(inline.range))),
            Field::optional("durability_damage", durability_damage),
            Field::new("description", description),
        ]))
    }

    fn entity_type_set<S: SavedSink>(
        &self,
        sink: &mut S,
        entity_types: &EntityTypeSet,
    ) -> Result<S::Node, Fault> {
        let set = match entity_types {
            EntityTypeSet::Tag(entity_tag) => HolderSetReference::Tag(entity_tag.0),
            EntityTypeSet::EntityTypes(entity_types) => {
                HolderSetReference::Entries(entity_types.as_ref())
            }
        };
        self.holder_set(
            sink,
            NameTable::EntityTypeTag,
            NameTable::EntityType,
            set,
            |entity_type| entity_type.0,
        )
    }

    fn template<S: SavedSink>(
        &self,
        sink: &mut S,
        stack: &ItemTemplate,
        levels: u32,
    ) -> Result<S::Node, Fault> {
        let depth = self.depth.saturating_add(levels);
        if depth > MAX_DEPTH {
            return Err(Fault::TooDeep);
        }
        let item = self.name(NameTable::Item, stack.kind.0)?;
        if is_air(item) {
            return Err(Fault::BadValue(self.component));
        }
        let count = stack.count.get();
        saved_patch(
            stack.patch(),
            self.names,
            sink,
            depth,
            Fault::BadValue(self.component),
        )
        .map(|components| template_fields(sink, item, count, components))
    }

    fn container<S: SavedSink>(
        &self,
        sink: &mut S,
        container: &Container,
    ) -> Result<S::Node, Fault> {
        let slots = container.slots().iter().enumerate();
        let filled = slots.filter_map(|(slot, stack)| Some((slot, stack.as_ref()?)));
        sink.list(filled, |sink, (slot, stack)| {
            let slot = i32::try_from(slot).map_err(|_| Fault::OutOfRange(self.component))?;
            let item = self.template(sink, stack, SLOT_TEMPLATE_LEVELS)?;
            Ok(sink.fields([
                Field::new("slot", sink.leaf(Leaf::Int(slot))),
                Field::new("item", item),
            ]))
        })
    }

    fn container_loot<S: SavedSink>(&self, sink: &S, loot: &ContainerLoot) -> S::Node {
        let seed = (loot.seed != 0).then(|| sink.leaf(Leaf::Long(loot.seed)));
        sink.fields([
            Field::optional("seed", seed),
            Field::new(
                "loot_table",
                sink.leaf(Leaf::Name(loot.loot_table.as_location())),
            ),
        ])
    }

    fn entity_data<S: SavedSink>(&self, sink: &mut S, data: &EntityData) -> Result<S::Node, Fault> {
        let entity_type = self.name(NameTable::EntityType, data.entity_type.0)?;
        sink.entity_data(data.data(), entity_type)
            .ok_or(Fault::BadValue(self.component))
    }

    fn firework_explosion<S: SavedSink>(
        &self,
        sink: &mut S,
        explosion: &FireworkExplosion,
    ) -> Result<S::Node, Fault> {
        let colors = listed(sink, &explosion.colors, |sink, color| {
            Ok(sink.leaf(Leaf::Int(*color)))
        })?;
        let fade_colors = listed(sink, &explosion.fade_colors, |sink, color| {
            Ok(sink.leaf(Leaf::Int(*color)))
        })?;
        let has_trail = explosion.has_trail.then(|| sink.leaf(Leaf::Boolean(true)));
        let has_twinkle = explosion
            .has_twinkle
            .then(|| sink.leaf(Leaf::Boolean(true)));
        Ok(sink.fields([
            Field::new("shape", sink.leaf(Leaf::String(explosion.shape.name()))),
            Field::optional("colors", colors),
            Field::optional("fade_colors", fade_colors),
            Field::optional("has_trail", has_trail),
            Field::optional("has_twinkle", has_twinkle),
        ]))
    }

    fn fireworks<S: SavedSink>(
        &self,
        sink: &mut S,
        fireworks: &Fireworks,
    ) -> Result<S::Node, Fault> {
        if fireworks.explosions.len() > Fireworks::MAX_EXPLOSIONS {
            return Err(Fault::OutOfRange(self.component));
        }
        let flight_duration = (fireworks.flight_duration != 0)
            .then(|| sink.leaf(Leaf::Byte(fireworks.flight_duration.cast_signed())));
        let explosions = listed(sink, &fireworks.explosions, |sink, explosion| {
            self.firework_explosion(sink, explosion)
        })?;
        Ok(sink.fields([
            Field::optional("flight_duration", flight_duration),
            Field::optional("explosions", explosions),
        ]))
    }

    fn banner_layer<S: SavedSink>(
        &self,
        sink: &mut S,
        layer: &BannerLayer,
    ) -> Result<S::Node, Fault> {
        let pattern = match &layer.pattern {
            RegistryValue::Reference(id) => self.entry(sink, NameTable::BannerPattern, id.0)?,
            RegistryValue::Inline(pattern) => sink.fields([
                Field::new(
                    "asset_id",
                    sink.leaf(Leaf::Name(pattern.asset_id.as_location())),
                ),
                Field::new(
                    "translation_key",
                    sink.leaf(Leaf::String(&pattern.translation_key)),
                ),
            ]),
        };
        Ok(sink.fields([
            Field::new("pattern", pattern),
            Field::new("color", sink.leaf(Leaf::String(layer.color.name()))),
        ]))
    }

    fn attack_range<S: SavedSink>(&self, sink: &S, range: &AttackRange) -> S::Node {
        let default = AttackRange::DEFAULT;
        let float = |value: f32, absent: f32| {
            (value.to_bits() != absent.to_bits()).then(|| sink.leaf(Leaf::Float(value)))
        };
        sink.fields([
            Field::optional("min_reach", float(range.min_reach, default.min_reach)),
            Field::optional("max_reach", float(range.max_reach, default.max_reach)),
            Field::optional(
                "min_creative_reach",
                float(range.min_creative_reach, default.min_creative_reach),
            ),
            Field::optional(
                "max_creative_reach",
                float(range.max_creative_reach, default.max_creative_reach),
            ),
            Field::optional(
                "hitbox_margin",
                float(range.hitbox_margin, default.hitbox_margin),
            ),
            Field::optional("mob_factor", float(range.mob_factor, default.mob_factor)),
        ])
    }

    fn piercing_weapon<S: SavedSink>(
        &self,
        sink: &mut S,
        weapon: &PiercingWeapon,
    ) -> Result<S::Node, Fault> {
        let sound = weapon
            .sound
            .as_ref()
            .map(|sound| self.sound_event(sink, sound))
            .transpose()?;
        let hit_sound = weapon
            .hit_sound
            .as_ref()
            .map(|sound| self.sound_event(sink, sound))
            .transpose()?;
        let flag =
            |value: bool, absent: bool| (value != absent).then(|| sink.leaf(Leaf::Boolean(value)));
        Ok(sink.fields([
            Field::optional("deals_knockback", flag(weapon.deals_knockback, true)),
            Field::optional("dismounts", flag(weapon.dismounts, false)),
            Field::optional("sound", sound),
            Field::optional("hit_sound", hit_sound),
        ]))
    }

    fn swing_animation<S: SavedSink>(
        &self,
        sink: &mut S,
        swing: &SwingAnimation,
    ) -> Result<S::Node, Fault> {
        if !NOT_NEGATIVE.contains(&swing.duration) {
            return Err(Fault::OutOfRange(self.component));
        }
        let kind = (swing.kind != SwingAnimation::DEFAULT_KIND)
            .then(|| sink.leaf(Leaf::String(swing.kind.name())));
        let duration = (swing.duration != SwingAnimation::DEFAULT_DURATION)
            .then(|| sink.leaf(Leaf::Int(swing.duration)));
        Ok(sink.fields([
            Field::optional("type", kind),
            Field::optional("duration", duration),
        ]))
    }

    fn weapon<S: SavedSink>(&self, sink: &mut S, weapon: &Weapon) -> Result<S::Node, Fault> {
        let item_damage_per_attack = (weapon.item_damage_per_attack
            != Weapon::DEFAULT_ITEM_DAMAGE_PER_ATTACK)
            .then(|| self.int(sink, weapon.item_damage_per_attack, NOT_NEGATIVE))
            .transpose()?;
        if !NOT_NEGATIVE.contains(&weapon.item_damage_per_attack)
            || !is_use_duration(weapon.disable_blocking_for_seconds)
        {
            return Err(Fault::OutOfRange(self.component));
        }
        let disable_blocking_for_seconds = (weapon.disable_blocking_for_seconds.to_bits()
            != Weapon::DEFAULT_DISABLE_BLOCKING_FOR_SECONDS.to_bits())
        .then(|| sink.leaf(Leaf::Float(weapon.disable_blocking_for_seconds)));
        Ok(sink.fields([
            Field::optional("item_damage_per_attack", item_damage_per_attack),
            Field::optional("disable_blocking_for_seconds", disable_blocking_for_seconds),
        ]))
    }

    fn charge<S: SavedSink>(&self, sink: &S, value: f32) -> Result<S::Node, Fault> {
        is_unit_float(value)
            .then(|| sink.leaf(Leaf::Float(value)))
            .ok_or(Fault::OutOfRange(self.component))
    }

    fn death_protection<S: SavedSink>(
        &self,
        sink: &mut S,
        protection: &DeathProtection,
    ) -> Result<S::Node, Fault> {
        let effects = listed(sink, &protection.death_effects, |sink, entry| {
            self.consume_effect(sink, entry)
        })?;
        Ok(sink.fields([Field::optional("death_effects", effects)]))
    }

    fn use_effects<S: SavedSink>(&self, sink: &S, effects: &UseEffects) -> Result<S::Node, Fault> {
        if !is_unit_float(effects.speed_multiplier) {
            return Err(Fault::OutOfRange(self.component));
        }
        let can_sprint = (effects.can_sprint != UseEffects::DEFAULT_CAN_SPRINT)
            .then(|| sink.leaf(Leaf::Boolean(effects.can_sprint)));
        let interact_vibrations = (effects.interact_vibrations
            != UseEffects::DEFAULT_INTERACT_VIBRATIONS)
            .then(|| sink.leaf(Leaf::Boolean(effects.interact_vibrations)));
        let speed_multiplier = (effects.speed_multiplier.to_bits()
            != UseEffects::DEFAULT_SPEED_MULTIPLIER.to_bits())
        .then(|| sink.leaf(Leaf::Float(effects.speed_multiplier)));
        Ok(sink.fields([
            Field::optional("can_sprint", can_sprint),
            Field::optional("interact_vibrations", interact_vibrations),
            Field::optional("speed_multiplier", speed_multiplier),
        ]))
    }

    fn use_cooldown<S: SavedSink>(
        &self,
        sink: &S,
        cooldown: &UseCooldown,
    ) -> Result<S::Node, Fault> {
        if !is_instrument_range(cooldown.seconds) {
            return Err(Fault::OutOfRange(self.component));
        }
        let cooldown_group = cooldown
            .cooldown_group()
            .map(|group| sink.leaf(Leaf::Name(group)));
        Ok(sink.fields([
            Field::new("seconds", sink.leaf(Leaf::Float(cooldown.seconds))),
            Field::optional("cooldown_group", cooldown_group),
        ]))
    }

    fn blocks_attacks<S: SavedSink>(
        &self,
        sink: &mut S,
        blocks: &BlocksAttacks,
    ) -> Result<S::Node, Fault> {
        if !is_use_duration(blocks.block_delay_seconds)
            || !is_use_duration(blocks.disable_cooldown_scale)
            || !is_use_duration(blocks.item_damage.threshold)
        {
            return Err(Fault::OutOfRange(self.component));
        }
        let block_delay_seconds = (blocks.block_delay_seconds.to_bits()
            != BlocksAttacks::DEFAULT_BLOCK_DELAY_SECONDS.to_bits())
        .then(|| sink.leaf(Leaf::Float(blocks.block_delay_seconds)));
        let disable_cooldown_scale = (blocks.disable_cooldown_scale.to_bits()
            != BlocksAttacks::DEFAULT_DISABLE_COOLDOWN_SCALE.to_bits())
        .then(|| sink.leaf(Leaf::Float(blocks.disable_cooldown_scale)));
        let damage_reductions = if blocks.has_default_reductions() {
            None
        } else {
            Some(
                sink.list(blocks.damage_reductions.iter(), |sink, reduction| {
                    self.damage_reduction(sink, reduction)
                })?,
            )
        };
        let item_damage = (!blocks.item_damage.is_default_exact())
            .then(|| self.item_damage(sink, blocks.item_damage));
        let bypassed_by = blocks
            .bypassed_by
            .as_ref()
            .map(|damage_types| self.damage_type_set(sink, damage_types))
            .transpose()?;
        let block_sound = blocks
            .block_sound
            .as_ref()
            .map(|sound| self.sound_event(sink, sound))
            .transpose()?;
        let disabled_sound = blocks
            .disabled_sound
            .as_ref()
            .map(|sound| self.sound_event(sink, sound))
            .transpose()?;
        Ok(sink.fields([
            Field::optional("block_delay_seconds", block_delay_seconds),
            Field::optional("disable_cooldown_scale", disable_cooldown_scale),
            Field::optional("damage_reductions", damage_reductions),
            Field::optional("item_damage", item_damage),
            Field::optional("bypassed_by", bypassed_by),
            Field::optional("block_sound", block_sound),
            Field::optional("disabled_sound", disabled_sound),
        ]))
    }

    fn damage_reduction<S: SavedSink>(
        &self,
        sink: &mut S,
        reduction: &DamageReduction,
    ) -> Result<S::Node, Fault> {
        if !is_instrument_range(reduction.horizontal_blocking_angle) {
            return Err(Fault::OutOfRange(self.component));
        }
        let horizontal_blocking_angle = (reduction.horizontal_blocking_angle.to_bits()
            != DamageReduction::DEFAULT_HORIZONTAL_BLOCKING_ANGLE.to_bits())
        .then(|| sink.leaf(Leaf::Float(reduction.horizontal_blocking_angle)));
        let kind = reduction
            .kind
            .as_ref()
            .map(|damage_types| self.damage_type_set(sink, damage_types))
            .transpose()?;
        Ok(sink.fields([
            Field::optional("horizontal_blocking_angle", horizontal_blocking_angle),
            Field::optional("type", kind),
            Field::new("base", sink.leaf(Leaf::Float(reduction.base))),
            Field::new("factor", sink.leaf(Leaf::Float(reduction.factor))),
        ]))
    }

    fn item_damage<S: SavedSink>(&self, sink: &S, item_damage: ItemDamage) -> S::Node {
        sink.fields([
            Field::new("threshold", sink.leaf(Leaf::Float(item_damage.threshold))),
            Field::new("base", sink.leaf(Leaf::Float(item_damage.base))),
            Field::new("factor", sink.leaf(Leaf::Float(item_damage.factor))),
        ])
    }
}

pub(crate) fn saved_patch<S: SavedSink, L: NameLookup>(
    patch: &[PatchEntry],
    names: &L,
    sink: &mut S,
    depth: u32,
    unsaved: Fault,
) -> Result<Option<S::Node>, Fault> {
    let mut entries = patch
        .iter()
        .filter(|entry| is_saved(entry, S::WIRE_ONLY))
        .peekable();
    if entries.peek().is_none() {
        return Ok(None);
    }
    sink.keyed_map(entries, |sink, entry| {
        patch_entry(names, sink, entry, depth, unsaved)
    })
    .map(Some)
}

fn patch_entry<'entry, S: SavedSink, L: NameLookup>(
    names: &L,
    sink: &mut S,
    entry: &'entry PatchEntry,
    depth: u32,
    unsaved: Fault,
) -> Result<KeyedEntry<'entry, S::Node>, Fault> {
    match entry {
        PatchEntry::Value(value) => {
            let key = MapKey::Name(value.key().location().ok_or(unsaved)?);
            saved_form_at(value, names, sink, depth).map(|value| KeyedEntry { key, value })
        }
        _ => flat_patch_entry(names, sink, entry, depth, unsaved),
    }
}

#[inline(never)]
fn flat_patch_entry<'entry, S: SavedSink, L: NameLookup>(
    names: &L,
    sink: &mut S,
    entry: &'entry PatchEntry,
    depth: u32,
    unsaved: Fault,
) -> Result<KeyedEntry<'entry, S::Node>, Fault> {
    Ok(match entry {
        PatchEntry::Value(_) => return patch_entry(names, sink, entry, depth, unsaved),
        PatchEntry::Removal(component) => KeyedEntry {
            key: MapKey::Removal(component.location().ok_or(unsaved)?),
            value: sink.fields([]),
        },
        PatchEntry::Undecoded(value) => {
            let tag = decode(&value.bytes).map_err(|_| Fault::TooDeep)?;
            KeyedEntry {
                key: MapKey::Name(value.name.as_location()),
                value: sink.tag(&tag).ok_or(unsaved)?,
            }
        }
        PatchEntry::UndecodedRemoval(name) => KeyedEntry {
            key: MapKey::Removal(name.as_location()),
            value: sink.fields([]),
        },
        PatchEntry::UndecodedWire(value) => {
            return Err(match unsaved {
                Fault::BadValue(component) => Fault::WireValueOnly {
                    component,
                    component_type: value.component(),
                },
                other => other,
            });
        }
        PatchEntry::Custom(_) => return Err(unsaved),
    })
}

#[inline(never)]
fn template_fields<S: SavedSink>(
    sink: &S,
    item: ResourceLocation<'_>,
    count: u8,
    components: Option<S::Node>,
) -> S::Node {
    let count = (count != 1).then(|| sink.leaf(Leaf::Int(i32::from(count))));
    sink.fields([
        Field::new("id", sink.leaf(Leaf::Name(item))),
        Field::optional("count", count),
        Field::optional("components", components),
    ])
}

fn is_saved(entry: &PatchEntry, wire_only: WireOnly) -> bool {
    match entry {
        PatchEntry::Custom(_) => false,
        PatchEntry::UndecodedWire(_) | PatchEntry::Value(Builtin::AdditionalTradeCost(_)) => {
            wire_only == WireOnly::Refuse
        }
        PatchEntry::Value(_)
        | PatchEntry::Removal(_)
        | PatchEntry::Undecoded(_)
        | PatchEntry::UndecodedRemoval(_) => true,
    }
}
