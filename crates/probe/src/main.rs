//! The screen probe (docs/plan.md §7), after Cartouche's: run it under Xvfb (`tools/xrun`).
//!
//!   mainsheet-probe grab FILE.png                  the screen as it is now
//!   mainsheet-probe pixels X,Y...                  the colour at each place, rrggbb, on a line
//!   mainsheet-probe selection NAME                 the text of a selection: PRIMARY or CLIPBOARD
//!   mainsheet-probe launch N -- PROGRAM ARGS...    time PROGRAM, N times, from spawn to its
//!                                                  final frame on screen
//!
//! `launch` first runs PROGRAM once and lets it settle: the screen then is the reference, and
//! the region that changed is where to look. Each timed run then samples every eighth row of
//! that region as fast as the server answers; the frame is final when at most 0.5% of the
//! sampled pixels differ from the reference by more than 8 in a channel (the Cartouche
//! definition). It reports every run, then the median and 90th percentile.

#[path = "../../pdf-draw/src/png.rs"]
mod png;

use std::io::Write;
use std::process::{Child, Command, ExitCode, Stdio};
use std::time::Duration;

use x11rb::connection::Connection;
use x11rb::protocol::Event;
use x11rb::protocol::xproto::{
    ConnectionExt as _, CreateWindowAux, ImageFormat, Window, WindowClass,
};
use x11rb::rust_connection::RustConnection;

#[expect(clippy::disallowed_types, reason = "the probe measures time; it renders nothing")]
type Clock = std::time::Instant;

// Rows sampled while waiting: every eighth, so each sample costs an eighth of a full grab.
const ROW_STEP: usize = 8;
// A pixel differs when a channel is off by more than this; a frame is final when at most
// FINAL_PER_MILLE thousandths of the sampled pixels differ (0.5%).
const CHANNEL_TOLERANCE: u8 = 8;
const FINAL_PER_MILLE: usize = 5;
// How long the reference run settles; how long a timed run may take to reach final; the pause
// between runs, for the window manager to forget the last window.
const SETTLE: Duration = Duration::from_secs(2);
const GIVE_UP: Duration = Duration::from_secs(10);
const BETWEEN: Duration = Duration::from_millis(300);

#[expect(clippy::disallowed_methods, reason = "the probe's one output function")]
fn say(line: &str) {
    let _ignored = writeln!(std::io::stdout().lock(), "{line}");
}

/// A rectangle of the screen, in pixels.
#[derive(Debug, Clone, Copy)]
struct Region {
    x: i16,
    y: i16,
    width: u16,
    height: u16,
}

struct Screen {
    conn: RustConnection,
    root: Window,
    whole: Region,
}

impl Screen {
    fn open() -> Result<Self, String> {
        let (conn, n) = RustConnection::connect(None).map_err(|e| e.to_string())?;
        let s = conn.setup().roots.get(n).ok_or("no screen")?;
        let whole = Region { x: 0, y: 0, width: s.width_in_pixels, height: s.height_in_pixels };
        let root = s.root;
        Ok(Self { conn, root, whole })
    }

    /// Every `step`th row of `region`, each as BGRX bytes. The requests are sent together and
    /// their replies collected after, so a sample costs one round trip.
    fn rows(&self, region: Region, step: usize) -> Result<Vec<Vec<u8>>, String> {
        let cookies: Vec<_> = (0..region.height)
            .step_by(step)
            .map(|dy| {
                let y = region.y.saturating_add(dy.cast_signed());
                self.conn.get_image(
                    ImageFormat::Z_PIXMAP,
                    self.root,
                    region.x,
                    y,
                    region.width,
                    1,
                    !0,
                )
            })
            .collect();
        let mut rows = Vec::with_capacity(cookies.len());
        for cookie in cookies {
            let image = cookie.map_err(|e| e.to_string())?.reply().map_err(|e| e.to_string())?;
            rows.push(image.data);
        }
        Ok(rows)
    }
}

/// Pixels (BGRX) differing by more than the tolerance, and pixels compared.
fn differ(a: &[Vec<u8>], b: &[Vec<u8>]) -> (usize, usize) {
    let (mut differ, mut total) = (0, 0);
    for (ra, rb) in a.iter().zip(b) {
        for (pa, pb) in ra.as_chunks::<4>().0.iter().zip(rb.as_chunks::<4>().0) {
            total += 1;
            if pa.iter().zip(pb).take(3).any(|(x, y)| x.abs_diff(*y) > CHANNEL_TOLERANCE) {
                differ += 1;
            }
        }
    }
    (differ, total)
}

/// The bounding box of the pixels that differ between two whole-screen grabs.
fn changed(before: &[Vec<u8>], after: &[Vec<u8>]) -> Option<Region> {
    let (mut x0, mut y0, mut x1, mut y1) = (usize::MAX, usize::MAX, 0, 0);
    for (y, (ra, rb)) in before.iter().zip(after).enumerate() {
        for (x, (pa, pb)) in ra.as_chunks::<4>().0.iter().zip(rb.as_chunks::<4>().0).enumerate() {
            if pa != pb {
                (x0, y0, x1, y1) = (x0.min(x), y0.min(y), x1.max(x + 1), y1.max(y + 1));
            }
        }
    }
    if x0 >= x1 {
        return None;
    }
    Some(Region {
        x: i16::try_from(x0).ok()?,
        y: i16::try_from(y0).ok()?,
        width: u16::try_from(x1 - x0).ok()?,
        height: u16::try_from(y1 - y0).ok()?,
    })
}

fn spawn(program: &[String]) -> Result<Child, String> {
    let (exe, args) = program.split_first().ok_or("no program")?;
    Command::new(exe)
        .args(args)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| e.to_string())
}

fn stop(mut child: Child) {
    let _ignored = child.kill();
    let _ignored = child.wait();
}

fn grab(file: &str) -> Result<(), String> {
    let screen = Screen::open()?;
    let rows = screen.rows(screen.whole, 1)?;
    let rgb: Vec<u8> = rows
        .iter()
        .flat_map(|r| r.as_chunks::<4>().0.iter().flat_map(|&[b, g, r, _]| [r, g, b]))
        .collect();
    let (w, h) = (usize::from(screen.whole.width), usize::from(screen.whole.height));
    std::fs::write(file, png::encode(w, h, &rgb)).map_err(|e| e.to_string())
}

/// Asks for the text of the selection `name` as any program does, and prints it.
fn selection(name: &str) -> Result<(), String> {
    let screen = Screen::open()?;
    let conn = &screen.conn;
    let failed = |e: x11rb::errors::ReplyOrIdError| e.to_string();
    let ask = || -> Result<Option<String>, x11rb::errors::ReplyOrIdError> {
        let atom = |name: &str| Ok(conn.intern_atom(false, name.as_bytes())?.reply()?.atom);
        let atom = |name| atom(name).map_err(|e: x11rb::errors::ReplyError| e);
        let (selection, text) = (atom(name)?, atom("UTF8_STRING")?);
        let window = conn.generate_id()?;
        let (copy, only) = (x11rb::COPY_FROM_PARENT, WindowClass::INPUT_ONLY);
        let none = CreateWindowAux::new();
        conn.create_window(0, window, screen.root, 0, 0, 1, 1, 0, only, copy, &none)?;
        conn.convert_selection(window, selection, text, text, x11rb::CURRENT_TIME)?;
        conn.flush()?;
        loop {
            if let Event::SelectionNotify(answer) = conn.wait_for_event()? {
                if answer.property == x11rb::NONE {
                    return Ok(None);
                }
                let all = u32::MAX / 4;
                let got = conn.get_property(false, window, text, text, 0, all)?.reply()?;
                return Ok(Some(String::from_utf8_lossy(&got.value).into_owned()));
            }
        }
    };
    let text = ask().map_err(failed)?.ok_or_else(|| format!("nobody has text in {name}"))?;
    say(&text);
    Ok(())
}

fn pixels(places: &[&str]) -> Result<(), String> {
    let screen = Screen::open()?;
    let rows = screen.rows(screen.whole, 1)?;
    let colours: Result<Vec<String>, String> = places
        .iter()
        .map(|place| {
            let (across, down) =
                place.split_once(',').ok_or_else(|| format!("not X,Y: {place}"))?;
            let number = |v: &str| v.parse::<usize>().map_err(|e| format!("{place}: {e}"));
            let (across, down) = (number(across)?, number(down)?);
            let row = rows.get(down).map(|r| r.as_chunks::<4>().0);
            let [b, g, r, _] =
                row.and_then(|r| r.get(across)).ok_or_else(|| format!("no {place}"))?;
            Ok(format!("{r:02x}{g:02x}{b:02x}"))
        })
        .collect();
    say(&colours?.join(" "));
    Ok(())
}

fn launch(n: usize, program: &[String]) -> Result<(), String> {
    let screen = Screen::open()?;
    let blank = screen.rows(screen.whole, 1)?;
    let child = spawn(program)?;
    std::thread::sleep(SETTLE);
    let settled = screen.rows(screen.whole, 1)?;
    let region = changed(&blank, &settled).ok_or("the program changed nothing on screen")?;
    let reference = screen.rows(region, ROW_STEP)?;
    stop(child);
    say(&format!("region {}x{} at {},{}", region.width, region.height, region.x, region.y));
    let mut times = Vec::new();
    for run in 0..n {
        std::thread::sleep(BETWEEN);
        let start = Clock::now();
        let child = spawn(program)?;
        let mut samples = 0usize;
        let took = loop {
            let rows = screen.rows(region, ROW_STEP)?;
            samples += 1;
            let (d, total) = differ(&rows, &reference);
            if total > 0 && d * 1000 <= total * FINAL_PER_MILLE {
                break Some(start.elapsed());
            }
            if start.elapsed() > GIVE_UP {
                break None;
            }
        };
        stop(child);
        let Some(t) = took else {
            say(&format!("run {run}: not final within {GIVE_UP:?}"));
            continue;
        };
        let ms = t.as_secs_f64() * 1000.0;
        say(&format!("run {run}: final at {ms:.1} ms after {samples} samples"));
        times.push(ms);
    }
    times.sort_by(f64::total_cmp);
    let at = |q: usize| times.get(times.len() * q / 100).copied().unwrap_or(f64::NAN);
    say(&format!("n={} final: median {:.1} ms, p90 {:.1} ms", times.len(), at(50), at(90)));
    Ok(())
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let result = match args.iter().map(String::as_str).collect::<Vec<_>>().as_slice() {
        ["grab", file] => grab(file),
        ["selection", name] => selection(name),
        ["pixels", places @ ..] if !places.is_empty() => pixels(places),
        ["launch", n, "--", ..] => match n.parse() {
            Ok(n) => launch(n, args.get(3..).unwrap_or_default()),
            Err(e) => Err(e.to_string()),
        },
        _ => Err(
            "usage: mainsheet-probe grab FILE.png | pixels X,Y... | selection NAME | launch N -- PROGRAM ARGS..."
                .to_owned(),
        ),
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            say(&format!("probe: {e}"));
            ExitCode::FAILURE
        }
    }
}
