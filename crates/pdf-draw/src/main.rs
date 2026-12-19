//! Test tool (not shipped): renders PDF pages with mainsheet-pdf-interp, as the oracles do, and
//! writes the raster fixtures.
//!
//!   `mainsheet-pdf-draw render DPI[,DPI...] OUT_DIR FILE...`
//!       writes `OUT_DIR/<name>/mainsheet/<dpi>/page-<n>.ppm`, the oracles' layout, and prints one
//!       line per page: name, page number, and the features it used that are not drawn yet
//!       (`-` for none), or the error that stopped it
//!   `mainsheet-pdf-draw check DPI[,DPI...] DIR FILE...`
//!       renders as above into `DIR`, where `tools/oracle-render` put the oracles' renders, and
//!       prints one verdict line per page (see check.rs)
//!   `mainsheet-pdf-draw png IN.ppm OUT.png`
//!       converts a render to PNG, to look at
//!   `mainsheet-pdf-draw fixtures DIR [--check]`
//!       writes the raster fixtures into `DIR`, or with `--check` fails if it differs from them
//!
//! It reads files directly: the sandboxed path is the render helper's, from M3.

mod check;
mod compare;
mod fixtures;
mod png;

use std::io::Write;
use std::process::ExitCode;

use mainsheet_pdf_interp::{Options, RenderError, render_page};
use mainsheet_pdf_syntax::{Document, Limits};

/// The one sanctioned stdout path of this binary.
#[expect(clippy::disallowed_methods, reason = "this tool's one output function")]
fn say(line: &str) {
    let mut out = std::io::stdout().lock();
    let _ignored = writeln!(out, "{line}");
}

#[expect(clippy::disallowed_methods, reason = "a test tool reading files it was given")]
fn read(path: &std::path::Path) -> std::io::Result<Vec<u8>> {
    std::fs::read(path)
}

/// One page's outcome: the document, the page number (0 when the document did not open), and
/// the features it used, or the error that stopped it.
struct Outcome {
    name: String,
    page: usize,
    result: Result<String, String>,
}

fn render(dpis: &[f64], out: &std::path::Path, files: &[String]) -> Result<Vec<Outcome>, String> {
    let mut outcomes = Vec::new();
    for path in files {
        let name = path.rsplit('/').next().unwrap_or(path).to_owned();
        let bytes = read(std::path::Path::new(path)).map_err(|e| format!("{path}: {e}"))?;
        let pages =
            Document::open(&bytes, Limits::default()).and_then(|doc| Ok((doc.pages()?, doc)));
        let (pages, doc) = match pages {
            Ok(found) => found,
            Err(e) => {
                outcomes.push(Outcome { name, page: 0, result: Err(e.to_string()) });
                continue;
            }
        };
        for (i, page) in pages.iter().enumerate() {
            let number = i.saturating_add(1);
            let mut result = Ok(String::new());
            for &dpi in dpis {
                let options = Options { dpi, ..Options::default() };
                let dir = out.join(&name).join("mainsheet").join(format!("{dpi}"));
                std::fs::create_dir_all(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
                match render_page(&doc, page, &options) {
                    Ok(rendered) => {
                        let file = dir.join(format!("page-{number}.ppm"));
                        std::fs::write(&file, rendered.pixmap.to_ppm())
                            .map_err(|e| format!("{}: {e}", file.display()))?;
                        if result.is_ok() {
                            result = Ok(rendered.features.to_string());
                        }
                    }
                    Err(e) => result = Err(e.to_string()),
                }
            }
            outcomes.push(Outcome { name: name.clone(), page: number, result });
        }
    }
    Ok(outcomes)
}

/// Renders `files` into `root`, where the oracles' renders already are, and judges each page.
fn check(dpis: &[f64], root: &std::path::Path, files: &[String]) -> Result<(), String> {
    for outcome in render(dpis, root, files)? {
        let Outcome { name, page, result } = outcome;
        let (verdict, details) = match result {
            // A document no oracle could render either is refused by all.
            Err(e) if page == 0 && !check::any_oracle_succeeded(root, &name) => {
                (check::Verdict::Refused, format!("error: {e}"))
            }
            // Larger than the pixel limit at this resolution: a limit the oracles do not have.
            Err(e) if e == RenderError::TooLarge.to_string() => {
                (check::Verdict::Skip, "too-large".to_owned())
            }
            Err(e) => (check::Verdict::Fail, format!("error: {e}")),
            Ok(features) if features != "-" => (check::Verdict::Skip, features),
            Ok(_) => {
                let mut worst = (check::Verdict::Ok, Vec::new());
                for dpi in dpis {
                    let (v, d) = check::judge(root, &name, page, &format!("{dpi}"));
                    worst.0 = worst.0.max(v);
                    worst.1.push(d);
                }
                (worst.0, worst.1.join("; "))
            }
        };
        say(&format!("{}\t{name}\t{page}\t{details}", verdict.name()));
    }
    Ok(())
}

fn fixtures(dir: &std::path::Path, check: bool) -> Result<(), String> {
    let mut stale = Vec::new();
    for f in fixtures::all() {
        let bytes = fixtures::pdf(&f);
        let path = dir.join(f.name);
        if check {
            if read(&path).ok().as_deref() != Some(bytes.as_slice()) {
                stale.push(f.name);
            }
        } else {
            std::fs::write(&path, bytes).map_err(|e| format!("{}: {e}", path.display()))?;
        }
    }
    if stale.is_empty() {
        Ok(())
    } else {
        Err(format!(
            "fixtures out of date (run mainsheet-pdf-draw fixtures {}): {}",
            dir.display(),
            stale.join(" ")
        ))
    }
}

fn parse_dpis(list: &str) -> Result<Vec<f64>, String> {
    list.split(',')
        .map(|d| d.parse::<f64>().ok().filter(|v| v.is_finite() && *v > 0.0 && *v <= 2400.0))
        .collect::<Option<_>>()
        .ok_or_else(|| format!("bad dpi list: {list}"))
}

fn run(args: &[String]) -> Result<(), String> {
    match args {
        [cmd, dpis, out, files @ ..] if cmd == "render" && !files.is_empty() => {
            let dpis: Vec<f64> = dpis
                .split(',')
                .map(|d| {
                    d.parse::<f64>().ok().filter(|v| v.is_finite() && *v > 0.0 && *v <= 2400.0)
                })
                .collect::<Option<_>>()
                .ok_or_else(|| format!("bad dpi list: {dpis}"))?;
            for o in render(&dpis, std::path::Path::new(out), files)? {
                let shown = o.result.unwrap_or_else(|e| format!("error: {e}"));
                say(&format!("{}\t{}\t{shown}", o.name, o.page));
            }
            Ok(())
        }
        [cmd, dpis, root, files @ ..] if cmd == "check" && !files.is_empty() => {
            check(&parse_dpis(dpis)?, std::path::Path::new(root), files)
        }
        [cmd, ppm, png] if cmd == "png" => {
            let bytes = read(std::path::Path::new(ppm)).map_err(|e| format!("{ppm}: {e}"))?;
            let image =
                compare::Image::from_ppm(&bytes).ok_or_else(|| format!("{ppm}: not a P6 PPM"))?;
            std::fs::write(png, png::encode(image.width, image.height, &image.data))
                .map_err(|e| format!("{png}: {e}"))
        }
        [cmd, dir] if cmd == "fixtures" => fixtures(std::path::Path::new(dir), false),
        [cmd, dir, flag] if cmd == "fixtures" && flag == "--check" => {
            fixtures(std::path::Path::new(dir), true)
        }
        _ => Err(
            "usage: mainsheet-pdf-draw render DPI[,DPI] OUT_DIR FILE... | fixtures DIR [--check]"
                .to_owned(),
        ),
    }
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match run(&args) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            say(&format!("mainsheet-pdf-draw: {e}"));
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    use mainsheet_pdf_interp::{Options, render_page};
    use mainsheet_pdf_syntax::{Document, Limits};

    #[test]
    fn every_fixture_opens_and_renders_with_no_missing_feature() {
        for f in super::fixtures::all() {
            let bytes = super::fixtures::pdf(&f);
            let doc = Document::open(&bytes, Limits::default()).unwrap();
            assert!(!doc.was_repaired(), "{}: the generated table should be exact", f.name);
            let pages = doc.pages().unwrap();
            assert_eq!(pages.len(), 1, "{}", f.name);
            let rendered = render_page(&doc, &pages[0], &Options::default()).unwrap();
            assert_eq!(rendered.features.to_string(), "-", "{}", f.name);
        }
    }

    /// Replays the committed fuzz seeds (fuzz/seeds/render): each renders with nothing missing.
    #[test]
    fn every_render_fuzz_seed_renders() {
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fuzz/seeds/render");
        let mut count = 0;
        for entry in std::fs::read_dir(&dir).unwrap() {
            let path = entry.unwrap().path();
            let data = super::read(&path).unwrap();
            let doc = Document::open(&data, Limits::default()).unwrap();
            for page in doc.pages().unwrap() {
                let rendered = render_page(&doc, &page, &Options::default()).unwrap();
                assert!(rendered.features.is_empty(), "{}: {}", path.display(), rendered.features);
            }
            count += 1;
        }
        assert!(count >= 6, "only {count} seeds in {}", dir.display());
    }

    #[test]
    fn the_committed_fixtures_are_the_generated_ones() {
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../corpus/raster");
        super::fixtures(&dir, true).unwrap();
    }
}
