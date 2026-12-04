use core::hint;

use mcrs_minecraft_crafting::{
    BucketFill, CraftOutput, CraftingGrid, CraftingRules, FurnaceExperience, FurnaceFuel,
    FurnaceInputKind, FurnaceSlot, FurnaceSlots, FurnaceStack, FurnaceState, FurnaceStation,
    FurnaceTickOutcome, GridSize, GridSlot, IngredientRef, ItemId, LitTransition, MirrorMode,
    RecipeId, ShapedRecipe, ShapelessRecipe, SmeltingRecipe, SmeltingRules,
    TRACKED_RECIPE_CAPACITY, TagId, TransmuteCountMode, TransmuteRecipe, TransmuteResult,
};
use mcrs_test_alloc::CountingAllocator;

#[global_allocator]
static ALLOC: CountingAllocator = CountingAllocator;

const PLANK: Option<IngredientRef<'static>> = Some(IngredientRef::Tag(TagId(1)));
const STICK: &[Option<IngredientRef<'static>>] = &[PLANK, None, PLANK, None];
const SHELF: &[Option<IngredientRef<'static>>] =
    &[PLANK, PLANK, PLANK, None, None, None, PLANK, PLANK, PLANK];
const STAIRS: &[Option<IngredientRef<'static>>] =
    &[PLANK, None, None, PLANK, PLANK, None, PLANK, PLANK, PLANK];

struct TestRules;

impl CraftingRules for TestRules {
    fn tag_contains(&self, tag: TagId, item: ItemId) -> bool {
        tag == TagId(1) && (item == ItemId(2) || item == ItemId(3))
    }
    fn crafting_remainder(&self, item: ItemId) -> Option<GridSlot> {
        (item == ItemId(11)).then_some(GridSlot::simple(ItemId(12), 1, 16))
    }
    fn dye_rgb(&self, item: ItemId) -> Option<u32> {
        (item == ItemId(8)).then_some(11_546_150)
    }
    fn is_dyeable_armor(&self, item: ItemId) -> bool {
        item == ItemId(9)
    }
    fn max_stack_size(&self, item: ItemId) -> u8 {
        if item == ItemId(19) { 2 } else { 64 }
    }
}

fn grid(size: GridSize, items: &[u16], counts: &[(usize, u8)]) -> CraftingGrid {
    let mut output = CraftingGrid::new(size);
    for (slot, &item) in output.slots.iter_mut().zip(items) {
        *slot = (item != 0).then_some(GridSlot::simple(ItemId(item), 1, 64));
    }
    for &(index, count) in counts {
        if let Some(Some(slot)) = output.slots.get_mut(index) {
            slot.count = count;
        }
    }
    output
}

const fn fixed(id: u16, count: u8) -> Option<CraftOutput> {
    Some(CraftOutput::Fixed(ItemId(id), count))
}

fn slot0_value(result: Option<CraftOutput>) -> Option<(u16, u32)> {
    match result? {
        CraftOutput::Transmute {
            item,
            count,
            source_slot: 0,
        } => Some((item.0, u32::from(count))),
        CraftOutput::DyedArmor {
            item,
            rgb,
            source_slot: 0,
        } => Some((item.0, rgb)),
        CraftOutput::RepairedTool(item, damage) => Some((item.0, damage)),
        _ => None,
    }
}

#[test]
fn crafting_zero_alloc() {
    let rules = TestRules;
    let packed = grid(GridSize::ThreeByThree, &[2, 2, 2, 2, 2, 2], &[]);
    let stick_grid = grid(GridSize::TwoByTwo, &[0, 2, 0, 3], &[(1, 3), (3, 2)]);
    let stairs_grid = grid(GridSize::ThreeByThree, &[0, 0, 2, 0, 2, 2, 2, 2, 2], &[]);
    let planks_grid = grid(GridSize::TwoByTwo, &[1, 0, 0, 2], &[(0, 2)]);
    let shulker_grid = grid(GridSize::ThreeByThree, &[6, 8], &[]);
    let map_grid = grid(GridSize::ThreeByThree, &[18, 8, 8], &[]);
    let mut remainders = grid(GridSize::ThreeByThree, &[11, 11], &[(0, 2)]);
    let mut dye_grid = grid(GridSize::ThreeByThree, &[9, 8], &[]);
    for slot in dye_grid.slots.get_mut(0).into_iter().flatten() {
        *slot = slot.with_dyed_color(Some(11_546_150));
    }
    let mut repair = grid(GridSize::ThreeByThree, &[10, 0, 0, 0, 10], &[]);
    for slot in repair.slots.iter_mut().flatten() {
        *slot = slot.with_damage(200, 250);
    }
    let mut recipe = ShapedRecipe {
        width: 3,
        height: 3,
        pattern: SHELF,
        mirror: MirrorMode::ExactOnly,
        result_item: ItemId(20),
        result_count: 1,
    };
    let planks = ShapelessRecipe {
        ingredients: &[IngredientRef::Item(ItemId(1)), IngredientRef::Tag(TagId(1))],
        result_item: ItemId(2),
        result_count: 4,
    };
    let mut transmute = TransmuteRecipe {
        input: IngredientRef::Item(ItemId(6)),
        material: IngredientRef::Item(ItemId(8)),
        material_min: 1,
        material_max: 1,
        result_item: TransmuteResult::Fixed(ItemId(7)),
        result_count: 1,
        count_mode: TransmuteCountMode::FixedResult,
    };
    let before = mcrs_test_alloc::allocations();
    let gap = packed.match_shaped(&recipe, &rules);
    let empty = CraftingGrid::new(GridSize::TwoByTwo).match_shaped(&recipe, &rules);
    (recipe.width, recipe.height) = (2, 2);
    recipe.pattern = STICK;
    (recipe.result_item, recipe.result_count) = (ItemId(4), 4);
    let stick = stick_grid.match_shaped(&recipe, &rules);
    let max_crafts = stick_grid.max_crafts();
    (recipe.width, recipe.height) = (3, 3);
    recipe.pattern = STAIRS;
    (recipe.mirror, recipe.result_item) = (MirrorMode::AllowHorizontal, ItemId(5));
    let stair = stairs_grid.match_shaped(&recipe, &rules);
    let plank = planks_grid.match_shapeless(&planks, &rules);
    let shulker = shulker_grid.match_transmute(&transmute, &rules);
    transmute.input = IngredientRef::Item(ItemId(18));
    (transmute.material_max, transmute.result_item) = (8, TransmuteResult::PreserveInput);
    transmute.count_mode = TransmuteCountMode::AddMaterialCount;
    let map = map_grid.match_transmute(&transmute, &rules);
    transmute.result_item = TransmuteResult::Fixed(ItemId(19));
    let capped = map_grid.match_transmute(&transmute, &rules);
    let overflow = remainders.consume_once(&rules);
    let (dye, repaired) = (dye_grid.match_armor_dye(&rules), repair.match_repair_item());
    assert_eq!(
        mcrs_test_alloc::allocations() - before,
        0,
        "crafting uses zero allocations"
    );
    assert_eq!(empty, None, "empty grid matches nothing");
    assert_eq!(gap, None, "missing middle row must reject");
    assert_eq!(max_crafts, 2, "max crafts equals minimum count");
    assert_eq!(stick, fixed(4, 4), "shifted stick recipe matches");
    assert_eq!(stair, fixed(5, 4), "mirrored stairs recipe matches");
    assert_eq!(plank, fixed(2, 4), "shapeless planks recipe matches");
    assert_eq!(slot0_value(shulker), Some((7, 1)), "shulker swaps item");
    assert_eq!(slot0_value(map), Some((18, 3)), "transmute keeps input");
    assert_eq!(slot0_value(capped), Some((19, 2)), "transmute caps count");
    assert_eq!(slot0_value(dye), Some((9, 11_546_150)), "dye mixes rgb");
    assert_eq!(slot0_value(repaired), Some((10, 138)), "repair heals tool");
    let [first, second, ..] = remainders.slots;
    let [overflow_first, overflow_second, ..] = overflow;
    assert_eq!(first.map(|slot| slot.count), Some(1), "slot drops count");
    assert_eq!(second.map(|slot| slot.item.0), Some(12), "slot gets bucket");
    assert_eq!(overflow_first, Some(ItemId(12)), "extra overflows out");
    assert_eq!(overflow_second, None, "second overflow slot stays empty");
}

const GOLD_ORE: ItemId = ItemId(101);
const GOLD_INGOT: ItemId = ItemId(102);
const POTATO: ItemId = ItemId(103);
const BAKED_POTATO: ItemId = ItemId(104);
const WET_SPONGE: ItemId = ItemId(105);
const SPONGE: ItemId = ItemId(106);
const WOOD_STICK: ItemId = ItemId(107);
const COAL: ItemId = ItemId(108);
const CHARCOAL: ItemId = ItemId(109);
const LAVA_BUCKET: ItemId = ItemId(110);
const BUCKET: ItemId = ItemId(111);
const WATER_BUCKET: ItemId = ItemId(112);
const FAST_FUEL: ItemId = ItemId(113);
const TINY_FUEL: ItemId = ItemId(114);
const IRON_INGOT: ItemId = ItemId(115);

const GOLD_RECIPE: SmeltingRecipe = SmeltingRecipe::new(RecipeId(1), GOLD_INGOT, 200, 1.0);
const POTATO_RECIPE: SmeltingRecipe = SmeltingRecipe::new(RecipeId(2), BAKED_POTATO, 200, 0.35);
const SPONGE_RECIPE: SmeltingRecipe = SmeltingRecipe::new(RecipeId(3), SPONGE, 200, 0.15)
    .with_input_kind(FurnaceInputKind::WetSponge);

struct TestSmeltingRules;

impl SmeltingRules for TestSmeltingRules {
    fn cooking_fuel(&self, item: ItemId) -> Option<FurnaceFuel> {
        match item {
            WOOD_STICK => Some(FurnaceFuel::standard(100)),
            COAL | CHARCOAL => Some(FurnaceFuel::standard(1600)),
            LAVA_BUCKET => Some(FurnaceFuel::standard(20_000)),
            FAST_FUEL => Some(FurnaceFuel::new(100, 2.0)),
            TINY_FUEL => Some(FurnaceFuel::standard(1)),
            _ => None,
        }
    }
    fn fuel_remainder(&self, item: ItemId) -> Option<FurnaceStack> {
        (item == LAVA_BUCKET).then_some(FurnaceStack::new(BUCKET, 1, 16))
    }
    fn is_empty_bucket(&self, item: ItemId) -> bool {
        item == BUCKET
    }
    fn water_bucket(&self) -> Option<FurnaceStack> {
        Some(FurnaceStack::new(WATER_BUCKET, 1, 1))
    }
}

const fn stack(item: ItemId, count: u8, limit: u8) -> Option<FurnaceStack> {
    Some(FurnaceStack::new(item, count, limit))
}

struct FurnaceHarness {
    station: FurnaceStation,
    state: FurnaceState,
    slots: FurnaceSlots,
    experience: FurnaceExperience,
}

impl FurnaceHarness {
    fn new(station: FurnaceStation, input_item: ItemId, count: u8) -> Self {
        let mut slots = FurnaceSlots::new();
        slots.input = stack(input_item, count, 64);
        Self {
            station,
            state: FurnaceState::new(),
            slots,
            experience: FurnaceExperience::new(),
        }
    }

    fn advance(&mut self, recipe: Option<SmeltingRecipe>, ticks: u16) -> FurnaceTickOutcome {
        let mut last = FurnaceTickOutcome::default();
        for _ in 0..ticks {
            last = self.state.tick(
                self.station,
                &mut self.slots,
                recipe,
                &mut self.experience,
                &TestSmeltingRules,
            );
        }
        last
    }
}

struct TraceStep {
    fuel: Option<ItemId>,
    ticks: u16,
    properties: [i16; 4],
}

const fn trace(fuel: Option<ItemId>, ticks: u16, properties: [i16; 4]) -> TraceStep {
    TraceStep {
        fuel,
        ticks,
        properties,
    }
}

fn run_trace(
    station: FurnaceStation,
    input: ItemId,
    recipe: SmeltingRecipe,
    steps: &[TraceStep],
) -> FurnaceHarness {
    let mut furnace = FurnaceHarness::new(station, input, 2);
    for step in steps {
        if let Some(item) = step.fuel {
            furnace.slots.fuel = stack(item, 1, 64);
        }
        let _ = furnace.advance(Some(recipe), step.ticks);
        let actual = furnace.state.container_properties();
        assert_eq!(actual, step.properties, "properties match vanilla trace");
    }
    furnace
}

#[test]
fn smelting_station_traces_zero_allocations() {
    use FurnaceStation::{BlastFurnace, Furnace, Smoker};
    let furnace_steps = [
        trace(Some(WOOD_STICK), 1, [100, 100, 1, 200]),
        trace(None, 50, [50, 100, 51, 200]),
        trace(None, 49, [1, 100, 100, 200]),
        trace(None, 1, [0, 100, 98, 200]),
        trace(None, 2, [0, 100, 94, 200]),
        trace(Some(COAL), 1, [1600, 1600, 95, 200]),
        trace(None, 55, [1545, 1600, 150, 200]),
        trace(None, 50, [1495, 1600, 0, 200]),
    ];
    let smoker_steps = [
        trace(Some(CHARCOAL), 1, [800, 800, 1, 100]),
        trace(None, 50, [750, 800, 51, 100]),
        trace(None, 49, [701, 800, 0, 100]),
    ];
    let blast_steps = [
        trace(Some(WOOD_STICK), 1, [50, 50, 1, 100]),
        trace(None, 49, [1, 50, 50, 100]),
        trace(Some(COAL), 1, [800, 800, 51, 100]),
        trace(None, 55, [745, 800, 6, 100]),
    ];
    let before = mcrs_test_alloc::allocations();
    let mut furnace = hint::black_box(run_trace(Furnace, GOLD_ORE, GOLD_RECIPE, &furnace_steps));
    let awarded = hint::black_box(furnace.experience.extract_experience(|| 0.99));
    let smoker = hint::black_box(run_trace(Smoker, POTATO, POTATO_RECIPE, &smoker_steps));
    let blast = hint::black_box(run_trace(BlastFurnace, GOLD_ORE, GOLD_RECIPE, &blast_steps));
    let used = mcrs_test_alloc::allocations() - before;
    let one_ore = stack(GOLD_ORE, 1, 64);
    let one_gold = stack(GOLD_INGOT, 1, 64);
    let one_potato = stack(BAKED_POTATO, 1, 64);
    let trace_ok = furnace.slots.input == one_ore
        && furnace.slots.output == one_gold
        && awarded == 1
        && furnace.experience.is_empty()
        && smoker.slots.output == one_potato
        && blast.slots.output == one_gold;
    assert_eq!(used, 0, "traces allocate zero bytes");
    assert!(trace_ok, "furnace, smoker, and blast traces match");
}

#[test]
fn smelting_lava_bucket_and_wet_sponge() {
    let before = mcrs_test_alloc::allocations();
    let mut furnace = FurnaceHarness::new(FurnaceStation::Furnace, WET_SPONGE, 1);
    furnace.slots.fuel = stack(LAVA_BUCKET, 1, 1);
    let ignite = hint::black_box(furnace.advance(Some(SPONGE_RECIPE), 1));
    let after_ignite = furnace.slots.fuel;
    let finish = hint::black_box(furnace.advance(Some(SPONGE_RECIPE), 199));
    let properties = hint::black_box(furnace.state.container_properties());
    let used = mcrs_test_alloc::allocations() - before;
    let bucket_ok = ignite.lit_transition == LitTransition::Lit
        && after_ignite == stack(BUCKET, 1, 16)
        && properties == [19_801, 20_000, 0, 200]
        && furnace.slots.input.is_none()
        && furnace.slots.fuel == stack(WATER_BUCKET, 1, 1)
        && furnace.slots.output == stack(SPONGE, 1, 64)
        && finish.bucket_fill == BucketFill::FilledWater;
    assert_eq!(used, 0, "sponge allocates zero bytes");
    assert!(bucket_ok, "lava remainder and wet sponge fill match");
}

#[test]
fn smelting_output_blocking_stacking_and_speed_rules() {
    use FurnaceStation::{BlastFurnace, Furnace, Smoker};
    let rules = TestSmeltingRules;
    let before = mcrs_test_alloc::allocations();
    let mut furnace = FurnaceHarness::new(Furnace, GOLD_ORE, 3);
    furnace.slots.fuel = stack(COAL, 2, 64);
    furnace.slots.output = stack(GOLD_INGOT, 64, 64);
    let full = hint::black_box(furnace.advance(Some(GOLD_RECIPE), 1));
    furnace.slots.output = stack(IRON_INGOT, 1, 64);
    let mismatch = hint::black_box(furnace.advance(Some(GOLD_RECIPE), 1));
    furnace.slots.output = stack(GOLD_INGOT, 63, 64);
    let ignited = hint::black_box(furnace.advance(Some(GOLD_RECIPE), 1));
    let coal_left = furnace.slots.fuel;
    let _ = hint::black_box(furnace.advance(Some(GOLD_RECIPE), 49));
    let mid_cook = furnace.state.cook_progress;
    furnace.slots.output = stack(GOLD_INGOT, 64, 64);
    let blocked = hint::black_box(furnace.advance(Some(GOLD_RECIPE), 1));
    let (burn_left, progress) = (furnace.state.burn_time_left, furnace.state.cook_progress);
    furnace.slots.output = stack(GOLD_INGOT, 63, 64);
    let _ = hint::black_box(furnace.advance(Some(GOLD_RECIPE), 200));
    let mut fast = FurnaceHarness::new(Smoker, GOLD_ORE, 2);
    fast.slots.fuel = stack(FAST_FUEL, 1, 64);
    let _ = hint::black_box(fast.advance(Some(GOLD_RECIPE), 1));
    let fast_total = fast.state.cook_total;
    fast.state.on_input_changed(Smoker, Some(POTATO_RECIPE));
    let swap_progress = fast.state.cook_progress;
    let extinguished = hint::black_box(fast.advance(Some(POTATO_RECIPE), 50));
    let reset_speed = fast.state.fuel_speed_multiplier;
    let mut tiny = FurnaceHarness::new(BlastFurnace, GOLD_ORE, 1);
    tiny.slots.fuel = stack(TINY_FUEL, 1, 64);
    let tiny_step = hint::black_box(tiny.advance(Some(GOLD_RECIPE), 1));
    let can_place =
        |slot, item| hint::black_box(FurnaceSlots::can_place_in_slot(slot, item, &rules));
    let slots_valid = can_place(FurnaceSlot::Fuel, BUCKET)
        && !can_place(FurnaceSlot::Fuel, GOLD_ORE)
        && !can_place(FurnaceSlot::Output, GOLD_INGOT);
    let bucket_limit = hint::black_box(FurnaceSlots::slot_max_stack_size(
        FurnaceSlot::Fuel,
        BUCKET,
        16,
        &rules,
    ));
    let bad_speeds = [f32::NAN, f32::INFINITY, f32::NEG_INFINITY, 0.0, -2.0]
        .into_iter()
        .all(|speed| hint::black_box(FurnaceFuel::new(10, speed).clean_speed_multiplier()) == 1.0);
    let zero_cook = hint::black_box(Furnace.scaled_cook_time(0, 1.0));
    let clamped_cook = hint::black_box(Furnace.scaled_cook_time(200, 1.0E-10));
    let mut maxed = FurnaceState::new();
    (maxed.burn_time_left, maxed.burn_duration) = (u16::MAX, u16::MAX);
    (maxed.cook_progress, maxed.cook_total) = (u16::MAX, u16::MAX);
    let clamped_properties = hint::black_box(maxed.container_properties());
    let used = mcrs_test_alloc::allocations() - before;
    let full_gold = stack(GOLD_INGOT, 64, 64);
    let idle_blocked = !full.fuel_consumed && !mismatch.fuel_consumed;
    let tiny_skipped = !tiny_step.fuel_consumed && tiny.slots.fuel.is_some();
    let smelt_valid = idle_blocked
        && ignited.fuel_consumed
        && coal_left == stack(COAL, 1, 64)
        && mid_cook == 50
        && burn_left == 1550
        && progress == 0
        && blocked.completed_recipe.is_none()
        && furnace.slots.output == full_gold;
    let speed_valid = fast_total == 50
        && swap_progress == 0
        && extinguished.lit_transition == LitTransition::Extinguished
        && reset_speed == 1.0
        && tiny_skipped
        && slots_valid
        && bucket_limit == 1
        && bad_speeds
        && zero_cook == 1
        && clamped_cook == u16::MAX
        && clamped_properties == [i16::MAX; 4];
    assert_eq!(used, 0, "blocking allocates zero bytes");
    assert!(smelt_valid, "blocking, ignition, and merge rules match");
    assert!(speed_valid, "speed, expiry, slot, and clamp rules match");
}

struct ExperienceCase {
    experience: f32,
    random_unit: f32,
    expected: u32,
}

const fn experience_case(experience: f32, random_unit: f32, expected: u32) -> ExperienceCase {
    ExperienceCase {
        experience,
        random_unit,
        expected,
    }
}

#[test]
fn smelting_experience_rounding_and_ledger_overflow() {
    let cases = [
        experience_case(1.0, 0.0, 1),
        experience_case(1.0, 0.99, 1),
        experience_case(0.35, 0.34, 1),
        experience_case(0.35, 0.35, 0),
        experience_case(2.1, 0.05, 3),
        experience_case(2.1, 0.15, 2),
        experience_case(0.0, 0.0, 0),
        experience_case(-3.5, 0.0, 0),
        experience_case(f32::NAN, 0.0, 0),
        experience_case(f32::INFINITY, 0.5, u32::MAX),
        experience_case(0.5, f32::NAN, 0),
        experience_case(0.5, -0.5, 1),
        experience_case(0.5, 1.5, 0),
        experience_case(0.5, f32::INFINITY, 0),
    ];
    let before = mcrs_test_alloc::allocations();
    for case in cases {
        let awarded = hint::black_box(mcrs_minecraft_crafting::award_experience(
            hint::black_box(case.experience),
            hint::black_box(case.random_unit),
        ));
        assert_eq!(awarded, case.expected, "award matches floor rule");
    }
    let mut ledger = FurnaceExperience::new();
    for bad in [-1.0, f32::NAN, f32::INFINITY] {
        ledger.record(RecipeId(99), hint::black_box(bad));
    }
    let bad_award = hint::black_box(ledger.extract_experience(|| 0.0));
    for _ in 0..3 {
        ledger.record(RecipeId(1), hint::black_box(0.7));
    }
    let three_award = hint::black_box(ledger.extract_experience(|| 0.05));
    let empty_award = hint::black_box(ledger.extract_experience(|| 0.0));
    let overflow_total = TRACKED_RECIPE_CAPACITY + 2;
    for index in 0..overflow_total {
        ledger.record(RecipeId(index as u16 + 10), hint::black_box(1.0));
    }
    let tracked = ledger.entries().len();
    let overflow = ledger.overflow_experience();
    let total_award = hint::black_box(ledger.extract_experience(|| 0.5));
    let used = mcrs_test_alloc::allocations() - before;
    let capacity = TRACKED_RECIPE_CAPACITY;
    let expected_total = overflow_total as u32;
    assert_eq!(used, 0, "experience allocates zero bytes");
    assert_eq!(bad_award, 0, "invalid experience records award zero");
    assert_eq!(three_award, 3, "three crafts award three");
    assert_eq!(empty_award, 0, "cleared ledger awards zero");
    assert_eq!(tracked, capacity, "ledger caps tracked count");
    assert_eq!(overflow, 2.0, "extra recipes fold overflow");
    assert_eq!(total_award, expected_total, "extraction sums overflow too");
}
