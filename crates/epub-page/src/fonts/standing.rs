//! The fonts that are there for every book (docs/dependencies.md): Liberation in three families of four, and one for what
//! those lack, Chinese, Japanese and Korean above all.

/// In the order of the families below; of each plain, bold, italic, and both.
pub(super) static STANDING: [&[u8]; 13] = [
    include_bytes!("../../../../fonts/liberation/LiberationSerif-Regular.ttf"),
    include_bytes!("../../../../fonts/liberation/LiberationSerif-Bold.ttf"),
    include_bytes!("../../../../fonts/liberation/LiberationSerif-Italic.ttf"),
    include_bytes!("../../../../fonts/liberation/LiberationSerif-BoldItalic.ttf"),
    include_bytes!("../../../../fonts/liberation/LiberationSans-Regular.ttf"),
    include_bytes!("../../../../fonts/liberation/LiberationSans-Bold.ttf"),
    include_bytes!("../../../../fonts/liberation/LiberationSans-Italic.ttf"),
    include_bytes!("../../../../fonts/liberation/LiberationSans-BoldItalic.ttf"),
    include_bytes!("../../../../fonts/liberation/LiberationMono-Regular.ttf"),
    include_bytes!("../../../../fonts/liberation/LiberationMono-Bold.ttf"),
    include_bytes!("../../../../fonts/liberation/LiberationMono-Italic.ttf"),
    include_bytes!("../../../../fonts/liberation/LiberationMono-BoldItalic.ttf"),
    include_bytes!("../../../../fonts/droid/DroidSansFallbackFull.ttf"),
];

/// Where each family begins in [`STANDING`].
pub(super) const SERIF: usize = 0;
pub(super) const SANS: usize = 4;
pub(super) const MONO: usize = 8;
/// The one for all else.
pub(super) const FAR: usize = 12;

/// What the families are called that CSS has names for. (A book's own has no space before its name.)
pub(super) const GENERIC_SERIF: &str = " serif";
pub(super) const GENERIC_SANS: &str = " sans-serif";
pub(super) const GENERIC_MONO: &str = " monospace";

/// The family that stands in for one of this name, in small letters: for those that Liberation was made to replace, width for
/// width, and for the most usual that look like one of its families.
pub(super) fn family(name: &str) -> Option<usize> {
    Some(match name {
        GENERIC_SERIF | "times new roman" | "times" | "liberation serif" => SERIF,
        GENERIC_SANS | "arial" | "helvetica" | "helvetica neue" | "liberation sans" | "verdana"
        | "tahoma" | "trebuchet ms" | "calibri" | "segoe ui" => SANS,
        GENERIC_MONO | "courier new" | "courier" | "liberation mono" | "consolas" | "menlo"
        | "monaco" | "andale mono" => MONO,
        _ => return None,
    })
}
