#![deny(
    clippy::indexing_slicing,
    clippy::arithmetic_side_effects,
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::string_slice,
    clippy::unreachable,
    clippy::todo,
    clippy::unimplemented
)]
#![forbid(unsafe_code)]
//! The viewer every format shares (docs/plan.md §4). A format's viewer binary is this crate
//! plus a [`Format`]: the magic its files carry and the helper that renders them. This crate
//! links no parser: it reads the file into a sealed memfd, hands that to the confined helper,
//! and shows what the helper renders.
//!
//!   mainsheet-pdf [--helper PATH] FILE             view FILE
//!   mainsheet-pdf --stdin [--name NAME]            view the file on stdin (the dispatcher)
//!   mainsheet-pdf --check [--dpi N] FILE|--stdin   render every page without a window; report
//!   mainsheet-pdf --render [--page N] [--dpi N | --size PX] [--format png|ppm]
//!                 [--output FILE|-] FILE|--stdin   one page as an image file (or on stdout)
//!   mainsheet-pdf --trace --exit-after-first-frame FILE   time to first frame, for the gate
//!
//! Exit status: 0 when the viewer itself worked (a document refused or a page poisoned is the
//! document's failure, reported, not the viewer's); 1 when it could not (no display, no
//! helper, an unreadable file); 2 for bad arguments.

mod address;
mod ask;
mod check;
mod clock;
mod companion;
mod contents;
mod counting;
mod desk;
mod document;
mod finder;
mod hand;
mod helper;
mod image;
mod keeper;
mod layers;
mod process;
mod render;
mod run;
mod runner;
mod trail;
mod view;

use std::ffi::OsString;
use std::fs::File;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

pub use address::address;
use document::Ended;
pub use document::{Bounds, Document, Entry, Layer, Link, OpenError, Outcome};
pub use helper::{Deadlines, Fault, Spec, sanitize};
pub use keeper::{Keeper, Left};
pub use trail::{Leap, Trail};
pub use view::{Action, FRAMEBUFFER_SIDE, Hold, Layout, MARGIN, Place, View, opening_window};

/// Renders page `page` (from 0) of `bytes` at `dpi` through `spec`'s helper, as a PNG file.
///
/// # Errors
/// Why there is no image.
pub fn render_png(spec: Spec, bytes: &[u8], page: u32, dpi: u32) -> Result<Vec<u8>, String> {
    let request = render::Request {
        page,
        scale: render::Scale::Dpi(dpi),
        format: render::ImageFormat::Png,
        output: None,
    };
    let made = render::run(spec, bytes.to_vec(), &request);
    made.map(|(image, _features)| image).map_err(|why| why.to_string())
}

/// The headless check: every page rendered once through `spec`'s helper, one line each.
///
/// # Errors
/// Only when the viewer cannot set up.
pub fn check(spec: Spec, bytes: &[u8], dpi: u32) -> Result<Vec<String>, String> {
    match check::run(spec, bytes.to_vec(), dpi) {
        Err(Ended::Book) => Ok(vec![format!("open: refused: {}", Ended::Book)]),
        Err(Ended::Said(why)) => Err(why),
        Ok(lines) => Ok(lines),
    }
}

/// Opens `bytes`; the pages of a program are all made first.
fn opened(spec: Spec, bytes: &[u8]) -> Result<Document, String> {
    let mut doc = document::start(spec, bytes)
        .and_then(document::Pending::finish)
        .map_err(|e| e.to_string())?;
    doc.make(usize::MAX, None).map_err(|e| e.to_string())?;
    Ok(doc)
}

/// The links at `places` of page `page` (from 0), each in points from its top left as shown, as the
/// window finds them through `spec`'s helper.
///
/// # Errors
/// Why the document cannot be opened.
pub fn links(
    spec: Spec,
    bytes: &[u8],
    page: u32,
    places: &[(f64, f64)],
) -> Result<Vec<Option<Link>>, String> {
    let mut doc = opened(spec, bytes)?;
    let found = places.iter().map(|at| doc.link_at(page, *at)).collect();
    doc.close();
    Ok(found)
}

/// What is selected on page `page` between two places, in points from its top left as shown, as the window
/// marks it and hands it on, through `spec`'s helper; `None` if that is nothing.
///
/// # Errors
/// Why the document cannot be opened.
pub fn select(
    spec: Spec,
    bytes: &[u8],
    page: u32,
    from: (f64, f64),
    to: (f64, f64),
) -> Result<Option<(Vec<Bounds>, String)>, String> {
    let mut doc = opened(spec, bytes)?;
    let part = doc.select(page, from, to, mainsheet_ipc::Unit::Letters);
    let text = part.as_ref().and_then(|part| doc.selected(page, part));
    doc.close();
    Ok(part.zip(text).map(|(part, text)| (part.boxes, text)))
}

/// On how many pages `bytes` is with its letters by this step, and on which page then is what stood at the top of `page`, through `spec`'s
/// helper.
///
/// # Errors
/// Why the document cannot be opened, or its letters be others.
pub fn enlarged(spec: Spec, bytes: &[u8], step: u32, page: u32) -> Result<(u32, u32), String> {
    let mut doc = opened(spec, bytes)?;
    let soon = clock::after(Deadlines::default().render);
    let page = doc.enlarge(step, page, soon)?;
    doc.make(usize::MAX, None).map_err(|e| e.to_string())?;
    let pages = doc.pages();
    doc.close();
    Ok((pages, page))
}

/// The first pixel of page `page` (from 0) of `bytes` when its pages are dark: from `spec`'s helper that was told so, and from the next one, for
/// helpers come and go.
///
/// # Errors
/// Why the document cannot be opened or shown, or has no dark pages.
pub fn darkened(spec: Spec, bytes: &[u8], page: u32) -> Result<[Vec<u8>; 2], String> {
    let mut doc = opened(spec, bytes)?;
    doc.darken(true)?;
    let first = doc.first_pixel(page)?;
    doc.lost();
    let second = doc.first_pixel(page)?;
    doc.close();
    Ok([first, second])
}

/// How often each page of `bytes` says `wanted`, through `spec`'s helper.
///
/// # Errors
/// Why the document cannot be opened.
pub fn find(spec: Spec, bytes: &[u8], wanted: &str) -> Result<Vec<u32>, String> {
    let mut doc = opened(spec, bytes)?;
    let found = (0..doc.pages()).map(|page| doc.find(page, wanted)).collect();
    doc.close();
    Ok(found)
}

/// The outline of `bytes`, as the window shows it, through `spec`'s helper.
///
/// # Errors
/// Why the document or its outline cannot be read.
pub fn outline(spec: Spec, bytes: &[u8]) -> Result<Vec<Entry>, String> {
    let mut doc = opened(spec, bytes)?;
    let outline = doc.outline();
    doc.close();
    outline
}

/// The layers of `bytes` after those on `switched` lines were shown or hidden, one after another, as the
/// window shows them, through `spec`'s helper.
///
/// # Errors
/// Why the document or its layers cannot be read.
pub fn layers(spec: Spec, bytes: &[u8], switched: &[(u32, bool)]) -> Result<Vec<Layer>, String> {
    let mut doc = opened(spec, bytes)?;
    let done = switched.iter().try_for_each(|(line, shown)| doc.switch(*line, *shown));
    let layers = done.and_then(|()| doc.layers());
    doc.close();
    layers
}

/// What a format's viewer needs to know.
#[derive(Debug, Clone, Copy)]
pub struct Format {
    /// Its name, for messages: "PDF".
    pub name: &'static str,
    /// The viewer's own program name.
    pub program: &'static str,
    /// Whether a file is one, by its first bytes.
    pub is_one: fn(&[u8]) -> bool,
    /// The viewer for books, found beside this one, for a format that a book may be taken for.
    pub books: Option<&'static str>,
    /// The program that runs a document and makes its pages, for a format that needs one, found beside the helper.
    pub runner: Option<&'static str>,
    /// The render helper's program name, found beside the viewer's own.
    pub helper: &'static str,
    /// The helper's heap in MiB, for a format whose files have to show the same whatever memory is free; else a share of
    /// that.
    pub heap_mib: Option<u64>,
}

/// The most a document may be: 2 GiB. Larger files are not documents people read on screen,
/// and the whole file is copied into memory.
const MAX_DOCUMENT: u64 = 2 << 30;

/// How far into a file the magic may start.
const MAGIC_WINDOW: usize = 1024;

/// The helper's heap: a quarter of the memory available now, within 256 MiB and 4 GiB.
const ARENA_SHARE: u64 = 4;
const ARENA_MIN_MIB: u64 = 256;
const ARENA_MAX_MIB: u64 = 4096;

/// The most for a page that a program has made.
const MADE_PAGE_MIB: u64 = 1024;

/// The one stdout path: the check mode's report.
#[expect(clippy::disallowed_methods, reason = "the viewer's one output function")]
fn say(line: &str) {
    use std::io::Write;
    let mut out = std::io::stdout().lock();
    let _ignored = writeln!(out, "{line}");
}

/// The one raw stdout path: an image written to `--output -`.
#[expect(clippy::disallowed_methods, reason = "the viewer's one binary output function")]
fn write_stdout(bytes: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    let mut out = std::io::stdout().lock();
    out.write_all(bytes)?;
    out.flush()
}

/// Whether stdout is a terminal.
#[expect(clippy::disallowed_methods, reason = "asks about stdout; writes nothing")]
fn stdout_is_terminal() -> bool {
    use std::io::IsTerminal;
    std::io::stdout().is_terminal()
}

/// The one stderr path: why the viewer could not do what was asked, and the trace.
#[expect(clippy::disallowed_methods, reason = "the viewer's one error output function")]
fn warn(line: &str) {
    use std::io::Write;
    let mut err = std::io::stderr().lock();
    let _ignored = writeln!(err, "{line}");
}

#[derive(Debug, Default)]
#[expect(clippy::struct_excessive_bools, reason = "command-line switches")]
struct Args {
    check: bool,
    trace: bool,
    exit_after_first_frame: bool,
    stdin: bool,
    name: Option<String>,
    helper: Option<PathBuf>,
    dpi: Option<u32>,
    file: Option<PathBuf>,
    render: bool,
    page: Option<u32>,
    size: Option<u32>,
    format: Option<render::ImageFormat>,
    output: Option<OsString>,
}

fn parse(args: &[OsString]) -> Option<Args> {
    let mut parsed = Args::default();
    let mut rest = args.iter();
    while let Some(arg) = rest.next() {
        // (A name of a file need not be a text; all else is one.)
        match arg.to_str().unwrap_or_default() {
            "--check" => parsed.check = true,
            "--trace" => parsed.trace = true,
            "--exit-after-first-frame" => parsed.exit_after_first_frame = true,
            "--stdin" => parsed.stdin = true,
            "--name" => parsed.name = Some(rest.next()?.to_string_lossy().into_owned()),
            "--helper" => parsed.helper = Some(PathBuf::from(rest.next()?)),
            "--dpi" => {
                parsed.dpi =
                    Some(rest.next()?.to_str()?.parse().ok().filter(|d| (1..=9600).contains(d))?);
            }
            "--render" => parsed.render = true,
            "--page" => {
                let page = rest.next()?.to_str()?.parse().ok().filter(|p| *p >= 1)?;
                parsed.page = Some(page);
            }
            "--size" => {
                let size = rest
                    .next()?
                    .to_str()?
                    .parse()
                    .ok()
                    .filter(|s| (1..=FRAMEBUFFER_SIDE).contains(s))?;
                parsed.size = Some(size);
            }
            "--format" => {
                parsed.format = Some(match rest.next()?.to_str()? {
                    "png" => render::ImageFormat::Png,
                    "ppm" => render::ImageFormat::Ppm,
                    _ => return None,
                });
            }
            "--output" => parsed.output = Some(rest.next()?.clone()),
            "--" if parsed.file.is_none() => {
                parsed.file = Some(PathBuf::from(rest.next()?));
                break;
            }
            _ if arg.as_encoded_bytes().starts_with(b"-") => return None,
            // One file only: a second would silently replace the first.
            _ if parsed.file.is_none() => parsed.file = Some(PathBuf::from(arg)),
            _ => return None,
        }
    }
    let one_source = parsed.stdin != parsed.file.is_some();
    // Render options belong to --render, which needs a destination, and one scale.
    let render_options = parsed.page.is_some()
        || parsed.size.is_some()
        || parsed.format.is_some()
        || parsed.output.is_some();
    let this_mode_fits =
        if parsed.render { !parsed.check && parsed.output.is_some() } else { !render_options };
    let modes_ok = this_mode_fits && !(parsed.size.is_some() && parsed.dpi.is_some());
    (one_source && modes_ok && rest.next().is_none()).then_some(parsed)
}

/// The file's bytes, at most [`MAX_DOCUMENT`]; and that file, open still.
fn read_document(args: &Args) -> Result<(Vec<u8>, File), String> {
    use std::os::fd::AsFd;
    let mut bytes = Vec::new();
    let limit = MAX_DOCUMENT.saturating_add(1);
    let file = match &args.file {
        #[expect(
            clippy::disallowed_methods,
            reason = "the trusted viewer opens the file it was given"
        )]
        Some(path) => File::open(path),
        None => std::io::stdin().as_fd().try_clone_to_owned().map(File::from),
    };
    let file = file.map_err(|e| e.to_string())?;
    (&file).take(limit).read_to_end(&mut bytes).map_err(|e| e.to_string())?;
    if u64::try_from(bytes.len()).unwrap_or(u64::MAX) > MAX_DOCUMENT {
        return Err("the file is larger than 2 GiB".to_owned());
    }
    Ok((bytes, file))
}

/// The name shown for the document: the file's last component, made safe to show.
fn display_name(args: &Args) -> String {
    let name = args
        .name
        .clone()
        .or_else(|| {
            args.file.as_deref().and_then(Path::file_name).map(|n| n.to_string_lossy().into_owned())
        })
        .unwrap_or_else(|| "document".to_owned());
    let name =
        Path::new(&name).file_name().map_or(name.clone(), |n| n.to_string_lossy().into_owned());
    sanitize(&name, 80)
}

/// The helper's heap in MiB, from `MemAvailable`.
fn arena_mib() -> u64 {
    #[expect(clippy::disallowed_methods, reason = "the trusted viewer reads /proc/meminfo")]
    let meminfo = std::fs::read_to_string("/proc/meminfo").unwrap_or_default();
    let available_kib: u64 = meminfo
        .lines()
        .find_map(|l| l.strip_prefix("MemAvailable:"))
        .and_then(|v| v.trim().trim_end_matches("kB").trim().parse().ok())
        .unwrap_or(0);
    (available_kib / 1024 / ARENA_SHARE).clamp(ARENA_MIN_MIB, ARENA_MAX_MIB)
}

/// The program `name` beside this one.
fn beside(name: &str) -> Result<PathBuf, String> {
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let dir = exe.parent().ok_or("this program has no directory")?;
    Ok(dir.join(name))
}

/// The helper program: `--helper`, else beside this program.
fn helper_program(args: &Args, format: Format) -> Result<PathBuf, String> {
    args.helper.clone().map_or_else(|| beside(format.helper), Ok)
}

/// Whether a file is a PDF: its mark is within the first KiB, as every reader allows.
#[must_use]
pub fn is_pdf(bytes: &[u8]) -> bool {
    /// What every PDF begins with (ISO 32000-2 §7.5.2); the version follows.
    const MARK: &[u8] = b"%PDF-";
    let window = bytes.get(..MAGIC_WINDOW).unwrap_or(bytes);
    window.windows(MARK.len()).any(|w| w == MARK)
}

/// Whether a file is PostScript, by its first KiB (docs/plan-postscript.md §6): `%!` at its very beginning, or behind a
/// Ctrl-D, or behind the header of a printer job; or the binary header of an EPS file from DOS. The runner judges by
/// the same grammar, and has the last word.
#[must_use]
pub fn is_postscript(bytes: &[u8]) -> bool {
    /// "Universal exit language", which a printer job begins with.
    const JOB: &[u8] = b"\x1b%-12345X";
    let window = bytes.get(..MAGIC_WINDOW).unwrap_or(bytes);
    if window.starts_with(b"\xc5\xd0\xd3\xc6") {
        return true;
    }
    let mut rest = window.strip_prefix(b"\x04").unwrap_or(window);
    while let Some(job) = rest.strip_prefix(JOB) {
        rest = job;
        while rest.starts_with(b"@PJL") {
            let line = rest.iter().position(|b| *b == b'\n');
            rest = line.and_then(|at| rest.get(at.saturating_add(1)..)).unwrap_or_default();
        }
    }
    rest.starts_with(b"%!")
}

/// Whether a file may be an XPS document: a zip file by its first bytes, and no PDF. Whether there is an XPS document in it
/// the helper finds out.
#[must_use]
pub fn is_xps(bytes: &[u8]) -> bool {
    bytes.starts_with(b"PK\x03\x04") && !is_pdf(bytes)
}

/// Whether a file may be a book: a zip file, and no PDF. A book ought to say in its first bytes that it is one (EPUB 3.3 §4.2.2), and the dispatcher
/// goes by that; one that was packed by hand may not, and the viewer for XPS hands it on. The helper finds out.
#[must_use]
pub fn is_epub(bytes: &[u8]) -> bool {
    is_xps(bytes)
}

/// `--render`: one page as an image file.
fn render_to_file(spec: Spec, bytes: Vec<u8>, args: &Args) -> Result<ExitCode, Ended> {
    let output = args.output.as_deref().filter(|o| **o != *"-").map(PathBuf::from);
    // Pixels a page chose would reach a terminal as raw bytes (escape sequences included):
    // an image goes to stdout only when stdout is not a terminal.
    if output.is_none() && stdout_is_terminal() {
        warn(
            "mainsheet: not writing an image to a terminal; give --output FILE or redirect stdout",
        );
        return Ok(ExitCode::from(2));
    }
    let format = args.format.unwrap_or_else(|| {
        let ppm = output
            .as_deref()
            .and_then(Path::extension)
            .is_some_and(|e| e.eq_ignore_ascii_case("ppm"));
        if ppm { render::ImageFormat::Ppm } else { render::ImageFormat::Png }
    });
    let scale = match (args.size, args.dpi) {
        (Some(size), _) => render::Scale::Size(size),
        (None, dpi) => render::Scale::Dpi(dpi.unwrap_or(150)),
    };
    let page = args.page.unwrap_or(1).saturating_sub(1);
    let request = render::Request { page, scale, format, output: output.clone() };
    let (image, features) = render::run(spec, bytes, &request)?;
    if let Some(note) = describe(&features) {
        warn(&format!("mainsheet: this page: {note}"));
    }
    let written = match &output {
        Some(path) => std::fs::write(path, &image),
        None => write_stdout(&image),
    };
    written.map_err(|e| format!("cannot write the image: {e}"))?;
    Ok(ExitCode::SUCCESS)
}

/// Has the viewer for books show the file in place of this program, with the same options. Comes back only if that cannot be, and says why.
fn hand_on(args: &Args, mut file: File, program: &str) -> Result<std::convert::Infallible, String> {
    use std::io::Seek;
    use std::os::unix::process::CommandExt;
    let said = |e: std::io::Error| format!("cannot hand the file to the viewer for books: {e}");
    // The very file that was read, whatever its name may mean by now. (What comes through a pipe is gone, and nobody gives it that way: the
    // dispatcher opens files.)
    file.rewind().map_err(said)?;
    let mut viewer = std::process::Command::new(beside(program)?);
    viewer.arg("--stdin").arg("--name").arg(display_name(args)).stdin(file);
    let switches = [
        (args.check, "--check"),
        (args.render, "--render"),
        (args.trace, "--trace"),
        (args.exit_after_first_frame, "--exit-after-first-frame"),
    ];
    viewer.args(switches.iter().filter(|(is, _)| *is).map(|(_, name)| name));
    let numbers = [("--dpi", args.dpi), ("--page", args.page), ("--size", args.size)];
    for (name, number) in numbers {
        if let Some(number) = number {
            viewer.arg(name).arg(number.to_string());
        }
    }
    if let Some(format) = args.format {
        let ppm = matches!(format, render::ImageFormat::Ppm);
        viewer.arg("--format").arg(if ppm { "ppm" } else { "png" });
    }
    if let Some(output) = &args.output {
        viewer.arg("--output").arg(output);
    }
    match viewer.exec() {
        why if why.kind() == std::io::ErrorKind::NotFound => Err(Ended::Book.to_string()),
        why => Err(said(why)),
    }
}

/// A format viewer's `main`.
pub fn main(format: Format) -> ExitCode {
    let args: Vec<OsString> = std::env::args_os().skip(1).collect();
    let Some(args) = parse(&args) else {
        warn(&format!(
            "usage: {} [--check [--dpi N] | --render --output FILE|- [--page N] [--dpi N | --size PX] [--format png|ppm]] [--helper PATH] FILE | --stdin [--name NAME]",
            format.program
        ));
        return ExitCode::from(2);
    };
    let (bytes, file) = match read_document(&args) {
        Ok(read) => read,
        Err(e) => {
            warn(&format!("mainsheet: cannot read the file: {e}"));
            return ExitCode::FAILURE;
        }
    };
    let name = display_name(&args);
    if !(format.is_one)(&bytes) {
        if args.check && !args.render {
            say("open: refused: not this format");
            return ExitCode::SUCCESS;
        }
        let article = document::article(format.name);
        warn(&format!("mainsheet: {name} is not {article} {} file", format.name));
        return ExitCode::FAILURE;
    }
    let spec = match helper_program(&args, format) {
        Ok(program) => {
            let runner = format.runner.map(|name| program.with_file_name(name));
            // A page that a program made needs no more than this (docs/plan-postscript.md §5).
            let most = if runner.is_some() { MADE_PAGE_MIB } else { ARENA_MAX_MIB };
            let arena_mib = format.heap_mib.unwrap_or_else(|| arena_mib().min(most));
            Spec {
                format: format.name,
                program,
                runner,
                arena_mib,
                deadlines: Deadlines::default(),
            }
        }
        Err(e) => {
            warn(&format!("mainsheet: cannot find the render helper: {e}"));
            return ExitCode::FAILURE;
        }
    };
    let result = if args.render {
        render_to_file(spec, bytes, &args)
    } else if args.check {
        check::run(spec, bytes, args.dpi.unwrap_or(72))
            .map(|lines| lines.iter().for_each(|l| say(l)))
            .map(|()| ExitCode::SUCCESS)
    } else {
        let options =
            run::Options { trace: args.trace, exit_after_first_frame: args.exit_after_first_frame };
        let asker = beside(ask::PROGRAM).map_err(Ended::Said);
        asker
            .and_then(|asker| run::run(spec, &asker, bytes, &name, options, &warn))
            .map(|()| ExitCode::SUCCESS)
    };
    let why = match result {
        Ok(code) => return code,
        Err(Ended::Said(why)) => why,
        Err(Ended::Book) => {
            // (With a helper that it was told to use it stays with that: so the tests know what it says.)
            let books = format.books.filter(|_| args.helper.is_none());
            let why = match books.map(|program| hand_on(&args, file, program)) {
                Some(Ok(never)) => match never {},
                Some(Err(why)) => why,
                None => Ended::Book.to_string(),
            };
            if args.check {
                // (As with everything else that is refused.)
                say(&format!("open: refused: {why}"));
                return ExitCode::SUCCESS;
            }
            why
        }
    };
    warn(&format!("mainsheet: {why}"));
    ExitCode::FAILURE
}

/// What is said of a page for its features, those first that matter most.
const NOTES: [(&str, &str); 9] = [
    ("text-missing", "text is missing: a fault in the file"),
    ("jpeg-xr", "pictures in JPEG XR, shown as grey boxes"),
    ("image-missing", "pictures that are missing or broken, shown as grey boxes"),
    ("font-substituted", "substitute fonts"),
    ("damaged", "damaged, drawn as far as it could be read"),
    ("exhausted", "stopped at its work allowance"),
    ("formulas", "formulas written in a row"),
    ("letters-missing", "letters that no font has, shown as empty boxes"),
    ("other-versions", "the file has another version of this book too"),
];

/// What a page's features say, for a person: what is not drawn yet, then what was drawn
/// differently (a substitute font) or only in part (a damaged page, or one stopped at its work
/// allowance). `None` when there is nothing to say.
#[must_use]
pub fn describe(features: &[&str]) -> Option<String> {
    let mut parts = Vec::new();
    let missing: Vec<&str> =
        features.iter().copied().filter(|f| !NOTES.iter().any(|(told, _)| told == f)).collect();
    if !missing.is_empty() {
        parts.push(format!("not drawn yet: {}", missing.join(", ")));
    }
    for (feature, note) in NOTES {
        if features.contains(&feature) {
            parts.push(note.to_owned());
        }
    }
    (!parts.is_empty()).then(|| parts.join("; "))
}
