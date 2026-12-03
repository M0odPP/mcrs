use mcrs_minecraft_item_component::{BundleContents, ChargedProjectiles, Container, ItemTemplate};
use mcrs_minecraft_item_stack::{ItemStack, StackView, StackWithTable};
use mcrs_minecraft_item_table::ItemTable;
use mcrs_minecraft_loot_condition::{ContextParam, LootWorld};
use mcrs_minecraft_predicate::{BakedItemPredicate, ItemSubject, PredicateScratch, SlotRange};
use mcrs_minecraft_random::Random;

use crate::loot_scratch::LootScratch;
use crate::modifier_file::ContentsComponent;
use crate::table::{Evaluation, Place, Span};
use crate::work_stack::WorkStack;

#[derive(Debug, Clone, PartialEq)]
pub(crate) enum SlotSourceNode {
    Empty,
    Named(u32),
    SlotRange {
        slots: SlotRange,
        source: ContextParam,
    },
    Group(Span),
    Filtered {
        child: u32,
        filter: Box<BakedItemPredicate>,
    },
    LimitSlots {
        child: u32,
        limit: u32,
    },
    Contents {
        child: u32,
        component: ContentsComponent,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SlotWrapper {
    Filter { table: usize, node: u32 },
    Limit { remaining: u32 },
    Contents(ContentsComponent),
}

#[derive(Clone, Copy)]
enum SlotSubject<'a> {
    Empty,
    Stack(&'a ItemStack),
    Template(&'a ItemTemplate),
}

impl<'a> SlotSubject<'a> {
    fn from_item(subject: ItemSubject<'a>) -> Self {
        match subject {
            ItemSubject::Empty => Self::Empty,
            ItemSubject::Stack(stack) => Self::Stack(stack),
        }
    }
}

struct SlotEvaluation<'a, 'e, 'c, E, W, R> {
    evaluation: &'a Evaluation<'e, 'c, E, W>,
    place: &'a Place<'a>,
    random: &'a mut R,
    predicates: &'a mut PredicateScratch,
    stacks: &'a mut Vec<Option<ItemStack>>,
}

pub(crate) fn emit<'e, 'c, E: Copy, W: LootWorld<E>, R: Random>(
    evaluation: &Evaluation<'e, 'c, E, W>,
    place: &Place<'_>,
    node: u32,
    random: &mut R,
    scratch: &mut LootScratch,
    stacks: &mut Vec<Option<ItemStack>>,
) {
    scratch.slot_wrappers.clear();
    let mut wrappers = core::mem::take(&mut scratch.slot_wrappers);
    let mut runner = SlotEvaluation {
        evaluation,
        place,
        random,
        predicates: &mut scratch.predicates,
        stacks,
    };
    let _ = runner.evaluate_node(place.table_index, node, &mut wrappers);
    wrappers.clear();
    scratch.slot_wrappers = wrappers;
}

impl<E: Copy, W: LootWorld<E>, R: Random> SlotEvaluation<'_, '_, '_, E, W, R> {
    fn evaluate_node(
        &mut self,
        table_index: usize,
        node_index: u32,
        wrappers: &mut Vec<SlotWrapper>,
    ) -> Option<usize> {
        let evaluation = self.evaluation;
        let node = evaluation
            .tables
            .get(table_index)?
            .slot_source(node_index)?;
        match node {
            SlotSourceNode::Empty => None,
            SlotSourceNode::Named(slot) => {
                let target =
                    usize::try_from(evaluation.tables.get(table_index)?.nested(*slot)?).ok()?;
                self.evaluate_node(target, 0, wrappers)
            }
            SlotSourceNode::SlotRange { slots, source } => slots.slots().find_map(|slot| {
                let subject = evaluation.context.slot(*source, evaluation.world, slot)?;
                self.forward(wrappers, SlotSubject::from_item(subject))
            }),
            SlotSourceNode::Group(children) => children
                .indices()
                .find_map(|child| self.evaluate_node(table_index, child, wrappers)),
            SlotSourceNode::Filtered { child, .. } => {
                wrappers.push(SlotWrapper::Filter {
                    table: table_index,
                    node: node_index,
                });
                let stop = self.evaluate_node(table_index, *child, wrappers);
                wrappers.pop();
                stop
            }
            SlotSourceNode::LimitSlots { child, limit } if *limit > 0 => {
                let my_index = wrappers.len();
                wrappers.push(SlotWrapper::Limit { remaining: *limit });
                let stop = self.evaluate_node(table_index, *child, wrappers);
                wrappers.pop();
                stop.filter(|&index| index != my_index)
            }
            SlotSourceNode::LimitSlots { .. } => None,
            SlotSourceNode::Contents { child, component } => {
                wrappers.push(SlotWrapper::Contents(*component));
                let stop = self.evaluate_node(table_index, *child, wrappers);
                wrappers.pop();
                stop
            }
        }
    }

    fn forward(&mut self, wrappers: &mut [SlotWrapper], subject: SlotSubject<'_>) -> Option<usize> {
        let evaluation = self.evaluation;
        let Some((wrapper, outer)) = wrappers.split_last_mut() else {
            match subject {
                SlotSubject::Empty => {}
                SlotSubject::Stack(stack) if Some(stack.kind()) != evaluation.rules.air => {
                    let work = WorkStack::copy(Some(stack));
                    evaluation.emit_stack(
                        self.place,
                        work,
                        self.random,
                        self.predicates,
                        self.stacks,
                    );
                }
                SlotSubject::Template(template) if Some(template.kind) != evaluation.rules.air => {
                    let stack = ItemStack::normalize(template.clone(), &evaluation.rules.items);
                    let work = WorkStack::copy(Some(&stack));
                    evaluation.emit_stack(
                        self.place,
                        work,
                        self.random,
                        self.predicates,
                        self.stacks,
                    );
                }
                SlotSubject::Stack(_) | SlotSubject::Template(_) => {}
            }
            return None;
        };
        let my_index = outer.len();
        match wrapper {
            SlotWrapper::Filter { table, node } => {
                let Some(SlotSourceNode::Filtered { filter, .. }) = evaluation
                    .tables
                    .get(*table)
                    .and_then(|table| table.slot_source(*node))
                else {
                    return None;
                };
                match subject {
                    SlotSubject::Empty => filter
                        .matches(ItemSubject::Empty, &evaluation.rules.items)
                        .then(|| self.forward(outer, SlotSubject::Empty))
                        .flatten(),
                    SlotSubject::Stack(stack) => filter
                        .matches(ItemSubject::Stack(stack), &evaluation.rules.items)
                        .then(|| self.forward(outer, SlotSubject::Stack(stack)))
                        .flatten(),
                    SlotSubject::Template(template) => {
                        let stack = ItemStack::normalize(template.clone(), &evaluation.rules.items);
                        filter
                            .matches(ItemSubject::Stack(&stack), &evaluation.rules.items)
                            .then(|| self.forward(outer, SlotSubject::Stack(&stack)))
                            .flatten()
                    }
                }
            }
            SlotWrapper::Limit { remaining } => {
                if *remaining == 0 {
                    return Some(my_index);
                }
                *remaining -= 1;
                self.forward(outer, subject)
                    .or_else(|| (*remaining == 0).then_some(my_index))
            }
            SlotWrapper::Contents(component) => match subject {
                SlotSubject::Stack(stack) => {
                    let view = StackWithTable::new(stack, &evaluation.rules.items);
                    self.forward_contents(outer, view, *component)
                }
                SlotSubject::Template(template) => {
                    let view = StackWithTable::of_template(template, &evaluation.rules.items);
                    self.forward_contents(outer, view, *component)
                }
                SlotSubject::Empty => None,
            },
        }
    }

    fn forward_contents(
        &mut self,
        outer: &mut [SlotWrapper],
        view: StackWithTable<'_, ItemTable>,
        component: ContentsComponent,
    ) -> Option<usize> {
        let slice: &[ItemTemplate] = match component {
            ContentsComponent::Container => {
                return view.get::<Container>()?.slots().iter().find_map(|slot| {
                    let subject = slot
                        .as_ref()
                        .map_or(SlotSubject::Empty, SlotSubject::Template);
                    self.forward(outer, subject)
                });
            }
            ContentsComponent::BundleContents => &view.get::<BundleContents>()?.0,
            ContentsComponent::ChargedProjectiles => &view.get::<ChargedProjectiles>()?.0,
        };
        slice
            .iter()
            .find_map(|item| self.forward(outer, SlotSubject::Template(item)))
    }
}
