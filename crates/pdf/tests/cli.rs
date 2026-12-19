//! The viewer program as it is run: its arguments, its exit status, and what `--check` and
//! `--render` write, with the real confined helper found beside it (as a release installs them).
#![expect(
    clippy::disallowed_methods,
    clippy::unwrap_used,
    clippy::indexing_slicing,
    clippy::as_conversions,
    reason = "a test reads fixtures and decodes images: any failure is the test's"
)]

use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

const VIEWER: &str = env!("CARGO_BIN_EXE_mainsheet-pdf");

fn fixture(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../corpus/raster").join(name)
}

/// Runs the viewer with `args`; the helper must have been built beside it.
fn run(args: &[&str]) -> Output {
    let helper = Path::new(VIEWER).with_file_name("mainsheet-pdf-render");
    assert!(helper.exists(), "build the workspace first: no helper at {}", helper.display());
    Command::new(VIEWER).args(args).stdin(Stdio::null()).output().unwrap()
}

fn stdout(o: &Output) -> String {
    String::from_utf8_lossy(&o.stdout).into_owned()
}

fn stderr(o: &Output) -> String {
    String::from_utf8_lossy(&o.stderr).into_owned()
}

/// A temporary directory for one test's outputs.
fn scratch(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("mainsheet-cli-{}-{name}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// A PNG's width and height, and its RGB pixels (decoded independently, CRCs checked).
fn png(bytes: &[u8]) -> (u32, u32, Vec<u8>) {
    assert_eq!(&bytes[..8], b"\x89PNG\r\n\x1a\n");
    let (mut at, mut size, mut idat) = (8, (0, 0), Vec::new());
    while at < bytes.len() {
        let len = u32::from_be_bytes(bytes[at..at + 4].try_into().unwrap()) as usize;
        let kind_and_data = &bytes[at + 4..at + 8 + len];
        let crc = u32::from_be_bytes(bytes[at + 8 + len..at + 12 + len].try_into().unwrap());
        assert_eq!(crc, crc32(kind_and_data), "chunk CRC");
        let data = &kind_and_data[4..];
        match &kind_and_data[..4] {
            b"IHDR" => {
                size = (
                    u32::from_be_bytes(data[..4].try_into().unwrap()),
                    u32::from_be_bytes(data[4..8].try_into().unwrap()),
                );
            }
            b"IDAT" => idat.extend_from_slice(data),
            _ => {}
        }
        at += 12 + len;
    }
    let raw = miniz_oxide::inflate::decompress_to_vec_zlib(&idat).unwrap();
    let rgb = raw.chunks(size.0 as usize * 3 + 1).flat_map(|r| r[1..].to_vec()).collect();
    (size.0, size.1, rgb)
}

/// CRC-32 by the bit, as the PNG specification's sample code: independent of ours.
fn crc32(data: &[u8]) -> u32 {
    let mut c = 0xffff_ffffu32;
    for &b in data {
        c ^= u32::from(b);
        for _ in 0..8 {
            c = if c & 1 != 0 { 0xedb8_8320 ^ (c >> 1) } else { c >> 1 };
        }
    }
    c ^ 0xffff_ffff
}

#[test]
fn bad_arguments_are_refused_with_usage() {
    let caps = fixture("caps.pdf");
    let caps = caps.to_str().unwrap();
    for args in [
        vec![],
        vec!["--render", caps],
        vec!["--render", "--output", "x.png", "--size", "10", "--dpi", "10", caps],
        vec!["--render", "--output", "x.png", "--format", "gif", caps],
        vec!["--render", "--output", "x.png", "--page", "0", caps],
        vec!["--page", "1", caps],
        vec!["--check", "--render", "--output", "x.png", caps],
        vec!["--frobnicate", caps],
        vec![caps, caps],
        vec![caps, "--", caps],
        vec!["--stdin", caps],
        vec!["--frobnicate"],
        vec!["--size", "10", caps],
        vec!["--format", "png", caps],
        vec!["--output", "x.png", caps],
    ] {
        let o = run(&args);
        assert_eq!(o.status.code(), Some(2), "{args:?}: {}", stderr(&o));
        assert!(stderr(&o).starts_with("usage: mainsheet-pdf"), "{args:?}");
    }
}

#[test]
fn a_file_that_is_not_a_pdf_is_refused() {
    let toml = Path::new(env!("CARGO_MANIFEST_DIR")).join("Cargo.toml");
    let o = run(&[toml.to_str().unwrap()]);
    assert_eq!(o.status.code(), Some(1));
    assert_eq!(stderr(&o), "mainsheet: Cargo.toml is not a PDF file\n");
    let o = run(&["--check", toml.to_str().unwrap()]);
    assert_eq!(
        (o.status.code(), stdout(&o)),
        (Some(0), "open: refused: not this format\n".to_owned())
    );
    let o = run(&["--check", "/nonexistent/x.pdf"]);
    assert_eq!(o.status.code(), Some(1));
    assert!(stderr(&o).starts_with("mainsheet: cannot read the file"));
}

#[test]
fn the_name_shown_is_made_safe() {
    let toml = Path::new(env!("CARGO_MANIFEST_DIR")).join("Cargo.toml");
    let o = Command::new(VIEWER)
        .args(["--stdin", "--name", "../evil\u{202e}fdp.exe\n.pdf"])
        .stdin(std::fs::File::open(toml).unwrap())
        .output()
        .unwrap();
    assert_eq!(stderr(&o), "mainsheet: evilfdp.exe.pdf is not a PDF file\n");
}

#[test]
fn check_reports_every_page_from_a_file_or_stdin() {
    let o = run(&["--check", fixture("caps.pdf").to_str().unwrap()]);
    assert_eq!(o.status.code(), Some(0));
    assert_eq!(
        stdout(&o),
        "open: 1 pages\npage 1: ok 200x200\nsummary: 1 ok, 0 failed, 0 poisoned, 0 not checked, 0 respawns\n"
    );
    let o = Command::new(VIEWER)
        .args(["--check", "--dpi", "144", "--stdin"])
        .stdin(std::fs::File::open(fixture("caps.pdf")).unwrap())
        .output()
        .unwrap();
    assert!(stdout(&o).contains("page 1: ok 400x400"), "{}", stdout(&o));
}

#[test]
fn render_writes_a_png_of_the_asked_size() {
    let dir = scratch("png");
    let out = dir.join("thumb.png");
    let o = run(&[
        "--render",
        "--size",
        "100",
        "--output",
        out.to_str().unwrap(),
        "--",
        fixture("caps.pdf").to_str().unwrap(),
    ]);
    assert_eq!(o.status.code(), Some(0), "{}", stderr(&o));
    let (w, h, rgb) = png(&std::fs::read(&out).unwrap());
    assert_eq!((w, h), (100, 100));
    assert_eq!(rgb.len(), 100 * 100 * 3);
    // A landscape page: the longer side is the asked size.
    let wide = dir.join("wide.png");
    let o = run(&[
        "--render",
        "--size",
        "300",
        "--output",
        wide.to_str().unwrap(),
        fixture("rotate-90.pdf").to_str().unwrap(),
    ]);
    assert_eq!(o.status.code(), Some(0), "{}", stderr(&o));
    let (w, h, _) = png(&std::fs::read(&wide).unwrap());
    assert_eq!(w.max(h), 300, "{w}x{h}");
    // At a resolution: 200 points at 144 dpi.
    let o =
        run(&["--render", "--dpi", "144", "--output", "-", fixture("caps.pdf").to_str().unwrap()]);
    assert_eq!(png(&o.stdout).0, 400);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn render_writes_ppm_by_extension_or_by_request() {
    let dir = scratch("ppm");
    let out = dir.join("page.ppm");
    let o = run(&[
        "--render",
        "--dpi",
        "36",
        "--output",
        out.to_str().unwrap(),
        fixture("caps.pdf").to_str().unwrap(),
    ]);
    assert_eq!(o.status.code(), Some(0), "{}", stderr(&o));
    let ppm = std::fs::read(&out).unwrap();
    assert!(ppm.starts_with(b"P6\n100 100\n255\n"));
    assert_eq!(ppm.len(), b"P6\n100 100\n255\n".len() + 100 * 100 * 3);
    let o = run(&[
        "--render",
        "--dpi",
        "36",
        "--format",
        "ppm",
        "--output",
        "-",
        fixture("caps.pdf").to_str().unwrap(),
    ]);
    assert_eq!(o.stdout, ppm, "the same image on stdout");
    let o = run(&[
        "--render",
        "--dpi",
        "36",
        "--format",
        "png",
        "--output",
        "-",
        fixture("caps.pdf").to_str().unwrap(),
    ]);
    assert!(o.stdout.starts_with(b"\x89PNG"));
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn render_reports_what_it_cannot_do() {
    let o =
        run(&["--render", "--page", "2", "--output", "-", fixture("caps.pdf").to_str().unwrap()]);
    assert_eq!(o.status.code(), Some(1));
    assert_eq!(stderr(&o), "mainsheet: there is no page 2: the document has 1\n");
    assert_eq!(o.stdout.len(), 0, "nothing on stdout");
    let o = run(&[
        "--render",
        "--output",
        "/nonexistent/dir/x.png",
        fixture("caps.pdf").to_str().unwrap(),
    ]);
    assert_eq!(o.status.code(), Some(1));
    assert!(stderr(&o).starts_with("mainsheet: cannot write the image"), "{}", stderr(&o));
}

#[test]
fn the_gate_and_test_switches_are_accepted() {
    let caps = fixture("caps.pdf");
    let o = run(&["--trace", "--exit-after-first-frame", "--check", caps.to_str().unwrap()]);
    assert_eq!(o.status.code(), Some(0), "{}", stderr(&o));
    // --helper names the helper: one that does not exist cannot start.
    let o = run(&["--check", "--helper", "/nonexistent/helper", caps.to_str().unwrap()]);
    assert_eq!(o.status.code(), Some(0));
    assert!(
        stdout(&o).starts_with("open: failed: the render helper could not start"),
        "{}",
        stdout(&o)
    );
}

#[test]
fn the_helper_gets_room_for_a_large_render() {
    // 200 points at 300 dpi: 834 × 834 pixels, megabytes of pixmap in the helper's arena.
    let o =
        run(&["--render", "--dpi", "300", "--output", "-", fixture("caps.pdf").to_str().unwrap()]);
    assert_eq!(o.status.code(), Some(0), "{}", stderr(&o));
    assert_eq!(png(&o.stdout).0, 834);
}

#[test]
fn an_image_is_never_written_to_a_terminal() {
    // `script` gives the viewer a pseudo-terminal for its stdout.
    let helper = Path::new(VIEWER).with_file_name("mainsheet-pdf-render");
    assert!(helper.exists());
    let command = format!("{VIEWER} --render --output - {}", fixture("caps.pdf").display());
    let o = Command::new("script").args(["-qec", &command, "/dev/null"]).output().unwrap();
    let said = String::from_utf8_lossy(&o.stdout);
    assert_eq!(o.status.code(), Some(2), "{said}");
    assert!(said.contains("not writing an image to a terminal"), "{said}");
    assert!(!said.contains("PNG"), "no image bytes reached the terminal");
}
