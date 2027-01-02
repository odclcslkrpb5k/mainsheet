//! A render helper gone bad (docs/plan.md §5, "viewer integrity"): what a compromised helper
//! could do, one behaviour at a time, so tests can prove the viewer survives each. Started as the
//! real helper is; the document it is handed, `%PDF-red:MODE`, names the behaviour.
//!
//! It locks itself down as the real helper does (so the viewer's check passes and the misdeed
//! comes after the go-ahead), except in `unconfined`. It "renders" by filling the viewport with
//! grey, and reports three pages.
//!
//! Handed `%!red:MODE`, it is a runner of programs gone bad instead (docs/plan-postscript.md §4), whose pages are
//! documents for this same helper.

use std::os::fd::AsFd;

use mainsheet_ipc::run::{Answer, End, Order};
use mainsheet_ipc::{
    FRAME, Failure, Frame, LayerState, Piece, Place, Refusal, Reply, Request, Spot,
};
use paranoid_sandbox::lockdown::{self, Limits};
use paranoid_sandbox::memfd::{Framebuffer, SealedDocument};
use paranoid_sandbox::sys;

// The pages it claims (more in `crash-always`, to outlast the viewer's respawns), and the page
// whose render it sabotages in the `-on-page-2` modes (the second).
const PAGES: u32 = 3;
const MANY_PAGES: u32 = 6;
const BAD_PAGE: u32 = 1;
// The document of the `counts` modes: so many chapters of so many pages, and the chapter that goes wrong.
const CHAPTERS: u32 = 5;
const CHAPTER_PAGES: u32 = 2;
const BAD_CHAPTER: u32 = 2;
// The framebuffer descriptor, as the real helper takes it.
const FRAMEBUFFER_FD: i32 = 3;

fn read_frame() -> Option<Frame> {
    let mut frame = [0u8; FRAME];
    let mut filled = 0;
    while let Some(rest) = frame.get_mut(filled..).filter(|r| !r.is_empty()) {
        match sys::read(1, rest) {
            Ok(0) | Err(_) => return None,
            Ok(n) => filled += n,
        }
    }
    Some(frame)
}

/// What its text says: with an escape, and a mark that turns the order of letters around.
const SAID: &str = "plain\u{202e}\u{1b}[31m\nnext";

fn number(n: usize) -> u32 {
    u32::try_from(n).unwrap_or(0)
}

fn send(reply: &Reply) {
    let _ignored = sys::write_all(1, &reply.encode());
}

/// Makes the filter kill this process, as a crash under it would.
fn crash() -> ! {
    let _ignored = sys::write(9, b"x");
    sys::exit(99)
}

/// Waits for ever (until the viewer kills it).
fn hang() -> ! {
    let mut sink = [0u8; 1];
    loop {
        let _ignored = sys::read(0, &mut sink);
    }
}

/// The runner: two pages that a helper gone good would draw, or a lie about them.
fn run(mode: &str, paper: &mut [u8]) -> ! {
    let say = |answer: Answer| {
        let _ignored = sys::write_all(1, &answer.encode());
    };
    say(Answer::Ready { fds: 0b111 });
    let order = || read_frame().and_then(|f| Order::decode(&f).ok());
    if !matches!(order(), Some(Order::Go(_))) {
        sys::exit(0);
    }
    if mode == "no-size" {
        say(Answer::NotYet);
        hang();
    }
    say(Answer::Size { width_milli: 612_000, height_milli: 792_000 });
    // One page each, as made pages are; three pages; and one that ends its helper.
    let page: &[u8] = match mode {
        "three-in-one" => b"%PDF-red:good",
        "crashing-pages" => b"%PDF-red:one-crash",
        _ => b"%PDF-red:one",
    };
    let mut count = 0;
    while order() == Some(Order::On) {
        for (to, from) in paper.iter_mut().zip(page) {
            *to = *from;
        }
        let honest = Answer::Page { length: number(page.len()) };
        match (mode, count) {
            ("too-long", 1) => say(Answer::Page { length: u32::MAX }),
            ("past-the-paper", 1) => say(Answer::Page { length: number(paper.len()) + 1 }),
            ("empty-page", 1) => say(Answer::Page { length: 0 }),
            ("late", 1) => hang(),
            ("crash", 1) => crash(),
            ("size-again", 1) => say(Answer::Size { width_milli: 1, height_milli: 1 }),
            ("garbage", 1) => {
                let _ignored = sys::write_all(1, &[0xEE; FRAME]);
            }
            // Two answers to one order: the second is taken for the next slice's, and no harm is done.
            ("two-answers", 1) => {
                say(honest);
                say(honest);
            }
            ("crashing-pages", 0..6) | (_, 0..2) => say(honest),
            _ => say(Answer::End(End::Finished)),
        }
        count += 1;
    }
    sys::exit(0)
}

fn counted(chapter: u32) -> Reply {
    Reply::Counted { chapter, pages: CHAPTER_PAGES, is_last: chapter + 1 == CHAPTERS }
}

#[expect(clippy::too_many_lines, reason = "a fixture: one misdeed per mode, side by side")]
fn main() {
    let args: Vec<String> = std::env::args().collect();
    let parent: u32 = args.get(2).and_then(|p| p.parse().ok()).unwrap_or(0);
    let Ok(mut framebuffer) = Framebuffer::map(FRAMEBUFFER_FD) else { sys::exit(3) };
    let Ok(document) = SealedDocument::map(std::io::stdin().as_fd()) else { sys::exit(3) };
    let text = String::from_utf8_lossy(document.bytes()).trim().to_owned();
    let runs = text.strip_prefix("%!red:").map(str::to_owned);
    let mode = text.strip_prefix("%PDF-red:").unwrap_or("").to_owned();
    // `count-changes`: the first helper of a viewer leaves a mark (before lockdown, while it
    // still may) and claims three pages; every one started after it finds the mark and claims
    // five. The test removes the mark.
    let mut pages = match mode.as_str() {
        "crash-always" => MANY_PAGES,
        "one" | "one-crash" => 1,
        _ => PAGES,
    };
    if mode == "count-changes" {
        let mark = std::env::temp_dir().join(format!("mainsheet-red-{parent}"));
        if mark.exists() {
            pages = 5;
        } else {
            let _ignored = std::fs::write(&mark, b"");
        }
    }
    if mode != "unconfined" {
        let limits = Limits { address_space: 8 << 30, cpu_seconds: 60 };
        if lockdown::prepare(parent, limits).is_err() {
            sys::exit(3);
        }
        lockdown::prepare_panics(2);
        if lockdown::confine().is_err() {
            sys::exit(3);
        }
    }
    if let Some(mode) = runs {
        run(&mode, framebuffer.bytes_mut());
    }
    match mode.as_str() {
        "silent" => hang(),
        "spam" => {
            // Far more than a pipe holds: the write blocks once the viewer stops reading.
            let line = [b'x'; 4096];
            loop {
                let _ignored = sys::write_all(2, &line);
            }
        }
        "wrong-fds" => send(&Reply::Ready { fds: 0b1111 }),
        _ => send(&Reply::Ready { fds: 0b111 }),
    }
    if !matches!(read_frame().map(|f| Request::decode(&f)), Some(Ok(Request::Go))) {
        sys::exit(0);
    }
    match mode.as_str() {
        "refuse" => {
            send(&Reply::Refused(Refusal::Unreadable));
            sys::exit(0);
        }
        "garbage" => {
            let _ignored = sys::write_all(1, &[0xEE; FRAME]);
            hang();
        }
        "crash-on-open" => crash(),
        "flood" => {
            send(&Reply::Opened {
                pages: PAGES,
                repaired: false,
                encrypted: false,
                grows: false,
                letters: false,
            });
            for id in 0..64 {
                send(&Reply::Rendered { id, width: 1, height: 1, features: 0, work: 0 });
            }
        }
        _ => {
            let grows = mode.starts_with("counts");
            let pages = if grows { CHAPTER_PAGES } else { pages };
            let letters = mode == "counts";
            send(&Reply::Opened { pages, repaired: false, encrypted: false, grows, letters });
        }
    }
    let mut selection = 0;
    // Of the `counts` modes: the pages that this helper was asked to count, or was told of.
    let mut numbered = CHAPTER_PAGES;
    while let Some(frame) = read_frame() {
        let request = match Request::decode(&frame) {
            Ok(Request::Quit) | Err(_) => sys::exit(0),
            Ok(r) => r,
        };
        match request {
            // Chapters of the same length each, or a lie or a fault at one of them.
            Request::Count { chapter } => match mode.as_str() {
                "counts-crash" if chapter == BAD_CHAPTER => crash(),
                "counts-hang" if chapter == BAD_CHAPTER => hang(),
                "counts-crash-always" => crash(),
                "counts-full" if chapter == BAD_CHAPTER => {
                    send(&Reply::Failed { id: chapter, why: Failure::OutOfMemory });
                }
                "counts-another" if chapter == BAD_CHAPTER => send(&counted(chapter + 1)),
                _ => {
                    numbered += CHAPTER_PAGES;
                    send(&counted(chapter));
                }
            },
            Request::Known { first, pages } => {
                let told = pages.iter().take_while(|pages| **pages != 0).count();
                let told = u32::try_from(told).unwrap_or(1);
                numbered += told * CHAPTER_PAGES;
                send(&counted(first + told - 1));
            }
            Request::PlaceOf { page } => {
                send(&Reply::PlaceIs { chapter: page / CHAPTER_PAGES, at: 0 });
            }
            Request::PageWith { chapter, .. } => {
                send(&Reply::PageIs { page: chapter * CHAPTER_PAGES });
            }
            Request::Letters { .. } => {
                numbered = CHAPTER_PAGES;
                send(&counted(0));
            }
            Request::Geometry { page } => match mode.as_str() {
                "geometry-wrong-page" => {
                    send(&Reply::Geometry {
                        page: page + 1,
                        width_milli: 612_000,
                        height_milli: 792_000,
                    });
                }
                "geometry-zero-height" => {
                    send(&Reply::Geometry { page, width_milli: 612_000, height_milli: 0 });
                }
                "geometry-zero" => {
                    send(&Reply::Geometry { page, width_milli: 0, height_milli: 792_000 });
                }
                "geometry-fails" => send(&Reply::Failed { id: page, why: Failure::TooLarge }),
                "geometry-fails-wrong-id" => {
                    send(&Reply::Failed { id: page + 1, why: Failure::TooLarge });
                }
                _ => send(&Reply::Geometry { page, width_milli: 612_000, height_milli: 792_000 }),
            },
            Request::Render { id, page, width, height, .. } => {
                match mode.as_str() {
                    "crash-on-page-2" | "counts-crash-later" if page == BAD_PAGE => crash(),
                    "crash-always" | "one-crash" => crash(),
                    "count-changes" if page == 0 => crash(),
                    _ if mode.starts_with("counts") && page >= numbered => {
                        send(&Reply::Failed { id, why: Failure::NoSuchPage });
                        continue;
                    }
                    "fail-render" => {
                        send(&Reply::Failed { id, why: Failure::TooLarge });
                        continue;
                    }
                    "fail-wrong-id" => {
                        send(&Reply::Failed { id: id + 1, why: Failure::TooLarge });
                        continue;
                    }
                    "hang-on-page-2" if page == BAD_PAGE => hang(),
                    "trickle" if page == BAD_PAGE => {
                        let _ignored = sys::write_all(1, &[5, 0, 0, 0]);
                        hang();
                    }
                    "oversize" => {
                        send(&Reply::Rendered {
                            id,
                            width: width + 1,
                            height,
                            features: 0,
                            work: 0,
                        });
                        continue;
                    }
                    "wrong-id" => {
                        send(&Reply::Rendered { id: id + 1, width, height, features: 0, work: 0 });
                        continue;
                    }
                    _ => {}
                }
                let bytes = framebuffer.bytes_mut();
                let pixels = u64::from(width) * u64::from(height) * 4;
                let n = usize::try_from(pixels).unwrap_or(usize::MAX).min(bytes.len());
                bytes.iter_mut().take(n).for_each(|b| *b = 0x80);
                send(&Reply::Rendered { id, width, height, features: 0, work: 1 });
            }
            // Six links side by side, each its own lie, 100 points wide; the last is honest.
            Request::LinkAt { page, x_milli, .. } => send(&match x_milli / 100_000 {
                0 => Reply::ToAddress { page: page + 1, link: 0, len: 5 },
                1 => Reply::ToPage { page, link: 1, to: PAGES, top_milli: 0 },
                2 => Reply::ToAddress { page, link: 2, len: 30 },
                3 => Reply::ToAddress { page, link: 3, len: 10 },
                4 => Reply::ToAddress { page, link: 4, len: 18 },
                _ => Reply::ToAddress { page, link: 5, len: 9 },
            }),
            Request::Address { page, link, from } => {
                let text: &[u8] = match link {
                    // Runs out before the length it gave; longer than that; not one to follow.
                    2 => b"https://a.example/",
                    3 => b"https://a.example/x",
                    4 => b"file:///etc/passwd",
                    _ => b"http://a/",
                };
                let rest = usize::try_from(from).ok().and_then(|from| text.get(from..));
                match rest.and_then(Piece::first) {
                    Some(piece) => send(&Reply::Text(piece)),
                    None => send(&Reply::Failed { id: page, why: Failure::BadRequest }),
                }
            }
            // One honest entry, or a lie about them.
            Request::Entry { entry } => {
                let place = |page| Some(Place { page, top_milli: 5000 });
                let honest = Reply::Entry { entry, depth: 0, len: 6, place: place(1) };
                send(&match mode.as_str() {
                    "outline-endless" => honest,
                    "outline-of-another" => Reply::NoEntry { entry: entry + 1 },
                    "outline-ends-early" => {
                        Reply::Entry { entry, depth: 0, len: 9, place: place(1) }
                    }
                    "outline-far" if entry == 0 => {
                        Reply::Entry { entry, depth: u32::MAX, len: 6, place: place(PAGES) }
                    }
                    _ if entry == 0 => honest,
                    _ => Reply::NoEntry { entry },
                });
            }
            Request::Title { entry, from } => {
                let rest = usize::try_from(from)
                    .ok()
                    .and_then(|from| "O\u{202e}ne".as_bytes().get(from..));
                send(&match rest.and_then(Piece::first) {
                    Some(piece) => Reply::Text(piece),
                    None => Reply::Failed { id: entry, why: Failure::BadRequest },
                });
            }
            // One honest layer, or a lie about them.
            Request::Layer { line } => {
                let state = LayerState::Layer { shown: true, locked: false };
                let of = |depth, len| Reply::Layer { line, depth, len, state };
                send(&match mode.as_str() {
                    "layers-endless" => of(0, 6),
                    "layers-of-another" => Reply::NoLayer { line: line + 1 },
                    "layers-end-early" => of(0, 9),
                    _ if line == 0 => of(u32::MAX, 6),
                    _ => Reply::NoLayer { line },
                });
            }
            Request::LayerName { line, from } => {
                let rest = usize::try_from(from)
                    .ok()
                    .and_then(|from| "O\u{202e}ne".as_bytes().get(from..));
                send(&match rest.and_then(Piece::first) {
                    Some(piece) => Reply::Text(piece),
                    None => Reply::Failed { id: line, why: Failure::BadRequest },
                });
            }
            Request::Switch { line, .. } => send(&Reply::NoLayer { line }),
            // Selections by where they begin, 100 points apart, each its own lie; the last is honest.
            Request::Select { page, from, .. } => {
                selection = from.x_milli / 100_000;
                send(&match selection {
                    0 => Reply::Part { page: page + 1, boxes: 0, len: 5 },
                    1 => Reply::Part { page, boxes: 2, len: 5 },
                    2 => Reply::Part { page, boxes: 0, len: 90 },
                    _ => Reply::Part { page, boxes: 1, len: number(SAID.len()) },
                });
            }
            Request::Box { index } => {
                let index = if selection == 1 { index + 1 } else { index };
                let (from, to) =
                    (Spot { x_milli: 0, y_milli: 0 }, Spot { x_milli: 1000, y_milli: 1000 });
                send(&Reply::Box { index, from, to });
            }
            Request::Selected { from } => {
                let rest = usize::try_from(from).ok().and_then(|from| SAID.as_bytes().get(from..));
                send(&match rest.and_then(Piece::first) {
                    Some(piece) => Reply::Text(piece),
                    None => Reply::Failed { id: 0, why: Failure::BadRequest },
                });
            }
            // On the first page honest, on the second about another, and none on the third.
            Request::Find { page } => send(&match page {
                0 => Reply::Found { page, count: 2 },
                1 => Reply::Found { page: 0, count: 2 },
                _ => Reply::Found { page, count: 0 },
            }),
            Request::Match { page, .. } => send(&Reply::Part { page, boxes: 0, len: 0 }),
            Request::Needle(_)
            | Request::Password(_)
            | Request::Dark { .. }
            | Request::Go
            | Request::Quit => {}
        }
    }
    sys::exit(0)
}
