//! M0 spike: exec to first frame with x11rb (docs/plan.md §7).
//!
//!   ttff-x11-spike launch N   spawns itself N times and reports medians and p90s
//!   ttff-x11-spike child T0   (internal) one run; T0 is the launcher's CLOCK_REALTIME in ns
//!
//! The child connects, creates and maps a 612x792 window (a Letter page at 72 dpi), waits for the
//! window manager to map it and for the first Expose, puts a full frame with PutImage, and waits
//! for a round trip so the server has processed it. It prints the elapsed time at each step from
//! the launcher's clock, which includes fork and exec. Photons need the compositor and the panel
//! on top of this; that calibration comes with the screen-grab probe at M3.

use std::process::Command;
use std::time::{SystemTime, UNIX_EPOCH};

use x11rb::connection::{Connection, RequestConnection};
use x11rb::protocol::Event;
use x11rb::protocol::xproto::{
    ConnectionExt, CreateGCAux, CreateWindowAux, EventMask, ImageFormat, WindowClass,
};

fn now_ns() -> u128 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0)
}

fn child(t0: u128) -> Result<(), Box<dyn std::error::Error>> {
    let ms = |t: u128| (t.saturating_sub(t0)) as f64 / 1e6;
    let t_main = now_ns();
    let (conn, screen_num) = x11rb::connect(None)?;
    let t_conn = now_ns();
    let screen = &conn.setup().roots[screen_num];
    let (w, h) = (612u16, 792u16);
    let win = conn.generate_id()?;
    conn.create_window(
        screen.root_depth,
        win,
        screen.root,
        0,
        0,
        w,
        h,
        0,
        WindowClass::INPUT_OUTPUT,
        0,
        &CreateWindowAux::new().event_mask(EventMask::EXPOSURE | EventMask::STRUCTURE_NOTIFY),
    )?;
    let gc = conn.generate_id()?;
    conn.create_gc(gc, win, &CreateGCAux::new())?;
    conn.map_window(win)?;
    conn.flush()?;
    let (mut mapped, mut exposed, mut t_map) = (false, false, 0);
    for event in std::iter::from_fn(|| conn.wait_for_event().ok()) {
        match event {
            Event::MapNotify(_) => {
                mapped = true;
                t_map = now_ns();
            }
            Event::Expose(e) if e.count == 0 => exposed = true,
            _ => {}
        }
        if mapped && exposed {
            break;
        }
    }
    let t_expose = now_ns();
    // A full frame: white paper with a dark rectangle, 32 bits per pixel (BGRX on a 24-bit root).
    let mut pixels = vec![0xffu8; usize::from(w) * usize::from(h) * 4];
    for y in 100..300usize {
        for x in 100..500usize {
            let i = (y * usize::from(w) + x) * 4;
            pixels[i..i + 3].copy_from_slice(&[40, 40, 40]);
        }
    }
    // PutImage requests are limited in size; send the frame in strips.
    let max = conn.maximum_request_bytes().saturating_sub(64);
    let rows_per = (max / (usize::from(w) * 4)).max(1);
    let mut y = 0usize;
    for _strip in 0..usize::from(h) {
        if y >= usize::from(h) {
            break;
        }
        let rows = rows_per.min(usize::from(h) - y);
        let strip = &pixels[y * usize::from(w) * 4..(y + rows) * usize::from(w) * 4];
        conn.put_image(
            ImageFormat::Z_PIXMAP,
            win,
            gc,
            w,
            rows as u16,
            0,
            y as i16,
            0,
            screen.root_depth,
            strip,
        )?;
        y += rows;
    }
    conn.get_input_focus()?.reply()?;
    let t_frame = now_ns();
    println!(
        "{:.3}\t{:.3}\t{:.3}\t{:.3}\t{:.3}",
        ms(t_main),
        ms(t_conn),
        ms(t_map),
        ms(t_expose),
        ms(t_frame)
    );
    Ok(())
}

fn launch(n: usize) -> Result<(), Box<dyn std::error::Error>> {
    let exe = std::env::current_exe()?;
    let mut rows: Vec<[f64; 5]> = Vec::new();
    for _ in 0..n {
        let t0 = now_ns();
        let out = Command::new(&exe).args(["child", &t0.to_string()]).output()?;
        let line = String::from_utf8(out.stdout)?;
        let v: Vec<f64> = line.trim().split('\t').filter_map(|s| s.parse().ok()).collect();
        if v.len() == 5 {
            rows.push([v[0], v[1], v[2], v[3], v[4]]);
        } else {
            eprintln!("bad run: {line:?} {}", String::from_utf8_lossy(&out.stderr));
        }
        // Let the window manager settle between runs.
        std::thread::park_timeout(std::time::Duration::from_millis(50));
    }
    let names = ["main", "connected", "mapped", "exposed", "frame acked"];
    println!("n={} (ms from the launcher's spawn)", rows.len());
    for (i, name) in names.iter().enumerate() {
        let mut col: Vec<f64> = rows.iter().map(|r| r[i]).collect();
        col.sort_by(f64::total_cmp);
        let q = |p: usize| col.get(col.len() * p / 100).copied().unwrap_or(f64::NAN);
        println!("{name:<12} median {:>7.2}  p90 {:>7.2}", q(50), q(90));
    }
    Ok(())
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.as_slice() {
        [m, t0] if m == "child" => child(t0.parse()?),
        [m, n] if m == "launch" => launch(n.parse()?),
        _ => Err("usage: ttff-x11-spike launch N".into()),
    }
}
