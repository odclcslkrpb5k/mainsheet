//! Which rules an element fulfils, found on the way from the root down (docs/plan-epub.md §6).
//!
//! Every part of every selector has a number, a selector's one after the other. For each open element four sets of numbers
//! are kept: the parts that it fulfils, with all before them; those that it or any around it does; and of its children so
//! far, the last one's and all of them. Whether a child fulfils a part is then one look at the part and one at a set.

use crate::property::{self, Said};
use crate::selector::{Compare, Condition, Joint, Part, Pseudo};
use crate::sheet::{Rule, Sheet};
use crate::style::Set;
use crate::{Error, Meter, push, spend, units};
use std::collections::BTreeMap;

/// The most selectors of a chapter. The most seen are 2,645.
pub const MAX_SELECTORS: usize = 20_000;
/// The most elements in each other, as a chapter has them at most.
const MAX_LEVELS: usize = 256;
/// Units of work for an element, for a part that is tried, for a condition of one, and for 64 parts of the sets.
const ELEMENT_WORK: u64 = 300;
const PART_WORK: u64 = 8;
const CONDITION_WORK: u64 = 30;
/// For a class that an element has; and for a rule that it fulfils, which is put in order, and compared when one is looked for that is styled alike.
const CLASS_WORK: u64 = 100;
const FOUND_WORK: u64 = 60;
const WORD_WORK: u64 = 4;

/// Where an element stands among its parent's children, and among those of them that have its name: from 1, and how many
/// there are.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Place {
    pub at: u32,
    pub of: u32,
    pub at_of_name: u32,
    pub of_name: u32,
}

/// What selectors ask of an element.
pub trait Element {
    fn tag(&self) -> &str;
    fn attribute(&self, name: &str) -> Option<&str>;
    fn place(&self) -> Place;
    /// Whether it has neither elements nor text in it.
    fn is_empty(&self) -> bool;
    /// The language that holds here, by the nearest element that says one, in small letters.
    fn language(&self) -> &str;
}

fn words(text: &str) -> impl Iterator<Item = &str> {
    text.split([' ', '\t', '\n', '\r', '\x0C']).filter(|word| !word.is_empty())
}

impl Condition {
    /// `classes` are the element's, in order.
    fn holds(&self, element: &impl Element, classes: &[&str], is_root: bool) -> bool {
        match self {
            Self::Tag(name) => element.tag() == name,
            Self::Id(name) => element.attribute("id") == Some(name),
            Self::Class(name) => classes.binary_search(&name.as_str()).is_ok(),
            Self::Attribute(name, how, wanted, is_any_case) => {
                let Some(value) = element.attribute(name) else { return false };
                let lowered = is_any_case.then(|| value.to_ascii_lowercase());
                let value = lowered.as_deref().unwrap_or(value);
                // Nothing begins, ends or goes on with nothing.
                let part = |is: bool| is && !wanted.is_empty();
                match how {
                    Compare::There => true,
                    Compare::Is => value == wanted,
                    Compare::HasWord => words(value).any(|word| word == wanted),
                    Compare::Dashed => is_dashed(value, wanted),
                    Compare::Begins => part(value.starts_with(wanted.as_str())),
                    Compare::Ends => part(value.ends_with(wanted.as_str())),
                    Compare::Contains => part(value.contains(wanted.as_str())),
                }
            }
            Self::Nth { step, from, of_name, from_end } => {
                let place = element.place();
                let (at, of) =
                    if *of_name { (place.at_of_name, place.of_name) } else { (place.at, place.of) };
                let at = if *from_end { of.saturating_sub(at).saturating_add(1) } else { at };
                let past = i32::try_from(at).unwrap_or(i32::MAX).saturating_sub(*from);
                match past.checked_rem(*step) {
                    // Without a step it is the one place.
                    None => past == 0,
                    Some(rest) => rest == 0 && (past == 0 || (past > 0) == (*step > 0)),
                }
            }
            Self::Link => element.tag() == "a" && element.attribute("href").is_some(),
            Self::Root => is_root,
            Self::Empty => element.is_empty(),
            Self::Language(name) => {
                // (`*-` and the like, which Selectors 4 has, are none.)
                is_dashed(element.language(), name)
            }
            Self::Only { of_name } => {
                let place = element.place();
                (if *of_name { place.of_name } else { place.of }) == 1
            }
            Self::Never => false,
            Self::AnyOf(list, _) => {
                list.iter().any(|all| all.iter().all(|one| one.holds(element, classes, is_root)))
            }
            Self::Not(inner) => !inner.holds(element, classes, is_root),
        }
    }

    /// What it costs to find out: for each of its parts, and for each letter that is compared.
    fn work(&self, element: &impl Element) -> u64 {
        let of = |letters: usize| units(letters, 1).saturating_add(CONDITION_WORK);
        match self {
            Self::Tag(name) | Self::Id(name) | Self::Class(name) | Self::Language(name) => {
                of(name.len())
            }
            // A value is looked through as a whole; most have a few letters.
            Self::Attribute(name, _, wanted, _) => {
                let value = element.attribute(name).map_or(0, str::len);
                of(name.len().saturating_add(wanted.len()).saturating_add(value))
            }
            Self::AnyOf(list, _) => list
                .iter()
                .flatten()
                .fold(CONDITION_WORK, |sum, one| sum.saturating_add(one.work(element))),
            Self::Not(inner) => inner.work(element).saturating_add(CONDITION_WORK),
            Self::Nth { .. }
            | Self::Link
            | Self::Root
            | Self::Empty
            | Self::Only { .. }
            | Self::Never => CONDITION_WORK,
        }
    }
}

/// Whether a value is a word, or begins with it and a `-`.
fn is_dashed(value: &str, word: &str) -> bool {
    value.strip_prefix(word).is_some_and(|rest| rest.is_empty() || rest.starts_with('-'))
}

/// The end of a selector.
#[derive(Debug, Clone, Copy)]
struct End {
    block: u32,
    weight: u32,
    pseudo: Option<Pseudo>,
}

#[derive(Debug, Clone)]
struct Numbered {
    part: Part,
    end: Option<End>,
}

/// All rules of a chapter, in the order in which they count.
#[derive(Debug, Clone, Default)]
pub struct Rules {
    parts: Vec<Numbered>,
    /// The parts that ask for an identifier, for a class, for a name; and all others.
    by_id: BTreeMap<String, Vec<u32>>,
    by_class: BTreeMap<String, Vec<u32>>,
    by_tag: BTreeMap<String, Vec<u32>>,
    others: Vec<u32>,
    blocks: Vec<Vec<Said>>,
    selectors: usize,
    /// So many are not the book's.
    own: u32,
}

/// A rule that an element fulfils, for itself or for something of it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct Found {
    /// Which declarations: of two that weigh the same, the higher number counts.
    pub block: u32,
    pub weight: u32,
    pub pseudo: Option<Pseudo>,
}

fn index(at: u32) -> usize {
    usize::try_from(at).unwrap_or(usize::MAX)
}

fn number(at: usize) -> Result<u32, Error> {
    u32::try_from(at).map_err(|_e| Error::Limit("the number of rules"))
}

impl Rules {
    /// What counts before the book says anything: read once for a book, and copied for each chapter.
    ///
    /// # Errors
    /// Any [`Error`].
    pub fn new(meter: &mut Meter) -> Result<Self, Error> {
        /// There is no `@media` in it.
        const ANY_PAGE: (f64, f64) = (0.0, 0.0);
        let mut rules = Self::default();
        rules.add(Sheet::read(include_str!("own.css"), ANY_PAGE, meter)?, 0)?;
        rules.own = number(rules.blocks.len())?;
        Ok(rules)
    }

    /// Adds the rules of a sheet, which count behind those that are there. Its addresses will say its number.
    ///
    /// # Errors
    /// [`Error::Limit`] for too many selectors, [`Error::OutOfMemory`].
    pub fn add(&mut self, sheet: Sheet, number_of_sheet: u32) -> Result<(), Error> {
        for Rule { selectors, declarations } in sheet.rules {
            let block = number(self.blocks.len())?;
            push(&mut self.blocks, property::said(&declarations, number_of_sheet)?)?;
            for selector in selectors {
                self.selectors = self.selectors.saturating_add(1);
                if self.selectors > MAX_SELECTORS {
                    return Err(Error::Limit("the number of selectors"));
                }
                let end = End { block, weight: selector.weight, pseudo: selector.pseudo };
                let last = selector.parts.len().saturating_sub(1);
                for (at, part) in selector.parts.into_iter().enumerate() {
                    self.add_part(part, (at == last).then_some(end))?;
                }
            }
        }
        Ok(())
    }

    fn add_part(&mut self, part: Part, end: Option<End>) -> Result<(), Error> {
        let at = number(self.parts.len())?;
        // By what is asked for that the fewest elements have.
        let rank = |condition: &&Condition| match condition {
            Condition::Id(_) => 0,
            Condition::Class(_) => 1,
            Condition::Tag(_) => 2,
            Condition::Attribute(..)
            | Condition::Nth { .. }
            | Condition::Link
            | Condition::Root
            | Condition::Empty
            | Condition::Language(_)
            | Condition::Only { .. }
            | Condition::Never
            | Condition::AnyOf(..)
            | Condition::Not(_) => 3,
        };
        let list = match part.conditions.iter().min_by_key(rank) {
            Some(Condition::Id(name)) => self.by_id.entry(name.clone()).or_default(),
            Some(Condition::Class(name)) => self.by_class.entry(name.clone()).or_default(),
            Some(Condition::Tag(name)) => self.by_tag.entry(name.clone()).or_default(),
            _ => &mut self.others,
        };
        push(list, at)?;
        push(&mut self.parts, Numbered { part, end })
    }

    /// Puts what an element fulfils into the order in which it counts: the book's own sheets last.
    pub fn sort(&self, found: &mut [Found]) {
        found.sort_unstable_by_key(|found| (found.block >= self.own, found.weight, found.block));
    }

    /// Leaves only what the book's own sheets say.
    pub fn keep_books(&self, found: &mut Vec<Found>) {
        found.retain(|found| found.block >= self.own);
    }

    /// What rules in the order of [`Rules::sort`] say for an element or for something of it, with what its attributes say:
    /// `hints` those that HTML has for it, which any rule of the book counts before, and `style` that of its name.
    pub fn sets<'s>(
        &'s self,
        found: &'s [Found],
        pseudo: Option<Pseudo>,
        hints: &'s [Set],
        style: &'s [Said],
    ) -> impl Iterator<Item = &'s Set> + Clone {
        let split = found.partition_point(|found| found.block < self.own);
        let (own, book) = found.split_at_checked(split).unwrap_or((found, &[]));
        let of = move |found: &'s [Found]| {
            let mine = found.iter().filter(move |found| found.pseudo == pseudo);
            mine.flat_map(|found| self.blocks.get(index(found.block)).into_iter().flatten())
        };
        let marked = |is_marked: bool| {
            let said = of(book).chain(style);
            said.filter(move |said| said.is_important == is_marked).map(|said| &said.set)
        };
        of(own).map(|said| &said.set).chain(hints).chain(marked(false)).chain(marked(true))
    }
}

/// A set of parts.
#[derive(Debug, Clone, Default)]
struct Bits(Vec<u64>);

impl Bits {
    fn new(words: usize) -> Result<Self, Error> {
        let mut set = Vec::new();
        set.try_reserve_exact(words).map_err(|_e| Error::OutOfMemory)?;
        set.resize(words, 0);
        Ok(Self(set))
    }

    fn place(part: u32) -> (usize, u64) {
        (index(part / u64::BITS), 1u64.wrapping_shl(part % u64::BITS))
    }

    fn has(&self, part: u32) -> bool {
        let (word, bit) = Self::place(part);
        self.0.get(word).is_some_and(|word| word & bit != 0)
    }

    fn insert(&mut self, part: u32) {
        let (word, bit) = Self::place(part);
        if let Some(word) = self.0.get_mut(word) {
            *word |= bit;
        }
    }

    fn add(&mut self, other: &Self) {
        for (word, other) in self.0.iter_mut().zip(&other.0) {
            *word |= other;
        }
    }
}

/// An element that is open.
#[derive(Debug)]
struct Level {
    /// What it fulfils; and with those around it.
    own: Bits,
    around: Bits,
    /// What its last child fulfils so far; and all its children.
    last: Bits,
    children: Bits,
}

/// The way through a chapter: each element is entered, then all in it, and then it is left.
#[derive(Debug)]
pub struct Walk<'r> {
    rules: &'r Rules,
    words: usize,
    /// The first stands for what the root is in.
    levels: Vec<Level>,
}

impl<'r> Walk<'r> {
    /// Begins before the root.
    ///
    /// # Errors
    /// [`Error::OutOfMemory`].
    pub fn new(rules: &'r Rules) -> Result<Self, Error> {
        let words = rules.parts.len().div_ceil(64);
        let empty = || Bits::new(words);
        let first = Level { own: empty()?, around: empty()?, last: empty()?, children: empty()? };
        Ok(Self { rules, words, levels: vec![first] })
    }

    /// Enters an element, the next in the chapter's order, and says which rules it fulfils: in no order.
    ///
    /// # Errors
    /// [`Error::Limit`] if it lies too deep, [`Error::WorkLimit`], [`Error::OutOfMemory`].
    pub fn enter(
        &mut self,
        element: &impl Element,
        meter: &mut Meter,
    ) -> Result<Vec<Found>, Error> {
        if self.levels.len() > MAX_LEVELS {
            return Err(Error::Limit("the depth of a chapter"));
        }
        spend(meter, units(self.words, WORD_WORK).saturating_add(ELEMENT_WORK))?;
        let mut found = Vec::new();
        let mut own = Bits::new(self.words)?;
        let Some(parent) = self.levels.last() else { return Ok(found) };
        let is_root = self.levels.len() == 1;
        let rules = self.rules;
        let id = element.attribute("id").and_then(|id| rules.by_id.get(id));
        let classes = element.attribute("class").unwrap_or_default();
        spend(meter, units(classes.len(), 1))?;
        let mut mine: Vec<&str> = Vec::new();
        for class in words(classes) {
            spend(meter, CLASS_WORK)?;
            push(&mut mine, class)?;
        }
        mine.sort_unstable();
        mine.dedup();
        let classes = mine.iter().filter_map(|class| rules.by_class.get(*class));
        let tag = rules.by_tag.get(element.tag());
        for list in id.into_iter().chain(classes).chain(tag).chain([&rules.others]) {
            spend(meter, units(list.len(), PART_WORK))?;
            for &at in list {
                let Some(Numbered { part, end }) = rules.parts.get(index(at)) else { continue };
                let before = at.wrapping_sub(1);
                let is_led_to = match part.joint {
                    Joint::First => true,
                    Joint::Within => parent.around.has(before),
                    Joint::Child => parent.own.has(before),
                    Joint::Next => parent.last.has(before),
                    Joint::Later => parent.children.has(before),
                };
                if !is_led_to {
                    continue;
                }
                for condition in &part.conditions {
                    spend(meter, condition.work(element))?;
                }
                let holds = |condition: &Condition| condition.holds(element, &mine, is_root);
                if !part.conditions.iter().all(holds) {
                    continue;
                }
                if let Some(End { block, weight, pseudo }) = *end {
                    spend(meter, FOUND_WORK)?;
                    push(&mut found, Found { block, weight, pseudo })?;
                }
                own.insert(at);
            }
        }
        let mut around = own.clone();
        around.add(&parent.around);
        if let Some(parent) = self.levels.last_mut() {
            parent.last.clone_from(&own);
            parent.children.add(&own);
        }
        let empty = || Bits::new(self.words);
        let level = Level { own, around, last: empty()?, children: empty()? };
        push(&mut self.levels, level)?;
        Ok(found)
    }

    /// Leaves the element that was entered last and is not left yet.
    pub fn leave(&mut self) {
        if self.levels.len() > 1 {
            self.levels.pop();
        }
    }
}
