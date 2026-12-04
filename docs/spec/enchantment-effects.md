# Enchantment effects

Version: see `assets/minecraft/version.json`.

| Field | Value |
|-------|-------|
| Status | `ready` |

This document states the rules for enchantment slot scope, value effects, attribute modifiers, combat dispatch, protection, immunity, and data-pack validation.

## 0. Conventions, scope, and corpus

- **Active slot**: an equipment slot that the enchantment `slots` list permits.
- **Value effect**: an effect entry that transforms a floating-point accumulator at an enchantment level.
- **Level value**: a numeric expression evaluated from a positive enchantment level.
- **Scope**: enchanting table rolls and anvil costs belong elsewhere; loot table drops belong to `block-drops.md`.
- **Artefacts**: `tools/mcrs_minecraft_probe/traces/enchantments.json`, `tools/mcrs_minecraft_probe/traces/durability.json`, `data/minecraft/enchantment/*.json`, `data/minecraft/tags/enchantment/*.json`, and `assets/mcrs/reports/registries.json`.

## 1. Slot scope and dispatch order

**ENCH-SLOT-001** (`black_box_confirmed`, semantic, confidence: high). An enchantment effect applies only when the item sits in an active slot. Group `hand` covers `mainhand` and `offhand`, `armor` covers four armor slots, and `any` covers all eight slots. Inactive slots yield zero bonuses (`enchantments.json` `attr_efficiency`, `attr_slots_and_wrong_slot`, `protection_cap_and_immunity`).

**ENCH-DSP-001** (`black_box_confirmed`, semantic, confidence: high). Equipment dispatch visits active slots in canonical order: `mainhand`, `offhand`, `feet`, `legs`, `chest`, `head`, `body`, and `saddle`. Entries inside one slot and one component execute in list order (`enchantments.json` `attr_slots_and_wrong_slot`, `protection_cap_and_immunity`).

## 2. Values, attributes, block speed, and wear

**ENCH-VAL-001** (`black_box_confirmed`, semantic, confidence: high). A conditional entry executes only when its `requirements` predicate passes under the component key set (`enchantments.json` `combat_damage_knockback_post_attack`, `protection_cap_and_immunity`).

**ENCH-VAL-002** (`black_box_confirmed`, semantic, confidence: high). Value effects transform an accumulator through `add`, `multiply`, `set`, `exponential`, `remove_binomial`, and `all_of` (`block-drops.md` `BDR-XP-003`; `durability.md` `DUR-ENC-001`).

**ENCH-VAL-003** (`black_box_confirmed`, semantic, confidence: high). Level values evaluate constants, `linear`, `levels_squared`, `clamped`, `fraction`, `exponent`, and 1-based `lookup` with `fallback`. A zero denominator in `fraction` evaluates to `0.0` (`enchantments.json` `attr_efficiency`; `loot-conditions.md` `LOOT-NUM-021`).

**ENCH-ATTR-001** (`black_box_confirmed`, semantic, confidence: high). Active `attributes` entries apply `add_value`, `add_multiplied_base`, and `add_multiplied_total` modifiers per active slot (`enchantments.json` `attr_efficiency`, `attr_slots_and_wrong_slot`; `attributes.md`).

**ENCH-MINE-001** (`black_box_confirmed`, semantic, confidence: high). Active `mining_efficiency` modifiers increase block break speed (`enchantments.json` `mine_efficiency_and_silk`; `block-breaking.md` `BRK-PRG-002`).

**ENCH-SILK-001** (`black_box_confirmed`, semantic, confidence: high). Silk Touch sets `block_experience` to `0.0` and prevents sculk experience drops (`enchantments.json` `mine_efficiency_and_silk`; `block-breaking.md` `BRK-LOOT-004`).

**ENCH-DUR-001** (`black_box_confirmed`, semantic, confidence: high). Wear dispatch applies `item_damage` effects and clamps non-positive or non-finite totals to `0` (`durability.json`; `durability.md` `DUR-ENC-001`, `DUR-ENC-002`).

## 3. Combat, protection, and validation

**ENCH-CMB-001** (`black_box_confirmed`, semantic, confidence: high). Attacks dispatch `damage`, `knockback`, and `post_attack` effects when target predicates pass (`enchantments.json` `combat_damage_knockback_post_attack`).

**ENCH-CMB-002** (`black_box_confirmed`, semantic, confidence: high). Component `armor_effectiveness` modifies armor absorption and clamps the result to `[0.0, 1.0]` (`enchantments.json` `combat_breach`).

**ENCH-PRT-001** (`black_box_confirmed`, semantic, confidence: high). Component `damage_protection` sums active factors, clamps to `[0.0, 20.0]`, and multiplies damage by `1.0 - factor / 25.0` (`enchantments.json` `protection_cap_and_immunity`; `entity-damage.md` `DMG-RED-003`).

**ENCH-PRT-002** (`black_box_confirmed`, semantic, confidence: high). Component `damage_immunity` cancels damage when any active predicate matches (`enchantments.json` `protection_cap_and_immunity`).

**ENCH-VAL-004** (`documentation`, semantic, confidence: high). Data-pack load rejects unknown identifiers, `attribute` inside entity effects, disallowed context parameters, and `clamped` values with `max <= min` (`assets/mcrs/reports/registries.json`; `registry-fields.md` `REG-FLD-351`, `REG-FLD-364`, `REG-FLD-365`, `REG-FLD-387`).

## Experiments

1. Run `enchantments.json`. Equip Efficiency levels 1, 3, and 5 in `mainhand` and `offhand`. Equip armor and sword attribute enchantments. Observed: `mining_efficiency` reads `2.0`, `10.0`, `26.0`, and `0.0` in `offhand`. Active slots apply all six modifiers, and wrong slots leave base values unchanged.
2. Break sandstone with plain and Efficiency 5 pickaxes. Break sculk with plain and Silk Touch hoes. Break `weeping_vines` with Fortune 3. Observed: Efficiency 5 breaks sandstone immediately. Silk Touch drops sculk with no experience orb, and Fortune 3 drops `weeping_vines`.
3. Attack mobs with plain, Sharpness 5, Fire Aspect 2, and Knockback 2 swords. Also test Smite 3, Bane of Arthropods 2, and Breach levels 0, 1, and 4. Observed: predicates gate Smite and Bane of Arthropods. Fire Aspect ignites the pig (`159` ticks after one tick). Breach reduces diamond armor absorption to zero at level 4.
4. Apply fall, explosion, melee, fire, arrow, and `hot_floor` damage. Test Feather Falling 4, Protection 4 armor, specific protections, wrong-slot boots, and Frost Walker boots. Observed: full armor caps fall reduction at 80 percent, and wrong-slot boots give no protection. Specific protections match only their damage tags, and Frost Walker cancels `hot_floor` damage.

## Unresolved

None.
