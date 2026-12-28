//! The render helper's heap (docs/plan.md §5): one region reserved with `mmap` before lockdown,
//! served afterwards with no syscalls at all, because the seccomp filter allows no `mmap`, `brk`
//! or `munmap`.
//!
//! Blocks come in power-of-two size classes from 16 bytes up, each aligned to its own size (up to
//! a page). A freed block goes on its class's free list and is reused for the next request of that
//! class; memory is never returned to the kernel. When the region is exhausted an allocation
//! returns null: fallible paths (`try_reserve`) see an error, infallible ones abort, which under
//! the filter is a kill the viewer reports as a crashed page.
//!
//! Before [`Arena::reserve`] the arena forwards to the system allocator. Once reserved, a block the
//! system allocator handed out earlier is never freed: `free` may trim the heap with a syscall.
#![expect(
    unsafe_code,
    reason = "GlobalAlloc is an unsafe trait and blocks are raw memory; counted by tools/check-structure"
)]

use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::UnsafeCell;
use std::ptr::{self, NonNull};
use std::sync::atomic::{AtomicBool, Ordering};

use crate::sys::{self, Errno};

/// The smallest block: 16 bytes, room for a free-list link and the usual 16-byte alignment.
const MIN_SHIFT: u32 = 4;
/// Size classes from 2^4 up to 2^51 bytes.
const CLASSES: usize = 48;
/// Blocks are aligned to their size up to this; larger alignments are refused.
const MAX_ALIGN: usize = 4096;

/// The size class for a request: the smallest power of two at least `max(size, align, 16)`.
fn class_of(layout: Layout) -> Option<usize> {
    if layout.align() > MAX_ALIGN {
        return None;
    }
    let need = layout.size().max(layout.align()).checked_next_power_of_two()?;
    let shift = need.trailing_zeros().max(MIN_SHIFT);
    let class = usize::try_from(shift.checked_sub(MIN_SHIFT)?).ok()?;
    (class < CLASSES).then_some(class)
}

/// The block size of a class.
fn class_size(class: usize) -> Option<usize> {
    let shift = u32::try_from(class).ok()?.checked_add(MIN_SHIFT)?;
    1usize.checked_shl(shift)
}

/// `value` rounded up to a multiple of `align`, a power of two.
fn align_up(value: usize, align: usize) -> Option<usize> {
    let mask = align.checked_sub(1)?;
    value.checked_add(mask).map(|v| v & !mask)
}

#[derive(Debug)]
struct State {
    /// The reserved region: a pointer to its start (carrying its provenance) and its end address.
    base: *mut u8,
    end: usize,
    /// The next never-used address.
    next: usize,
    /// For each class, the address of the first free block (0 for none). A free block's first
    /// word holds the address of the next.
    free: [usize; CLASSES],
    /// There was no room for something since it was last asked.
    refused: bool,
}

impl State {
    fn contains(&self, addr: usize) -> bool {
        !self.base.is_null() && addr >= self.base.addr() && addr < self.end
    }

    fn pointer(&self, addr: usize) -> *mut u8 {
        self.base.with_addr(addr)
    }

    fn take(&mut self, class: usize) -> Option<NonNull<u8>> {
        let head = *self.free.get(class)?;
        if head != 0 {
            let block = self.pointer(head);
            // SAFETY: `head` is a block of this class that was freed into the list, inside the
            // region, aligned to at least 16 bytes; its first word holds the next link.
            let next = unsafe { block.cast::<usize>().read_unaligned() };
            *self.free.get_mut(class)? = next;
            return NonNull::new(block);
        }
        let size = class_size(class)?;
        let start = align_up(self.next, size.min(MAX_ALIGN))?;
        let after = start.checked_add(size)?;
        if after > self.end {
            self.refused = true;
            return None;
        }
        self.next = after;
        NonNull::new(self.pointer(start))
    }

    fn give(&mut self, block: *mut u8, class: usize) {
        let Some(head) = self.free.get_mut(class) else { return };
        // SAFETY: `block` is a block of this class being freed: inside the region, at least 16
        // bytes, aligned to 16, and no longer used by its owner. Its first word becomes the link.
        unsafe { block.cast::<usize>().write_unaligned(*head) };
        *head = block.addr();
    }
}

/// A bump-and-free-list allocator over one reserved region; see the module documentation.
#[derive(Debug)]
pub struct Arena {
    locked: AtomicBool,
    state: UnsafeCell<State>,
}

// SAFETY: `state` is touched only while `locked` is held (see `with`), so the arena may be shared
// between threads; the render helper has one, but the global allocator must be Sync.
unsafe impl Sync for Arena {}

impl Default for Arena {
    fn default() -> Self {
        Self::new()
    }
}

impl Arena {
    /// An arena not yet reserved: it forwards to the system allocator until [`Arena::reserve`].
    #[must_use]
    pub const fn new() -> Self {
        Self {
            locked: AtomicBool::new(false),
            state: UnsafeCell::new(State {
                base: ptr::null_mut(),
                end: 0,
                next: 0,
                free: [0; CLASSES],
                refused: false,
            }),
        }
    }

    fn with<R>(&self, f: impl FnOnce(&mut State) -> R) -> R {
        while self
            .locked
            .compare_exchange_weak(false, true, Ordering::Acquire, Ordering::Relaxed)
            .is_err()
        {
            std::hint::spin_loop();
        }
        // SAFETY: the flag above gives this call exclusive access until it is released below.
        let result = f(unsafe { &mut *self.state.get() });
        self.locked.store(false, Ordering::Release);
        result
    }

    /// Reserves `bytes` of address space (rounded up to a page) for every later allocation. Pages
    /// are not committed until touched (`MAP_NORESERVE`). Call once, before lockdown.
    ///
    /// # Errors
    /// [`Errno::EINVAL`] if already reserved; the kernel's error if the mapping fails.
    pub fn reserve(&self, bytes: usize) -> Result<(), Errno> {
        let len = align_up(bytes, MAX_ALIGN).ok_or(Errno::ENOMEM)?;
        // One critical section from the check to the install: two concurrent calls cannot both
        // reserve, and no free list ever holds a block of a region other than `base`'s. (The
        // mmap inside it is fine: nothing can allocate from this arena until it returns.)
        self.with(|s| {
            if !s.base.is_null() {
                return Err(Errno::EINVAL);
            }
            let mapping = sys::mmap(
                len,
                sys::PROT_READ | sys::PROT_WRITE,
                sys::MAP_PRIVATE | sys::MAP_ANONYMOUS | sys::MAP_NORESERVE,
                -1,
            )?;
            let end = mapping.addr().checked_add(mapping.len()).ok_or(Errno::ENOMEM)?;
            s.base = ptr::with_exposed_provenance_mut(mapping.addr());
            s.next = mapping.addr();
            s.end = end;
            s.free = [0; CLASSES];
            Ok(())
        })
    }

    /// Bytes of the region handed out at least once (its high-water mark).
    #[must_use]
    pub fn used(&self) -> usize {
        self.with(|s| s.next.saturating_sub(s.base.addr()))
    }

    /// Whether something had no room since this was last asked. Freed blocks are never joined, so it may be the fault of what
    /// was held before and not of what asked.
    pub fn take_refused(&self) -> bool {
        self.with(|s| std::mem::take(&mut s.refused))
    }

    /// Bytes reserved (0 before [`Arena::reserve`]).
    #[must_use]
    pub fn reserved(&self) -> usize {
        self.with(|s| s.end.saturating_sub(s.base.addr()))
    }
}

// SAFETY: blocks handed out are within the reserved region, at least `layout.size()` long and
// aligned to `layout.align()` (class blocks are aligned to their size, capped at MAX_ALIGN, and
// larger alignments are refused); a block is reused only after `dealloc` puts it on a free list.
unsafe impl GlobalAlloc for Arena {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        let reserved = self.with(|s| !s.base.is_null());
        if !reserved {
            // SAFETY: forwarded with the caller's layout, under the caller's contract.
            return unsafe { System.alloc(layout) };
        }
        let Some(class) = class_of(layout) else { return ptr::null_mut() };
        self.with(|s| s.take(class)).map_or(ptr::null_mut(), NonNull::as_ptr)
    }

    unsafe fn dealloc(&self, block: *mut u8, layout: Layout) {
        let outcome = self.with(|s| {
            if s.base.is_null() {
                return Some(false);
            }
            if s.contains(block.addr())
                && let Some(class) = class_of(layout)
            {
                s.give(block, class);
            }
            // A system block once reserved: kept, never freed (module documentation).
            None
        });
        if outcome == Some(false) {
            // SAFETY: not reserved, so this block came from the system allocator with `layout`.
            unsafe { System.dealloc(block, layout) };
        }
    }

    unsafe fn realloc(&self, block: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        let Ok(new_layout) = Layout::from_size_align(new_size, layout.align()) else {
            return ptr::null_mut();
        };
        let same_class = self.with(|s| s.contains(block.addr()))
            && class_of(layout).is_some()
            && class_of(layout) == class_of(new_layout);
        if same_class {
            return block;
        }
        // SAFETY: `new_layout` has a non-zero size whenever the caller's contract holds.
        let fresh = unsafe { self.alloc(new_layout) };
        if !fresh.is_null() {
            // SAFETY: both blocks are valid for the smaller size and are distinct allocations.
            unsafe { ptr::copy_nonoverlapping(block, fresh, layout.size().min(new_size)) };
            // SAFETY: `block` was allocated by this allocator with `layout` and is not used again.
            unsafe { self.dealloc(block, layout) };
        }
        fresh
    }
}

#[cfg(test)]
mod tests {
    use super::{Arena, CLASSES, align_up, class_of, class_size};
    use std::alloc::{GlobalAlloc, Layout};

    fn layout(size: usize, align: usize) -> Layout {
        Layout::from_size_align(size, align).unwrap()
    }

    #[test]
    fn classes_round_up_to_powers_of_two_from_sixteen() {
        assert_eq!(class_of(layout(1, 1)), Some(0));
        assert_eq!(class_of(layout(16, 8)), Some(0));
        assert_eq!(class_of(layout(17, 8)), Some(1));
        assert_eq!(class_of(layout(8, 64)), Some(2));
        assert_eq!(class_of(layout(4096, 4096)), Some(8));
        assert_eq!(class_of(layout(16, 8192)), None, "alignments above a page are refused");
        assert_eq!(class_size(0), Some(16));
        assert_eq!(class_size(CLASSES), Some(1 << 52));
        assert_eq!(align_up(17, 16), Some(32));
        assert_eq!(align_up(usize::MAX, 16), None);
    }

    fn alloc(arena: &Arena, l: Layout) -> *mut u8 {
        // SAFETY: every layout in these tests has a non-zero size.
        unsafe { arena.alloc(l) }
    }

    fn dealloc(arena: &Arena, block: *mut u8, l: Layout) {
        // SAFETY: each test frees a block once, with the layout it was allocated with.
        unsafe { arena.dealloc(block, l) }
    }

    fn realloc(arena: &Arena, block: *mut u8, l: Layout, size: usize) -> *mut u8 {
        // SAFETY: `block` is live with layout `l`, and `size` is non-zero.
        unsafe { arena.realloc(block, l, size) }
    }

    fn fill(block: *mut u8, byte: u8, len: usize) {
        // SAFETY: callers pass a live block of at least `len` bytes.
        unsafe { block.write_bytes(byte, len) }
    }

    fn first(block: *mut u8) -> u8 {
        // SAFETY: callers pass a live, initialised block.
        unsafe { block.read() }
    }

    #[test]
    fn blocks_are_aligned_reused_and_bounded() {
        let arena = Arena::new();
        arena.reserve(1 << 20).unwrap();
        assert_eq!(arena.reserve(4096), Err(super::Errno::EINVAL), "reserve is once only");
        let small = layout(24, 8);
        let big = layout(5000, 64);
        let a = alloc(&arena, small);
        let b = alloc(&arena, big);
        assert!(!a.is_null() && !b.is_null());
        assert!(a.addr().is_multiple_of(32));
        assert!(b.addr().is_multiple_of(4096));
        fill(a, 0xaa, 24);
        dealloc(&arena, a, small);
        assert_eq!(alloc(&arena, small), a, "a freed block is reused for its class");
        // Growing within a class keeps the block; growing past it moves the contents.
        let same = realloc(&arena, a, small, 30);
        assert_eq!(same, a);
        fill(same, 0x5c, 30);
        let moved = realloc(&arena, same, layout(30, 8), 100);
        assert_ne!(moved, same);
        assert_eq!(first(moved), 0x5c);
        // More than the region holds is refused, not overrun.
        assert!(alloc(&arena, layout(2 << 20, 8)).is_null());
        assert!(arena.used() <= arena.reserved());
        assert_eq!(arena.reserved(), 1 << 20);
    }

    #[test]
    fn the_high_water_mark_counts_what_was_handed_out() {
        let arena = Arena::new();
        arena.reserve(1 << 16).unwrap();
        assert_eq!(arena.used(), 0);
        let a = alloc(&arena, layout(24, 8));
        assert_eq!(arena.used(), 32, "one 32-byte block");
        dealloc(&arena, a, layout(24, 8));
        assert_eq!(arena.used(), 32, "freeing does not lower it");
    }

    #[test]
    fn a_block_may_end_exactly_at_the_end_of_the_region() {
        let arena = Arena::new();
        arena.reserve(4096).unwrap();
        assert!(!alloc(&arena, layout(4096, 8)).is_null(), "the whole region in one block");
        assert!(alloc(&arena, layout(16, 8)).is_null(), "and then nothing more");
    }

    #[test]
    fn a_block_from_before_the_reservation_is_never_handed_out_again() {
        // Allocated by the system allocator (not yet reserved), freed once reserved: it must
        // not join a free list, where it would be given out as a full class-sized block.
        let arena = Arena::new();
        let early = alloc(&arena, layout(20, 8));
        assert!(!early.is_null());
        arena.reserve(1 << 16).unwrap();
        dealloc(&arena, early, layout(20, 8));
        let later = alloc(&arena, layout(20, 8));
        assert_ne!(later, early);
    }
}
