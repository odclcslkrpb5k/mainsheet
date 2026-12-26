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
//!   `mainsheet-pdf-draw jpx REDUCE OUT_DIR FILE...`
//!       decodes JPEG 2000 files, both sides halved REDUCE times, into
//!       `OUT_DIR/<name>.<component>`: a line of width, height, precision and sign, then the
//!       samples, two bytes each, the low one first; and prints one line per file
//!
//! It reads files directly: the sandboxed path is the render helper's, from M3.

mod check;
mod compare;
mod fixtures;
mod image_fixtures;
mod png;
mod subset;

use std::io::Write;
use std::process::ExitCode;

use mainsheet_pdf_interp::{Feature, Features, Options, RenderError, render_page};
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

/// Decodes JPEG 2000 files by themselves, for tools/jpx-check.
fn jpx(reduce: &str, out: &std::path::Path, files: &[String]) -> Result<(), String> {
    let reduce = reduce.parse::<u8>().map_err(|e| e.to_string())?;
    // Far above what any file of the conformance suite needs.
    let limits =
        mainsheet_jpx::Limits { max_samples: 1 << 30, max_bytes: 1 << 32, max_work: 1 << 40 };
    for path in files {
        let name = path.rsplit('/').next().unwrap_or(path);
        let data = read(std::path::Path::new(path)).map_err(|e| format!("{path}: {e}"))?;
        let mut work = 0;
        let image = match mainsheet_jpx::decode_metered(&data, reduce, limits, &mut work) {
            Ok(image) => image,
            Err(e) => {
                say(&format!("{name}\terror\t{e}"));
                continue;
            }
        };
        for (n, c) in image.components.iter().enumerate() {
            let sign = if c.signed { '-' } else { '+' };
            let mut bytes =
                format!("{} {} {} {sign}\n", c.width, c.height, c.precision).into_bytes();
            bytes.extend(c.samples.iter().flat_map(|s| s.to_le_bytes()));
            let to = out.join(format!("{name}.{n}"));
            std::fs::write(&to, bytes).map_err(|e| format!("{}: {e}", to.display()))?;
        }
        let whole = if image.complete { "complete" } else { "damaged" };
        say(&format!(
            "{name}\t{whole}\t{}x{}\t{} components\t{:?}\t{work} work",
            image.width,
            image.height,
            image.components.len(),
            image.colour,
        ));
    }
    Ok(())
}

/// What a document without pages comes to: it still gets a line, so none goes missing unseen.
const NO_PAGES: &str = "no pages";

/// One page's outcome: the document, the page number (0 when the document did not open), and
/// the features it used, or the error that stopped it.
struct Outcome {
    name: String,
    page: usize,
    result: Result<Features, String>,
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
        if pages.is_empty() {
            outcomes.push(Outcome { name: name.clone(), page: 0, result: Err(NO_PAGES.into()) });
        }
        for (i, page) in pages.iter().enumerate() {
            let number = i.saturating_add(1);
            let mut result = Ok(Features::default());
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
                            result = Ok(rendered.features);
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
            // Opened, and empty (an encrypted document, say), where no oracle opened it at all.
            Err(e) if e == NO_PAGES && !check::any_oracle_succeeded(root, &name) => {
                (check::Verdict::Unjudged, e)
            }
            // A document no oracle could render either is refused by all.
            Err(e) if page == 0 && !check::any_oracle_succeeded(root, &name) => {
                (check::Verdict::Refused, format!("error: {e}"))
            }
            // Larger than the pixel limit at this resolution: a limit the oracles do not have.
            Err(e) if e == RenderError::TooLarge.to_string() => {
                (check::Verdict::Skip, "too-large".to_owned())
            }
            Err(e) => (check::Verdict::Fail, format!("error: {e}")),
            // Stand-in fonts are PDFium's own, so a page with them is judged; MuPDF's are others.
            Ok(features) if features.iter().any(|f| f != Feature::FontSubstituted) => {
                (check::Verdict::Skip, features.to_string())
            }
            Ok(features) => {
                let mut worst = (check::Verdict::Ok, Vec::new());
                if !features.is_empty() {
                    worst.1.push(features.to_string());
                }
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

/// FNV-1a's 64-bit offset basis: the hash it starts from. The FNV authors made it by hashing
/// their own signature, `chongo <Landon Curt Noll> /\../\`, with FNV-0 (which starts from
/// zero), so that no hash begins at a value someone picked to look random. Any non-zero start
/// would work as well; this one is the standard, so these hashes match every other FNV-1a.
const FNV_OFFSET_BASIS: u64 = 0xcbf2_9ce4_8422_2325;

/// FNV-1a's 64-bit prime, 2^40 + 2^8 + 0xb3. By the FNV definition it is the smallest prime of
/// the form 256^5 + 2^8 + b with 0 < b < 2^8, four or five one-bits in b, and
/// p mod (2^40 − 2^24 − 1) > 2^24 + 2^8 + 2^7. Few set bits keep the multiply cheap while it
/// still carries each byte up through the high bits of the word.
const FNV_PRIME: u64 = 0x0100_0000_01b3;

/// FNV-1a, 64 bits (Fowler, Noll and Vo; IETF draft-eastlake-fnv): for each byte, xor it in,
/// then multiply by the prime. Not cryptographic, and it need not be: it only has to notice a
/// change in a render, and it needs no dependency.
fn fnv1a(data: &[u8]) -> u64 {
    data.iter().fold(FNV_OFFSET_BASIS, |h, &b| (h ^ u64::from(b)).wrapping_mul(FNV_PRIME))
}

/// The pinned renders: one line per fixture and resolution, the hash of our pixels. When a
/// change moves pixels on purpose, tools/raster-check is what proves the new ones still match
/// the oracles; then `fixtures DIR` writes the new hashes.
fn render_hashes() -> Result<String, String> {
    let mut out = String::from(
        "# Hashes (FNV-1a 64) of mainsheet-pdf-draw's renders of the fixtures, pinned by a test.\n\
         # Regenerate with: ./dev cargo run -p mainsheet-pdf-draw -- fixtures corpus/raster\n\
         # after tools/raster-check shows the new renders still match the oracles.\n",
    );
    for f in fixtures::all() {
        let bytes = fixtures::pdf(&f);
        let doc =
            Document::open(&bytes, Limits::default()).map_err(|e| format!("{}: {e}", f.name))?;
        for page in doc.pages().map_err(|e| format!("{}: {e}", f.name))? {
            for dpi in [72.0, 150.0] {
                let options = Options { dpi, ..Options::default() };
                let r =
                    render_page(&doc, &page, &options).map_err(|e| format!("{}: {e}", f.name))?;
                let line = format!("{} {dpi} {:016x}\n", f.name, fnv1a(r.pixmap.data()));
                out.push_str(&line);
            }
        }
    }
    Ok(out)
}

fn fixtures(dir: &std::path::Path, check: bool) -> Result<(), String> {
    let mut stale = Vec::new();
    let hashes = dir.join("renders.txt");
    let mut files: Vec<(std::path::PathBuf, Vec<u8>, &str)> = fixtures::all()
        .into_iter()
        .map(|f| (dir.join(f.name), fixtures::pdf(&f), f.name))
        .collect();
    files.push((hashes, render_hashes()?.into_bytes(), "renders.txt"));
    for (path, bytes, name) in files {
        if check {
            if read(&path).ok().as_deref() != Some(bytes.as_slice()) {
                stale.push(name);
            }
        } else {
            std::fs::write(&path, bytes).map_err(|e| format!("{}: {e}", path.display()))?;
        }
    }
    if stale.is_empty() {
        Ok(())
    } else {
        Err(format!(
            "fixtures or their renders changed (if on purpose, run tools/raster-check, then \
             mainsheet-pdf-draw fixtures {}): {}",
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
                let shown = o.result.map_or_else(|e| format!("error: {e}"), |f| f.to_string());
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
        [cmd, reduce, out, files @ ..] if cmd == "jpx" => {
            jpx(reduce, std::path::Path::new(out), files)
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
            // The truncated JPEG is damaged on purpose, and says so; the fields are set in fonts that no
            // document brings, as most are. Nothing else is missing.
            let expected = match f.name {
                "images-jpeg-truncated.pdf" => "damaged",
                "fields.pdf" => "font-substituted",
                _ => "-",
            };
            assert_eq!(rendered.features.to_string(), expected, "{}", f.name);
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
    fn the_fixtures_and_their_renders_are_as_committed() {
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../corpus/raster");
        super::fixtures(&dir, true).unwrap();
    }
}
