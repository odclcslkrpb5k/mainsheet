# shellcheck shell=bash
# shellcheck disable=SC2329 # prove-checks calls each function by its name
# The planted bugs: one function each, run at the top of a copy of the tree. tools/plants.txt says
# which gate step must catch each, and why.

# --- structure -----------------------------------------------------------------------------
# Necessary unsafe, not an empty block: an empty `unsafe {}` fails through unused_unsafe whether
# or not the policy holds, so it proves nothing (Rust appendix).
plant_unsafe_call() {
  printf '\n/// # Safety\n/// None.\npub unsafe fn raw() {}\npub fn planted() {\n    // SAFETY: none needed.\n    unsafe { raw() }\n}\n' \
    >> crates/ipc/src/lib.rs
}
plant_constant_unexplained() {
  printf '\npub const PLANTED_SEED: u64 = 0x9e37_79b9_7f4a_7c15;\n' >> crates/bytes/src/lib.rs
}
plant_constant_unexplained_in_a_test() {
  printf '\nconst PLANTED_LIMIT: usize = 4096;\n' >> crates/bytes/tests/reader.rs
}
plant_unreviewed_tool_revision() {
  sed -i -E 's/^(ARG PARANOID_TOOLS_REV=).*/\10123456789abcdef0123456789abcdef01234567/' Dockerfile
}
plant_render_crate_not_listed_for_panics() {
  # One whose name has a digit: a pattern of letters alone passed over it.
  sed -i '/^mainsheet-jbig2$/d' tools/panic-crates.txt
}
plant_predictor_copy_infallible() {
  # In debug builds only, as the tests run: a release build would first show in the panic sites.
  sed -i '/hundreds of megabytes/,/^        }$/ s/^        if out\.try_reserve_exact(data\.len())\.is_err() {$/        if cfg!(debug_assertions) {\n            out.reserve_exact(data.len());\n        } else if out.try_reserve_exact(data.len()).is_err() {/' crates/filters/src/predictor.rs
}
plant_infallible_allocation() {
  # In a release build only, in a decoder, sized by the file: what a tiny JPEG once did.
  sed -i 's/^                let mut data = image\.data;$/&\n                if cfg!(not(debug_assertions)) {\n                    data.append(\&mut vec![0u8; image.stride]);\n                }/' crates/filters/src/fax.rs
}
plant_unsafe_exception() {
  printf '\n#[expect(unsafe_code, reason = "planted")]\npub fn planted() {}\n' >> crates/viewer/src/address.rs
}
plant_no_panic_block_weakened() {
  sed -i '/^    clippy::arithmetic_side_effects,$/d' crates/bytes/src/lib.rs
}
plant_crate_without_workspace_lints() {
  mkdir -p crates/planted/src
  printf '[package]\nname = "planted"\nversion = "0.0.0"\nedition = "2024"\npublish = false\n' \
    > crates/planted/Cargo.toml
  printf 'pub fn planted() {}\n' > crates/planted/src/lib.rs
}
plant_crate_not_in_default_members() {
  sed -i '/^    "crates\/bytes",$/d' Cargo.toml
}
plant_member_profile() {
  printf '\n[profile.release]\noverflow-checks = false\n' >> crates/bytes/Cargo.toml
}
plant_inexact_pin() {
  sed -i 's/^proptest = { version = "=1.12.0"/proptest = { version = "1.12.0"/' Cargo.toml
}
plant_member_own_version() {
  sed -i 's/^proptest.workspace = true$/proptest = "1"/' crates/bytes/Cargo.toml
}
# proptest is in the lockfile as bytes' dev-dependency; as a normal one it would ship.
plant_runtime_dependency() {
  sed -i 's/^\[dev-dependencies\]$/[dependencies]/' crates/bytes/Cargo.toml
}
plant_expired_waiver() {
  sed -i 's/^ignore = \[\]$/ignore = [\n    { id = "RUSTSEC-2020-0071", reason = "expires 2020-01-01: planted" },\n]/' deny.toml
}
plant_lockfile_drift() {
  sed -i 's/^proptest = { version = "=1.12.0"/proptest = { version = "=1.11.0"/' Cargo.toml
}

# --- text and scripts ----------------------------------------------------------------------
plant_hidden_character() {
  printf '\n// planted\xe2\x80\x8b here\n' >> crates/bytes/src/lib.rs
}
plant_nul_in_source() {
  printf '\n// planted\0 here\n' >> crates/bytes/src/lib.rs
}
# Spelled in two parts here, so this file does not itself hold the shape the scan looks for.
plant_private_key_committed() {
  printf -- '-----BEGIN OPENSSH %s KEY-----\nb3BlbnNzaC1rZXktdjEAAAAA\n' PRIVATE > docs/planted-key.txt
}
plant_unquoted_shell_variable() {
  printf '\nplanted() { ls %s1; }\n' '$' >> tools/wait-for
}
plant_script_not_executable() {
  chmod -x tools/wait-for
}
# The hook's bypass pattern made to match nothing; the script stays shellcheck-clean.
plant_push_guard_allows_no_verify() {
  sed -i "s/^no_verify=.*/no_verify='^planted-never-matches\$'/" .claude/hooks/guard-push
}

plant_push_guard_allows_force() {
  sed -i "s/^rewrite=.*/rewrite='^planted-never-matches\$'/" .claude/hooks/guard-push
}

# --- format and lints ----------------------------------------------------------------------
plant_unformatted() {
  printf '\npub fn   planted( ) {}\n' >> crates/bytes/src/lib.rs
}
plant_indexing_in_bytes() {
  printf '\n#[must_use]\npub fn planted(v: &[u32]) -> u32 {\n    v[0]\n}\n' >> crates/bytes/src/lib.rs
}
# Two unbounded operands: clippy knows `u32::from(byte) + 1` cannot overflow and lets it pass.
plant_arithmetic_in_bytes() {
  printf '\n#[must_use]\npub fn planted(a: u32, b: u32) -> u32 {\n    a + b\n}\n' >> crates/bytes/src/lib.rs
}
plant_unwrap_in_viewer() {
  printf '\n#[must_use]\npub fn planted(v: Option<u32>) -> u32 {\n    v.unwrap()\n}\n' >> crates/viewer/src/address.rs
}
plant_hashmap_in_bytes() {
  printf '\n#[must_use]\npub fn planted() -> usize {\n    std::collections::HashMap::<u8, u8>::new().len()\n}\n' >> crates/bytes/src/lib.rs
}
plant_println_in_viewer() {
  printf '\npub fn planted() {\n    println!("planted");\n}\n' >> crates/viewer/src/address.rs
}
plant_misspelled_lint() {
  sed -i 's/^dbg_macro = "deny"$/dbg_macroo = "deny"/' Cargo.toml
}
plant_lint_without_canary() {
  sed -i 's/^dbg_macro = "deny"$/dbg_macro = "deny"\nmem_forget = "deny"/' Cargo.toml
}
plant_lint_group_without_priority() {
  sed -i 's/^pedantic = { level = "deny", priority = -1 }$/pedantic = "deny"/' Cargo.toml
}

# --- dependencies --------------------------------------------------------------------------
# option-ext is MPL-2.0, not allowed. A plain `cargo deny check licenses` passes it as a
# dev-dependency (cargo-deny 0.20.2); the whole-graph check must refuse it.
plant_disallowed_license_in_dev_dependency() {
  sed -i 's/^proptest = { version = "=1.12.0", default-features = false, features = \["std"\] }$/&\noption-ext = "=0.2.0"/' Cargo.toml
  sed -i 's/^proptest.workspace = true$/proptest.workspace = true\noption-ext.workspace = true/' crates/bytes/Cargo.toml
  cargo generate-lockfile --quiet
}
# time 0.1.45 carries RUSTSEC-2020-0071.
plant_advisory_in_dev_dependency() {
  sed -i 's/^proptest = { version = "=1.12.0", default-features = false, features = \["std"\] }$/&\ntime = "=0.1.45"/' Cargo.toml
  sed -i 's/^proptest.workspace = true$/proptest.workspace = true\ntime.workspace = true/' crates/bytes/Cargo.toml
  cargo generate-lockfile --quiet
}
plant_stale_third_party_notices() {
  printf '\nplanted\n' >> THIRD-PARTY-NOTICES.md
}

# --- behaviour -----------------------------------------------------------------------------
plant_failing_test() {
  printf '\n#[test]\nfn planted() {\n    assert_eq!(1, 2, "planted");\n}\n' >> crates/bytes/tests/reader.rs
}
plant_deleted_test() {
  perl -0pi -e 's/\n#\[test\]\nfn u32_both_endians\(\) \{.*?\n\}\n//s' crates/bytes/tests/reader.rs
}
plant_take_reads_one_short() {
  # In debug builds only, as the tests run: a release build would first show in the panic sites.
  sed -i 's/^            \.split_at_checked(count)$/            .split_at_checked(count.saturating_sub(usize::from(cfg!(debug_assertions))))/' crates/bytes/src/lib.rs
}
# --- M1: codecs and PDF structure ------------------------------------------------------------
# Inflate's own plants moved to paranoid-codecs with it (2026-12-20); this one checks that
# Mainsheet passes PDF's EarlyChange through.
plant_codec_threads_enabled() {
  sed -i 's/^paranoid-jpeg\.workspace = true$/paranoid-jpeg = { workspace = true, features = ["threads"] }/' crates/pdf-interp/Cargo.toml
}
plant_flate_blocks_uncharged() {
  sed -i 's/^            let out = paranoid_inflate::zlib_metered(input, limit, max_work, work);$/            let out = paranoid_inflate::zlib_metered(input, limit, !0, \&mut (max_work \& *work));/' crates/filters/src/lib.rs
}
plant_function_sample_step_lost() {
  # A sampled function takes the sample at the encoded index without the step towards the next.
  sed -i 's/^                    value += (e - f32_from(ix)) \* (sample2 - f32_from(sample));$/                    value += (e.floor() - f32_from(ix)) * (sample2 - f32_from(sample));/' crates/color/src/function.rs
}
plant_function_sub_reversed() {
  sed -i 's/^                    Binary::Sub => a - b,$/                    Binary::Sub => b - a,/' crates/color/src/function.rs
}
plant_tint_fill_uncharged() {
  # Setting a fill colour through a tint transform is not charged for the transform.
  sed -i 's/^                self\.budget\.spend(self\.gs\.fill\.space\.convert_cost())?;$/                self.budget.spend(self.gs.fill.space.convert_cost() \/ 1_000_000_000)?;/' crates/pdf-interp/src/interp.rs
}
plant_tint_samples_uncharged() {
  sed -i 's/^        let cost = sample_cost(&table, &alpha, comps, space\.convert_cost());$/        let cost = sample_cost(\&table, \&alpha, comps, space.convert_cost() \/ 1_000_000_000);/' crates/pdf-interp/src/image.rs
}
plant_jpx_third_refinement_context() {
  # 14 | 2 is 14: the third context of refinement is never used.
  sed -i 's/REFINE\.wrapping_add(context)/REFINE | context/' crates/jpx/src/block.rs
}
plant_jpx_passes_uncharged() {
  sed -i 's/^const PASS_WORK: u64 = 3;$/const PASS_WORK: u64 = 3 \/ 4;/' crates/jpx/src/tile.rs
}
plant_jpx_precincts_uncounted() {
  # What is reserved is not held against the limit: a hundred bytes lay out gigabytes.
  sed -i 's/^        if self\.held > self\.limits\.max_bytes {$/        if self.held \/ 1024 > self.limits.max_bytes {/' crates/jpx/src/lib.rs
}
plant_jpx_budget_ends_the_page() {
  sed -i 's/^        Err(Error::WorkLimit | /        Err(/; s/^        Err(Error::Corrupt(_)) => return Ok(Outcome::Invalid),$/        Err(Error::WorkLimit) => return Err(Exhausted),\n&/' crates/pdf-interp/src/jpx.rs
}
plant_jpx_opacity_always() {
  # Opacity in the file counts whether the dictionary asks for it or not.
  sed -i 's/^    if wanted\.opacity > 0 \&\& !as_index {$/    if wanted.opacity < 3 \&\& !as_index {/' crates/pdf-interp/src/jpx.rs
}
plant_comparison_of_nothing_is_a_match() {
  sed -i 's/^    if left < len \/ LEAST_LEFT {$/    if left < len \/ LEAST_LEFT \/ len.max(1) {/' crates/pdf-draw/src/compare.rs
}
plant_jbig2_polarity_ignored() {
  sed -i 's/^                \*byte = !\*byte;$/                *byte = byte.saturating_add(0);/' crates/pdf-interp/src/jbig2.rs
}
plant_jbig2_pixels_uncharged() {
  sed -i 's/^const PIXEL_WORK: u64 = 14;$/const PIXEL_WORK: u64 = 14 \/ 64;/' crates/jbig2/src/generic.rs
}
plant_jbig2_reads_past_the_end() {
  # What is decoded from bytes that are not there is taken for the picture.
  sed -i 's/^        self\.past > SLACK$/        self.past > SLACK * 100_000/' crates/mq/src/lib.rs
}
plant_jbig2_symbols_weigh_nothing() {
  # A bitmap counts only its pixels, so that a million empty ones cost no memory.
  sed -i 's/^const BITMAP_BYTES: u64 = 128;$/const BITMAP_BYTES: u64 = 128 \/ 1024;/' crates/jbig2/src/lib.rs
}
plant_jbig2_kept_uncounted() {
  # What segments keep for later ones is not counted: contexts of 64 KiB for 29 bytes of file.
  sed -i 's/^        meter\.keep(kept\.bytes())?;$/        meter.keep(kept.bytes() \/ 1024)?;/' crates/jbig2/src/page.rs
}
plant_jbig2_empty_side_free() {
  # A bitmap of no rows counts as no pixels however wide.
  sed -i 's/u64::from(width\.max(1))\.saturating_mul(u64::from(height\.max(1)))/u64::from(width).saturating_mul(u64::from(height))/' crates/jbig2/src/lib.rs
}
plant_jbig2_row_prediction_context() {
  sed -i 's/^        typical: 0x00E5,$/        typical: 0x00E4,/' crates/jbig2/src/generic.rs
}
plant_fax_polarity_ignored() {
  # Fax data is given with 1 for black whatever /BlackIs1 says.
  sed -i 's/^                if !self\.black_is_1 {$/                if !self.black_is_1 \&\& self.k > 9999 {/' crates/filters/src/fax.rs
}
plant_filter_work_unpaid() {
  # The page's budget does not pay for what the filters did.
  sed -i 's/^        self\.budget\.spend(owed)$/        self.budget.spend(owed \/ 1_000_000)/' crates/pdf-interp/src/interp.rs
}
plant_fax_rows_uncharged() {
  # The rows and bits of fax data are not charged to the document's allowance.
  sed -i 's/^        match decode_metered(input, params, limits, work) {$/        match decode_metered(input, params, limits, \&mut (*work \/ 64)) {/' crates/filters/src/fax.rs
}
plant_tiling_paints_itself() {
  # A tiling pattern whose cell paints with it is followed down to the depth limit.
  sed -i 's/|k| self\.forms\.contains(&k)/|_| self.forms.len() > 9999/' crates/pdf-interp/src/interp/tiling.rs
}
plant_tiling_colour_leaks() {
  # An uncoloured cell may set colours of its own.
  sed -i 's/self\.aside(gs, !tiling\.coloured, /self.aside(gs, tiling.key.is_none(), /' crates/pdf-interp/src/interp/tiling.rs
}
plant_stencil_pattern_fills_the_box() {
  # A pattern paints the whole square a stencil is placed in, not only where the stencil is open.
  sed -i 's/^            mul(alpha, sample(x, y)\.opacity)$/            alpha.max(sample(x, y).opacity)/' crates/raster/src/canvas.rs
}
plant_expert_charsets_swapped() {
  sed -i 's/^            Some(1) => predefined_charset(/            Some(9) => predefined_charset(/; s/^            Some(2) => predefined_charset(/            Some(1) => predefined_charset(/; s/^            Some(9) => predefined_charset(/            Some(2) => predefined_charset(/' crates/font/src/cff.rs
}
plant_drag_forgotten_by_the_window() {
  # The window does not ask to hear of the pointer while the button is down.
  sed -i '/^            | EventMask::POINTER_MOTION$/d' crates/display/src/lib.rs
}
plant_drag_from_the_last_place() {
  # Each step counts from where the page was taken hold of, to a page already moved.
  sed -i 's/^                view\.drag(lay, by, size);$/&\n                held.grip = Grip::Page(view.hold(size));/' crates/viewer/src/hand.rs
}
plant_address_not_judged() {
  # The viewer takes the helper's word for an address.
  sed -i 's/^        let link_to = crate::address::address(&written).map_or(Link::Elsewhere, Link::Address);$/        let link_to = Link::Address(String::from_utf8_lossy(\&written).into_owned());/' crates/viewer/src/document.rs
}
plant_address_with_a_name_before_the_host() {
  # `https://bank.example@evil.example/` passes for an address at the bank.
  sed -i 's/"-_\.:\[\]"\.contains(c)/"-_.:[]@".contains(c)/' crates/viewer/src/address.rs
}
plant_link_followed_after_a_drag() {
  # Letting go after a drag counts as a click on what the drag began on.
  sed -i 's/^            Some(Held { dragged: false, link, \.\. }) => {$/            Some(Held { link, .. }) => {/' crates/viewer/src/hand.rs
}
plant_outline_goes_round_in_circles() {
  # An entry that was met before is met again: the outline fills up with one circle.
  sed -i 's/^            && !seen\.insert(r)$/            \&\& !seen.insert(r)\n            \&\& entries.is_empty()/' crates/pdf-interp/src/outline.rs
}
plant_outline_shown_as_written() {
  # An entry's title reaches the window as the helper sent it.
  sed -i 's/^                title: sanitize(&String::from_utf8_lossy(&title), MAX_TITLE),$/                title: String::from_utf8_lossy(\&title).chars().take(MAX_TITLE).collect(),/' crates/viewer/src/document.rs
}
plant_outline_outlives_the_viewer() {
  # Nobody ends the window when the viewer lets go of it.
  sed -i '/^impl Drop for Companion {$/,/^}$/s/^        let _ignored = self\.child\.kill();$/        let _ignored = self.child.id();/; /^impl Drop for Companion {$/,/^}$/s/^        let _ignored = self\.child\.wait();$/        let _ignored = self.child.try_wait();/' crates/viewer/src/companion.rs
}
plant_words_run_together() {
  # The gap that makes a space is half a letter's size: words set close become one.
  sed -i 's/^const SPACE: f64 = 0\.15;$/const SPACE: f64 = 0.5;/' crates/text/src/letters.rs
}
plant_selection_copied_as_written() {
  # What the helper says is selected goes to other programs with its control characters.
  sed -i 's/text\.split(.\\n.)\.map(|line| sanitize(line, usize::MAX))\.collect()/text.split(\x27\\n\x27).map(str::to_owned).collect()/' crates/viewer/src/document.rs
}
plant_zoomed_page_selects_instead_of_moving() {
  # A drag selects text on any page: a zoomed one cannot be moved by hand.
  sed -i 's/^        let grip = if clicks > 1 || shift || !view\.can_pan(size) {$/        let grip = if clicks > 0 {/' crates/viewer/src/hand.rs
}
plant_search_stops_at_the_last_page() {
  # The page after the last is the last, not the first.
  sed -i '/^fn beside(/,/^}$/s/^        0$/        last/' crates/viewer/src/finder.rs
}
plant_hidden_text_is_read() {
  # What a hidden layer says can be selected and found, though nobody sees it.
  sed -i 's/(&mut self\.reading, &font\.meaning, hidden)/(\&mut self.reading, \&font.meaning, false)/' crates/pdf-interp/src/interp/text.rs
}
plant_mark_ended_by_the_one_within() {
  # The first end of a mark shows what is hidden again, whichever mark it ends.
  sed -i 's/if self\.marks\.hidden_from == Some(self\.marks\.open) {/if self.marks.hidden_from.is_some() {/' crates/pdf-interp/src/interp.rs
}
plant_vertical_numbers_move_across() {
  # A number between strings moves vertical writing to the side.
  sed -i 's/^                            let down = t\.font\.as_ref()\.is_some_and(|f| f\.downwards(0)\.is_some());$/                            let down = false;/; /^                            \/\/ Code 0 stands for any: all of a font.s are written the same way\.$/d' crates/pdf-interp/src/interp/text.rs
}
plant_highlight_covers_the_text() {
  # A highlight that brings no look is painted over what it marks.
  sed -i 's/^    let blend: &\[u8\] = if kind == b"Highlight" { b"Multiply" } else { b"Normal" };$/    let blend: \&[u8] = b"Normal";/' crates/pdf-interp/src/interp/looks.rs
}
plant_cmaps_read_for_every_font() {
  # A font of no collection is taken for a Japanese one, whose tables are brought into memory.
  sed -i 's/^        let ordering = ordering\.as_string()?;$/        let own = ordering.as_string()?;\n        let ordering = if own == b"Identity" { \&b"Japan1"[..] } else { own };/' crates/pdf-interp/src/fonts.rs
}
plant_password_in_a_message() {
  sed -i 's/write!(f, "Piece({} bytes)", self\.len)/write!(f, "Piece({:?})", self.bytes())/' crates/ipc/src/lib.rs
}
plant_wrong_password_not_asked_again() {
  # The second time the window does not say that the first password was wrong.
  sed -i 's/^            again = true;$/            again = false;/' crates/viewer/src/document.rs
}
plant_window_outlives_the_viewer() {
  sed -i 's/if sys::kill_with_parent()\.is_err() || sys::parent_pid() != parent {/if sys::parent_pid() != parent {/' crates/ask/src/main.rs
}
plant_toolkit_in_the_viewer() {
  sed -i 's/^mainsheet-display\.workspace = true$/&\nparanoid-ui.workspace = true/' crates/viewer/Cargo.toml
  # As cargo would: a stale lockfile is refused before anybody looks at the graph.
  sed -i '/^name = "mainsheet-viewer"$/,/^]$/ s/^ "mainsheet-sandbox",$/&\n "paranoid-ui",/' Cargo.lock
}
plant_aes_rows_shifted_one_way() {
  # Decryption takes its rows from where encryption does.
  sed -i 's/^    \[shifted(a, d, c, b), shifted(b, a, d, c), shifted(c, b, a, d), shifted(d, c, b, a)\]$/    [shifted(a, b, c, d), shifted(b, c, d, a), shifted(c, d, a, b), shifted(d, a, b, c)]/' crates/crypt/src/aes.rs
}
plant_cipher_table_entry_wrong() {
  sed -i '0,/0xd76a_a478/s//0xd76a_a479/' crates/crypt/src/tables.rs
}
plant_wrong_password_accepted() {
  # Revision 2's check looks at nothing of /U but its first byte.
  sed -i 's/^            return head(&self\.user, made\.len()) == Some(&made);$/            return head(\&self.user, 1) == head(\&made, 1);/; s/^        head(&self\.user, made\.len()) == Some(&made)$/        head(\&self.user, 0) == head(\&made, 0)/' crates/pdf-syntax/src/security.rs
}
plant_encrypted_table_streams_lost() {
  # The trailer in a cross-reference stream is no trailer to the repair.
  sed -i 's/Some(b"XRef") if dict\.get(b"Root")\.is_some()/Some(b"XRef") if dict.get(b"Boot").is_some()/' crates/pdf-syntax/src/xref.rs
}
plant_keys_uncharged() {
  sed -i 's/^pub(crate) const KEY_WORK: usize = 1024;$/pub(crate) const KEY_WORK: usize = 1024 \/ 512;/' crates/pdf-syntax/src/security.rs
}
plant_hidden_annotation_shown() {
  sed -i 's/^    flags(doc, dict) & (HIDDEN | NO_VIEW) != 0$/    flags(doc, dict) \& (HIDDEN >> 1 | NO_VIEW) != 0/' crates/pdf-interp/src/interp/annots.rs
}
plant_appearance_matrix_ignored() {
  sed -i 's/fitted(bounds_of(bbox, &form\.matrix), rect)/fitted(bounds_of(bbox, \&Transform::IDENTITY), rect)/' crates/pdf-interp/src/interp/annots.rs
}
plant_annotation_inherits_the_pages_leftovers() {
  # The state the content ended in, its clip and transform, is what annotations start from.
  sed -i 's/^        self\.gs = start;$/        self.gs.text = start.text;/' crates/pdf-interp/src/interp.rs
}
plant_annotations_uncharged() {
  # In a debug build a unit costs more, but alike for every class.
  sed -i 's/^const ANNOTATION_COST: u64 = 1024;$/const ANNOTATION_COST: u64 = 1024 \/ 512;/' crates/pdf-interp/src/interp/annots.rs
}
plant_transfer_skips_images() {
  sed -i 's/clone()\.filter(|_| !image\.is_stencil());$/clone().filter(|_| image.is_stencil());/' crates/pdf-interp/src/interp.rs
}
plant_transfer_uncharged() {
  sed -i 's/^            self\.budget\.spend(function\.cost())?;$/            self.budget.spend(function.cost() \/ 64)?;/' crates/pdf-interp/src/interp.rs
}
plant_tests_that_never_run() {
  printf '\n#[cfg(test)]\nmod tests {\n    #[test]\n    fn planted() {}\n}\n' >> crates/bytes/src/lib.rs
}
plant_small_text_never_compared() {
  # The boxes are counted and then never asked.
  sed -i 's/ && self\.ink <= INK_FRACTION$/ \&\& self.ink <= INK_FRACTION * 200.0/' crates/pdf-draw/src/compare.rs
}
plant_masters_not_blended() {
  # A multiple-master font drawn nearly as its first design.
  sed -i 's/map(|(d, w)| d \* w)\.sum/map(|(d, w)| d * w \/ 64.0).sum/' crates/font/src/type1.rs
}
plant_stand_in_not_fitted() {
  sed -i 's/(width > 0\.0 && broad > narrow)/(width > 9000.0 \&\& broad > narrow)/' crates/pdf-interp/src/standin.rs
}
plant_glyph_order_skips_a_letter() {
  sed -i 's/gid\.checked_add(0xF1 - 209)?/gid.checked_add(0xF2 - 209)?/' crates/pdf-interp/src/standin.rs
}
plant_missing_character_unreported() {
  sed -i 's/^            && self\.glyph(code)\.is_none()$/            \&\& self.glyph(code).is_some()/' crates/pdf-interp/src/fonts.rs
}
plant_advances_uncharged() {
  sed -i 's/^        programs\.worked\.set(programs\.worked\.get()\.saturating_add(spent));$/        programs.worked.set(programs.worked.get().saturating_add(spent \/ 64));/' crates/pdf-interp/src/fonts.rs
}
plant_clip_side_points_kept() {
  # A rectangle with a point along a side is no rectangle again.
  sed -i 's/^            self\.len = self\.len\.checked_sub(1)?;$/            self.len = self.len.checked_sub(0)?;/' crates/raster/src/lib.rs
}
plant_layer_opacity_lost() {
  # What is painted into a layer does not add to its opacity.
  sed -i 's/^                    \*o = blend(u8::MAX, \*o, a);$/                    *o = blend(u8::MAX, *o, a \/ 64);/' crates/raster/src/canvas.rs
}
plant_blend_over_bare_paper() {
  # A page in any mode but Multiply, which cannot tell, blends with the white it is drawn on.
  sed -i 's/^                b != Blend::Normal \&\& !self\.page_done/                b == Blend::Multiply \&\& !self.page_done/' crates/pdf-interp/src/interp.rs
}
plant_group_opacity_twice() {
  # What a group paints takes the opacity the group is shown with, and then so does the group.
  sed -i 's/^            (gs\.fill_alpha, gs\.stroke_alpha, gs\.blend) = (1\.0, 1\.0, Blend::Normal);$/            (gs.stroke_alpha, gs.blend) = (1.0, Blend::Normal);/' crates/pdf-interp/src/interp.rs
}
plant_group_isolation_ignored() {
  sed -i 's/^                Some(Group { isolated: flag(b"I"), /                Some(Group { isolated: flag(b"J"), /' crates/pdf-interp/src/interp.rs
}
plant_mask_backdrop_ignored() {
  # Outside its group a brightness mask hides everything, whatever its backdrop colour.
  sed -i 's/^    let empty = paper\.map_or(0, |p| brightness(p\.0));$/    let empty = paper.map_or(0, |p| brightness(p.0).saturating_sub(u8::MAX));/' crates/raster/src/layer.rs
}
plant_mask_hides_shape() {
  # In a knockout group, what a soft mask hides no longer takes the place of what was there.
  sed -i 's/^    Ok(if pixmap\.minds_shape() { seen\.outlined_by(clip) } else { seen })$/    Ok(if pixmap.minds_shape() { seen.clone().outlined_by(\&seen) } else { seen })/' crates/raster/src/layer.rs
}
plant_knockout_only_as_opaque() {
  # An object takes the place of the ones before only as far as it is opaque: it goes over them.
  sed -i 's/ { shape\.max(a) } else { a };$/ { shape.min(a) } else { a };/' crates/raster/src/canvas.rs
}
plant_knockout_blends_within() {
  # An object in a knockout group blends with the ones before it.
  sed -i 's/ = if self\.knocks_out() { (\[0; 3\], 0) } else { self\.sample(x, y) };$/ = if self.shape.is_some() { ([0; 3], 0) } else { self.sample(x, y) };/' crates/raster/src/canvas.rs
}
plant_stroke_shows_the_fill() {
  # A stroke that lets something through shows the fill beneath it.
  sed -i 's/^        let through = gs\.mask\.is_some() || gs\.stroke_alpha < 1\.0 || /        let through = gs.mask.is_some() || gs.stroke_alpha < 0.1 || /' crates/pdf-interp/src/interp.rs
}
plant_clip_border_rounded() {
  # A shape that starts on its clip's border loses its first pixels in some rows.
  sed -i 's/ { (self\.visible\.x0, 0\.0) } else { (x, mid) };$/ { (self.visible.x0, mid) } else { (x, mid) };/' crates/raster/src/coverage.rs
}
plant_backdrops_uncharged() {
  # Blending costs the same however many layers its backdrop is read through.
  sed -i 's/^                budget\.spend(read\.saturating_mul(BLEND_COST))?;$/                budget.spend(read.saturating_mul(BLEND_COST) >> 8)?;/' crates/raster/src/canvas.rs
}
plant_tiling_places_uncharged() {
  # Repeating a cell costs nothing but its pixels.
  sed -i 's/^const PLACE_COST: u64 = 16;$/const PLACE_COST: u64 = 16 \/ 64;/' crates/pdf-interp/src/interp/tiling.rs
}
plant_shading_extends_unasked() {
  # A shading whose start does not extend paints before it all the same.
  sed -i 's/^        return steps\.first()\.copied()\.filter(|_| start);$/        return steps.first().copied().filter(|c| start || c.0.len() == 3);/' crates/pdf-interp/src/shading.rs
}
plant_pattern_follows_cm() {
  # A pattern's matrix is taken from the current transform, not the page's or form's own.
  sed -i 's/^        let base = self\.gs\.base;$/        let base = self.gs.ctm;/' crates/pdf-interp/src/interp.rs
}
plant_mesh_vertices_uncharged() {
  sed -i 's/^const VERTEX_COST: u64 = 16;$/const VERTEX_COST: u64 = 16 \/ 64;/' crates/pdf-interp/src/shading.rs
  sed -i 's/^const TRIANGLE_COST: u64 = 8;$/const TRIANGLE_COST: u64 = 8 \/ 64;/; s/^const ROW_COST: u64 = 8;$/const ROW_COST: u64 = 8 \/ 64;/' crates/raster/src/shade.rs
}
plant_mesh_pixels_uncharged() {
  sed -i 's/^const MESH_PIXEL_COST: u64 = 2;$/const MESH_PIXEL_COST: u64 = 2 \/ 64;/' crates/raster/src/shade.rs
}
plant_shading_function_uncharged() {
  # A function-based shading evaluates its functions at each pixel without paying for them.
  sed -i 's/clip, colours\.cost(), budget, |x, y| {$/clip, colours.cost() \/ 9999, budget, |x, y| {/' crates/pdf-interp/src/shading.rs
}
plant_cie_white_not_inverted() {
  # CalRGB's white-point matrix is built from the primaries without their inverse.
  sed -i 's/^    let \[sr, sg, sb\] = primaries\.inverse()\.transform(white);$/    let [sr, sg, sb] = primaries.transform(white);/' crates/color/src/cie.rs
}
plant_indexed_range_ignored() {
  # An Indexed lookup's bytes are taken as 0 to 1 whatever the base's component ranges.
  sed -i 's/^                        let (lo, hi) = base\.component_range(k);$/                        let (lo, hi) = base.component_range(k \/ 64);/' crates/pdf-interp/src/colour.rs
}
plant_icc_gamma_inverted() {
  sed -i 's/^            Self::Gamma(g) => x\.powf(\*g),$/            Self::Gamma(g) => x.powf(g.recip()),/' crates/color/src/icc.rs
}
plant_fuzz_lock_stale() {
  # A crate the fuzz workspace builds is missing from its lockfile (as when a crate is added).
  sed -i '/^name = "mainsheet-color"$/,/^$/d' fuzz/Cargo.lock
}
plant_cmyk_correction_reversed() {
  # Each ink's correction towards its neighbouring grid point goes the other way.
  sed -i 's/\.wrapping_mul(at\.wrapping_sub(neighbour(f, at)));$/.wrapping_mul(neighbour(f, at).wrapping_sub(at));/' crates/color/src/lib.rs
}
plant_lzw_early_change_ignored() {
  sed -i 's/^            let variant = paranoid_lzw::Variant::pdf(params\.early_change);$/            let variant = paranoid_lzw::Variant::pdf(!params.early_change);/' crates/filters/src/lib.rs
}
plant_png_up_uses_left() {
  sed -i 's/^                    2 => x\.wrapping_add(b),$/                    2 => x.wrapping_add(c),/' crates/filters/src/predictor.rs
}
plant_xref_prev_loop_unguarded() {
  sed -i 's/^        if !visited\.insert(offset) {$/        if !visited.insert(offset) \&\& visited.is_empty() {/' crates/pdf-syntax/src/xref.rs
}
plant_repair_disabled() {
  sed -i 's/^        if !document\.repaired\.get() {$/        if document.repaired.get() {/' crates/pdf-syntax/src/document.rs
}
plant_nesting_unlimited() {
  sed -i 's/^        if depth > self\.limits\.max_depth {$/        if depth > self.limits.max_depth.saturating_add(usize::MAX) {/' crates/pdf-syntax/src/parser.rs
}
# Releases ship only the programs the gate built for the tree (release 1afe1b2d958d did not).
plant_release_takes_any_programs() {
  # shellcheck disable=SC2016 # a literal $built and $stamp in the sed pattern
  sed -i 's/^  \[\[ "\$built" == "\$(cat "\$stamp")" \]\] ||$/  [[ -n "$built" ]] ||/' tools/release-files
}
# Font controls (M4): each depth limit removed, and Type 3's uncoloured glyphs coloured.
plant_truetype_composites_unlimited() {
  sed -i 's/^    if depth > MAX_COMPOSITE_DEPTH {$/    if depth > MAX_COMPOSITE_DEPTH.saturating_add(u32::MAX) {/' crates/font/src/truetype.rs
}
plant_cff_subrs_unlimited() {
  sed -i 's/^        if depth > MAX_SUBR_DEPTH {$/        if depth > MAX_SUBR_DEPTH.saturating_add(u32::MAX) {/' crates/font/src/cff.rs
}
plant_type1_subrs_unlimited() {
  sed -i 's/^        if depth > MAX_SUBR_DEPTH {$/        if depth > MAX_SUBR_DEPTH.saturating_add(u32::MAX) {/' crates/font/src/type1.rs
}
plant_type3_nesting_unlimited() {
  sed -i 's/^        if self\.type3_depth >= MAX_TYPE3_DEPTH {$/        if self.type3_depth >= MAX_TYPE3_DEPTH.saturating_add(u32::MAX) {/' crates/pdf-interp/src/interp/text.rs
}
plant_type3_uncoloured_ignored() {
  sed -i 's/^                if !self\.uncolored {$/                if !self.uncolored || self.type3_depth > 0 {/' crates/pdf-interp/src/interp.rs
}
# Image controls (M5): samples underpaid, the side limit gone, the whole image converted
# whatever shows, and stencil masks painting the wrong samples.
plant_image_samples_underpaid() {
  sed -i 's/^        budget\.spend(x\.reads()\.saturating_mul(y\.reads())\.saturating_mul(self\.cost))?;$/        budget.spend(x.reads().saturating_mul(y.reads()).saturating_mul(self.cost.min(1)))?;/' crates/pdf-interp/src/image.rs
}
plant_image_side_unbounded() {
  sed -i 's/^    u32::try_from(n)\.ok()\.filter(|n| (1\.\.=MAX_SIDE)\.contains(n))$/    u32::try_from(n).ok().filter(|n| (1..=MAX_SIDE.saturating_mul(4)).contains(n))/' crates/pdf-interp/src/image.rs
}
plant_image_converted_whole() {
  sed -i 's/^                from: whole(lo \* n - 1\.0, 0, size),$/                from: whole(lo * n - 1.0, 0, 0),/; s/^                to: whole((hi \* n + 1\.0)\.ceil(), 0, size),$/                to: whole((hi * n + 1.0).ceil().max(n), 0, size),/' crates/pdf-interp/src/interp.rs
}
plant_jpeg_allowance_unbounded() {
  sed -i 's/^        limits(budget\.remaining()),$/        limits(budget.remaining().saturating_mul(1 << 20)),/' crates/pdf-interp/src/jpeg.rs
}
plant_jpeg_memory_unbounded() {
  sed -i 's/^    if memory(&info, scale) > MAX_DECODE_BYTES {$/    if memory(\&info, scale) > MAX_DECODE_BYTES.saturating_mul(1 << 20) {/' crates/pdf-interp/src/jpeg.rs
}
plant_adobe_marker_ignored() {
  sed -i 's/^        (Some(flag), _) => flag != 0,$/        (Some(flag), _) => flag != 0 || params.get(b"ColorTransform").is_some(),/' crates/pdf-interp/src/jpeg.rs
}
plant_jpeg_scale_ignored() {
  sed -i 's/crate::jpeg::scale_for(\*frame, w, h)/crate::jpeg::scale_for(*frame, w.max(9999), h)/' crates/pdf-interp/src/interp.rs
}
plant_smoothing_unbounded() {
  sed -i 's/^const MAX_SMOOTHED_MAGNIFICATION: f64 = 2\.0;$/const MAX_SMOOTHED_MAGNIFICATION: f64 = 4.0;/' crates/raster/src/image.rs
}
plant_stencil_paints_ones() {
  sed -i 's/^                let painted = image\.value(image\.raw(sx, sy, 0), 0) < 0\.5;$/                let painted = image.value(image.raw(sx, sy, 0), 0) >= 0.5;/' crates/pdf-interp/src/image.rs
}
plant_page_cycle_unguarded() {
  sed -i 's/^            if !walk\.seen\.insert(r\.num) {$/            if !walk.seen.insert(r.num) \&\& walk.seen.is_empty() {/' crates/pdf-syntax/src/pages.rs
}
# --- M1 review: hostile documents -------------------------------------------------------------
plant_decode_budget_ignored() {
  sed -i 's/^        let limit = limits\.max_stream_bytes\.min(meter\.decoded_remaining());$/        let limit = limits.max_stream_bytes.max(meter.decoded_remaining());/' \
    crates/pdf-syntax/src/document.rs
}
plant_free_entries_dropped() {
  sed -i 's/^            } else if num != 0 {$/            } else if num == u32::MAX {/' crates/pdf-syntax/src/xref.rs
}
plant_generation_unchecked() {
  sed -i 's/^                } else if found\.generation != reference\.generation {$/                } else if found.generation == u16::MAX \&\& reference.generation == 0 {/' \
    crates/pdf-syntax/src/document.rs
}
plant_lengths_resolved_recursively() {
  # In debug builds only, as the tests run: a release build would first show in the panic sites.
  sed -i 's/^        self\.length_token(reference, true)$/        if cfg!(debug_assertions) {\n            return self.get(reference).ok().and_then(|o| o.as_int());\n        }\n&/' crates/pdf-syntax/src/document.rs
}
plant_repair_unwindowed() {
  # A candidate with no later endobj parses to the end of the file instead of the next candidate.
  sed -i 's/^            (Some(c), None) => c,$/            (Some(c), None) => data.len().max(c),/' crates/pdf-syntax/src/xref.rs
}
plant_length_check_scans_comments() {
  perl -0pi -e "s/\.take\(16\)\n(\s+)\.take_while\(\|&&b\| is_white\(b\)\)/.take_while(|&&b| is_white(b) || b == b'%')/" \
    crates/pdf-syntax/src/parser.rs
}
plant_dict_keys_deduplicated_quadratically() {
  # A plausible "fix" for duplicate keys: search the entries so far. Quadratic in the key count.
  perl -0pi -e 's/(            if entries\.len\(\) >= self\.limits\.max_container_len \{)/            if entries.iter().any(|(k, _)| *k == key) {\n                continue;\n            }\n$1/' \
    crates/pdf-syntax/src/parser.rs
}
plant_xref_row_zero_unguarded() {
  # Without the guard, /W [0 0 0] reaches chunks_exact(0), which panics: a new panic site.
  perl -0pi -e 's/    if row == 0 \{\n        return Err\(Error::BadXref\);\n    \}\n//' crates/pdf-syntax/src/xref.rs
}
# --- raster and interpreter (M2) --------------------------------------------------------------
plant_path_default_not_finite() {
  # The derived Default this replaced: a path taken with mem::take was never drawn again.
  perl -0pi -e 's/#\[derive\(Debug, Clone, PartialEq\)\]\npub struct Path \{/#[derive(Debug, Clone, Default, PartialEq)]\npub struct Path {/; s/impl Default for Path \{\n    fn default\(\) -> Self \{\n        Self::new\(\)\n    \}\n\}\n\n//' \
    crates/raster/src/path.rs
}
plant_join_on_the_inner_side() {
  sed -i 's/^        let side = if turn > 0\.0 { -self\.half } else { self\.half };$/        let side = if turn > 0.0 { self.half } else { -self.half };/' crates/raster/src/stroke.rs
}
plant_rect_clip_drops_edges() {
  # A rectangular clip rounds its far edge to the nearest pixel, not out to every one it touches.
  sed -i 's/floor_i32(single(hi)\.ceil())/floor_i32(single(hi).round())/' crates/raster/src/lib.rs
}
plant_raster_clamp_restored() {
  sed -i 's/^                let clamp = |p: Point| Point::new(p\.x\.max(vx0)\.min(vx1), p\.y);$/                let clamp = |p: Point| Point::new(p.x.clamp(vx0, vx1), p.y);/' crates/raster/src/coverage.rs
}
plant_cmyk_inks_swapped() {
  sed -i 's/^    Rgb(mainsheet_color::cmyk_to_rgb(c, m, y, k))$/    Rgb(mainsheet_color::cmyk_to_rgb(m, c, y, k))/' crates/pdf-interp/src/colour.rs
}
plant_inline_data_keeps_its_separator() {
  sed -i 's/^                return Ok((candidate\.saturating_sub(1)\.max(start), candidate));$/                return Ok((candidate, candidate));/' crates/pdf-syntax/src/content.rs
}
plant_bytes_read_free() {
  # Content read but never charged: a stream of comments costs time and no budget.
  sed -i 's/^            self\.budget\.spend_usize(at\.saturating_sub(read)\.saturating_add(OPERATOR_COST))?;$/            self.budget.spend_usize(OPERATOR_COST)?;/; s/^        self\.budget\.spend_usize(content\.position()\.saturating_sub(read))$/        self.budget.spend_usize(read.saturating_sub(content.position()))/' \
    crates/pdf-interp/src/interp.rs
}

plant_overflow_checks_off() {
  # The programs are built without them. (In Cargo.toml it would first show in the panic sites.)
  sed -i 's/^release_build() {$/&\n  export CARGO_PROFILE_RELEASE_OVERFLOW_CHECKS=false/' check
}
plant_panic_abort() {
  # Only the check's own program is built so. (In Cargo.toml it would first show in the panic
  # sites; in every program, in the first frame: the helper panics once, on purpose, as it starts.)
  sed -i 's/^cargo build --release --locked -p mainsheet-cp3 --quiet$/CARGO_PROFILE_RELEASE_PANIC=abort &/' tools/cp3
}
plant_broken_fuzz_target() {
  sed -i 's/mainsheet_bytes::exercise(data)/mainsheet_bytes::exercise(data, 1)/' fuzz/fuzz_targets/reader.rs
}
plant_installer_ignores_signature() {
  sed -i 's/^      || die "the release.s signature does not verify: not installing it"$/      || true/' install.sh
}
plant_installer_ignores_checksums() {
  # shellcheck disable=SC2016 # a literal $src in the sed pattern
  sed -i 's/^    (cd "\$src" \&\& sha256sum --quiet --strict -c SHA256SUMS) || die "checksum mismatch"$/    true/' install.sh
}

# --- M3: the viewer, the helper and their separation ---------------------------------------
# The viewer links a renderer: the manifest and the lockfile both name it, so the lockfile check
# passes and the graph rule must catch it.
plant_viewer_links_raster() {
  sed -i 's/^mainsheet-display.workspace = true$/mainsheet-display.workspace = true\nmainsheet-raster.workspace = true/' crates/viewer/Cargo.toml
  sed -i '/^name = "mainsheet-viewer"$/,/^\]$/ s/^ "mainsheet-ipc",$/ "mainsheet-ipc",\n "mainsheet-raster",/' Cargo.lock
}
plant_x11rb_outside_display() {
  sed -i 's/^mainsheet-display.workspace = true$/mainsheet-display.workspace = true\nx11rb.workspace = true/' crates/viewer/Cargo.toml
  sed -i '/^name = "mainsheet-viewer"$/,/^\]$/ s/^ "mainsheet-sandbox",$/ "mainsheet-sandbox",\n "x11rb",/' Cargo.lock
}
plant_unsafe_crate_unreviewed() {
  # shellcheck disable=SC2016 # the backticks are literal: the table's code span
  sed -i '/^| `gethostname` | /d' docs/dependencies.md
}
plant_frame_before_expose() {
  sed -i 's/^    let (mut shown, mut title) = desk\.render();$/&\n    show(\&mut display, shown)?;/' crates/viewer/src/run.rs
}
plant_dispatcher_reads_past_a_kib() {
  sed -i 's/-N1024 \/dev\/fd\/3/-N2048 \/dev\/fd\/3/' bin/mainsheet
}
# The check asks about a process that does not exist (pid 0 is never a helper), so it never
# refuses: a bug clippy cannot see, which only the tests can catch.
plant_confinement_unchecked() {
  sed -i 's/^        if lockdown::is_confined(self\.child\.id()) {$/        if self.child.id() != 0 || lockdown::is_confined(self.child.id()) {/' crates/viewer/src/process.rs
}
plant_reply_id_unchecked() {
  sed -i 's/^            Ok(Reply::Rendered { id: got, width: w/            Ok(Reply::Rendered { id: _, width: w/' crates/viewer/src/document.rs
  sed -i 's/^                if got == id \&\& (1..=width)/                if (1..=width)/' crates/viewer/src/document.rs
}
plant_respawns_unbounded() {
  sed -i 's/^const MAX_RESPAWNS: u32 = 3;$/const MAX_RESPAWNS: u32 = 1000;/' crates/viewer/src/document.rs
}
plant_references_in_a_list_unread() {
  # The parameters of a list of filters are read only where the whole list is a reference.
  sed -i 's/if items\.iter()\.any(is_reference) =>/if items.is_empty() \&\& items.iter().any(is_reference) =>/' crates/pdf-syntax/src/document.rs
}
plant_annotations_blend_with_nothing() {
  sed -i '/^        self\.pixmap\.lay_on(Rgb::WHITE);$/d' crates/pdf-interp/src/interp.rs
}
plant_uncoloured_lines_keep_their_colour() {
  # Only where d1 has no numbers, which it always has.
  sed -i 's/^                self\.gs\.stroke = self\.gs\.fill\.clone();$/                if o.is_empty() {\n                    self.gs.stroke = self.gs.fill.clone();\n                }/' crates/pdf-interp/src/interp.rs
}
plant_hairline_by_the_area() {
  # The square root of the two scales' product: a pixel wide only where they are equal.
  sed -i 's/f64::midpoint(ctm\.a\.hypot(ctm\.b), ctm\.c\.hypot(ctm\.d))/(ctm.a.hypot(ctm.b) * ctm.c.hypot(ctm.d)).sqrt()/' crates/raster/src/stroke.rs
}
plant_type3_pictures_grown() {
  sed -i 's/if self\.type3_depth > 0 { self\.gs\.ctm } else/if self.type3_depth > 1 { self.gs.ctm } else/' crates/pdf-interp/src/interp.rs
}
plant_empty_text_clip_shows_all() {
  sed -i 's/if t\.render >= 4 \&\& !string\.is_empty()/if t.render >= 8 \&\& !string.is_empty()/' crates/pdf-interp/src/interp/text.rs
}
plant_first_of_a_collection_unread() {
  sed -i 's/^    if version == COLLECTION {$/    if version == COLLECTION \&\& bytes.is_empty() {/' crates/font/src/truetype.rs
}
plant_field_text_unpaid() {
  # The same for a long text as for a short one.
  sed -i 's/^        self\.budget\.spend(letters\.saturating_mul(LETTER_COST)\.saturating_add(TEXT_COST))?;$/        self.budget.spend(letters.saturating_mul(LETTER_COST).min(TEXT_COST))?;/' crates/pdf-interp/src/interp/fields.rs
}
plant_password_field_shown() {
  sed -i 's/^        if flags \& PASSWORD != 0 {$/        if flags \& PASSWORD != 0 \&\& text.is_empty() {/' crates/pdf-interp/src/interp/fields.rs
}
plant_stale_looks_kept() {
  # A form that asks for new looks gets them only where there are none.
  sed -i 's/^            let anew = stale \&\& self\.has_words(field);$/            let anew = stale \&\& self.has_words(field) \&\& field.get(b"AP").is_none();/' crates/pdf-interp/src/interp/annots.rs
}
plant_lines_end_anywhere() {
  sed -i 's/^        if at > start \&\& before\.is_some_and(|b| may_end_between(b, piece\.letter)) {$/        if at > start \&\& before.is_some_and(|b| !may_end_between(b, piece.letter)) {/' crates/pdf-interp/src/interp/setting.rs
}
plant_palette_of_inks_refused() {
  sed -i 's/^            Self::Indexed { \.\. } | Self::Pattern(_) | Self::Invisible | Self::Other(_)$/            Self::Indexed { .. } | Self::Separation { .. } | Self::Pattern(_) | Self::Other(_)/' crates/pdf-interp/src/colour.rs
}
plant_root_taken_at_its_word() {
  sed -i 's/^        Some(Object::Ref(root)) => catalogs\.contains(root) || !xref\.entries\.contains_key(&root\.num),$/        Some(Object::Ref(root)) => catalogs.contains(root) || root.num != 0,/' crates/pdf-syntax/src/xref.rs
}
plant_lost_pages_left() {
  sed -i 's/^        for page in self\.scanned_pages() {$/        for page in self.scanned_pages().into_iter().skip(1) {/' crates/pdf-syntax/src/pages.rs
}
plant_side_bearing_ignored() {
  sed -i 's/^    let at = Affine { e: -left, \.\.Affine::IDENTITY };$/    let at = Affine { e: left.min(0.0), ..Affine::IDENTITY };/' crates/font/src/truetype.rs
}
plant_offscreen_cells_free() {
  # What lies beside the area is walked row by row, and nobody pays.
  sed -i 's/^    if x >= u32_to_i32(pixmap\.width()) || x\.saturating_add(len) <= 0 || top >= bottom {$/    if top >= bottom {/; s/^    budget\.spend(u64::from(top\.abs_diff(bottom))\.saturating_mul(ROW_COST))?;$/    budget.spend(u64::from(top.abs_diff(bottom)).saturating_mul(ROW_COST) \/ 4096)?;/' crates/raster/src/layer.rs
}
plant_closed_line_drawn_twice() {
  sed -i 's/^    if let (true, \[(a, _), (b, _)\]) = (line\.closed, points\.as_slice()) {$/    if let (true, [(a, _), (b, _)]) = (line.closed \&\& points.is_empty(), points.as_slice()) {/' crates/raster/src/stroke.rs
}
plant_droid_read_for_every_letter() {
  # The large font is opened as soon as Liberation is, whether or not it is needed.
  sed -i 's/^        if let Some(found) = self\.wide()\.and_then(look) {$/        if let Some(found) = self.far().and(self.wide()).and_then(look) {/' crates/pdf-interp/src/standin.rs
}
plant_brotli_dictionary_of_its_own_ignored() {
  sed -i 's/^        if filter == Filter::Brotli \&\& dict\.and_then(|d| d\.get(b"D"))\.is_some() {$/        if filter == Filter::Brotli \&\& dict.and_then(|d| d.get(b"Dictionary")).is_some() {/' crates/pdf-syntax/src/document.rs
}
plant_layers_in_circles() {
  # A list of layers that begins with itself.
  sed -i 's/^                    self\.level(&inner, under, within\.saturating_add(1));$/                    self.level(\&inner, under, within);/' crates/pdf-interp/src/layers.rs
}
plant_locked_layer_switched() {
  sed -i 's/^        if layer\.locked {$/        if layer.locked \&\& shown {/' crates/pdf-interp/src/layers.rs
}
plant_layer_name_shown_as_written() {
  sed -i 's/^            let name = sanitize(&String::from_utf8_lossy(&name), MAX_TITLE);$/            let name = String::from_utf8_lossy(\&name).chars().take(MAX_TITLE).collect();/' crates/viewer/src/document.rs
}
plant_switches_forgotten_with_the_helper() {
  # The one that takes over is told of the later switches only.
  sed -i 's/^                    for &(line, shown) in &self\.switched {$/                    for \&(line, shown) in self.switched.iter().skip(1) {/' crates/viewer/src/document.rs
}
plant_selection_stops_at_the_edge() {
  sed -i 's/^const PULL_EVERY: Duration = Duration::from_millis(25);$/const PULL_EVERY: Duration = Duration::from_hours(25);/' crates/viewer/src/desk.rs
}
plant_leap_keeps_what_was_ahead() {
  sed -i 's/^        self\.ahead\.clear();$/        self.ahead.truncate(1);/' crates/viewer/src/trail.rs
}
plant_ps_restore_forgets_a_change() {
  # A change in a cell noted once is not noted again after an inner `save`.
  sed -i 's/^        self\.logged\.resize(words, 0);$/        self.logged.resize(words, u64::MAX);/' crates/ps-lang/src/memory.rs
}
plant_ps_files_never_given_back() {
  sed -i 's/^            self\.free\.push(id\.at);$/            self.free.push(id.at);\n            self.free.clear();/' crates/ps-lang/src/files.rs
}
plant_ps_array_copies_free() {
  sed -i 's/^const ITEM: u64 = 4;$/const ITEM: u64 = 4 \/ 8;/' crates/ps-lang/src/ops/stack.rs
}
plant_ps_error_tells_the_programs_words() {
  # A path as a file: the only door there would be.
  sed -i 's/^            _ => return Err(Error::UndefinedFileName\.into()),$/            _ => m.files.sink()?,/' crates/ps-lang/src/ops/file.rs
}
plant_ps_flate_forgets_a_copy() {
  # The end of a block is taken while a part of a reference is still owed.
  sed -i 's/^            if self\.left\.0 > 0 {$/            if self.left.0 > usize::MAX - 1 {/' crates/ps-lang/src/decode/flate.rs
}
plant_ps_page_keeps_a_stale_state() {
  # After the clip was begun anew, the colour and the pen are taken for written.
  sed -i 's/^            self\.written = Written::default();$/            self.written.clip = Clip::default();/' crates/ps-page/src/lib.rs
}
plant_ps_page_full_and_goes_on() {
  # A small part still goes on the paper after a large one had no room.
  sed -i 's/^        if self\.is_full || needed > self\.paper\.room() {$/        if needed > self.paper.room() {/' crates/ps-page/src/lib.rs
}
plant_raster_outlines_without_end() {
  sed -i 's/^    if length < MOST_POINTS { Ok(()) } else { Err(Exhausted) }$/    if length < usize::MAX \&\& length <= MOST_POINTS.max(length) { Ok(()) } else { Err(Exhausted) }/' crates/raster/src/outline.rs
}
plant_ps_paths_not_counted() {
  sed -i 's/^        if used > self\.ledger\.most && self\.segments > before {/        if used > self.ledger.most.max(used) \&\& self.segments > before {/' crates/ps-page/src/counted.rs
}
plant_ps_page_copies_free() {
  # Every copy of a page lists all the parts of the drawing once more.
  sed -i 's/^    const LINE: u64 = 256;$/    const LINE: u64 = 0;/' crates/ps-lang/src/ops/device.rs
}
plant_ps_restore_keeps_the_drawing_state() {
  sed -i 's/^    m\.graphics\.restore_to(save);$/    m.graphics.restore_to(save.reverse_bits());/' crates/ps-lang/src/ops/data.rs
}
plant_ps_begin_page_makes_a_page() {
  # What `BeginPage` paints counts as drawn: every program ends with one page too many.
  sed -i '/pub fn forget_marks/,/^    }$/s/self\.has_marks = false;/self.has_marks \&= true;/' crates/ps-page/src/lib.rs
}
plant_runner_page_length_believed() {
  sed -i 's/^        let length = usize::try_from(length)\.ok()\.filter(|l| (1\.\.=PAPER)\.contains(l));$/        let length = usize::try_from(length).ok().filter(|l| (0..=usize::MAX).contains(l));/' crates/viewer/src/runner.rs
}
plant_runner_waited_for_ever() {
  sed -i 's/^            let is_late = self\.patience() == 0;$/            let is_late = self.patience() == i32::MIN;/' crates/viewer/src/runner.rs
}
plant_made_page_of_any_kind() {
  # A page that is not one sound page is shown all the same.
  sed -i '/^            Ok(Started::Opened {$/,/^            }) => {$/c\            Ok(Started::Opened { helper, .. }) if self.pages < u32::MAX => {' crates/viewer/src/document.rs
}
plant_program_run_to_its_end_at_once() {
  # Not one page ahead, but all of them: what nobody looks at is made too.
  sed -i 's/^        self\.doc\.want(if all { usize::MAX } else { page\.max(awaited)\.saturating_add(2) });$/        self.doc.want(if all || page.max(awaited) < usize::MAX { usize::MAX } else { 0 });/' crates/viewer/src/desk.rs
}
plant_eps_box_not_believed() {
  sed -i 's/^    found\.is_eps = lines\.next()\.is_some_and(/    found.is_eps = lines.next().is_none_or(/' crates/ps-run/src/comments.rs
}
plant_wrapping_judged_differently() {
  sed -i 's/^    let mut rest = window\.strip_prefix(b"\\x04")\.unwrap_or(window);$/    let mut rest = window;/' crates/viewer/src/lib.rs
}
plant_ps_failed_glyph_not_given_up() {
  # What a font's procedure drew before it failed goes on being recorded as a glyph.
  sed -i 's/^            if matches!(frame, Frame::Built { \.\. }) {$/            if matches!(frame, Frame::Built { .. }) \&\& self.frames.is_empty() {/' crates/ps-lang/src/machine.rs
}
plant_ps_letters_of_one_size() {
  # A kept glyph goes on the page at the size it was drawn at, and not at the text's.
  sed -i 's/^    let to = back\.then(own)\.then(&level);$/    let to = back.then(\&back.invert().unwrap_or(*own)).then(\&level);/' crates/ps-lang/src/ops/show.rs
}
plant_ps_image_never_filled_up() {
  # An image whose data ends early is ended there, and is shorter than it says.
  sed -i -E 's/^( +)while left > 0 \{$/\1while left > u64::MAX - 1 {/' crates/ps-page/src/lib.rs
}
plant_ps_font_box_is_an_array() {
  sed -i 's/^        ("FontBBox", Object::procedure(bounds)),$/        ("FontBBox", Object::array(bounds)),/' crates/ps-lang/src/standard.rs
}
plant_ps_failed_image_goes_on() {
  sed -i '/if matches!(frame, Frame::Image(_)) {/,/^            }$/s/self\.graphics\.page\.end_image();/self.graphics.page.samples(\&[]);/' crates/ps-lang/src/machine.rs
}
plant_ps_jpeg_runs_on() {
  # The end of a JPEG file is not seen: the program behind it is taken for part of it.
  sed -i 's/^                0xD9 => Self::End,$/                0xD9 if !in_scan => Self::End,/' crates/ps-lang/src/decode/pictures.rs
}
plant_ps_ink_not_asked() {
  sed -i 's/^    if let Some(procedure) = ink {$/    if let Some(procedure) = ink.filter(|_| inks.is_empty()) {/' crates/ps-lang/src/ops/colour.rs
}
plant_ps_pattern_moves_along() {
  # A pattern lies where the matrix is when it is used, and not where it was made.
  sed -i 's/^    let units = Transform::new(scale, 0\.0, 0\.0, scale, 0\.0, 0\.0);$/    let units = Transform::new(scale, 0.0, 0.0, scale, scale * 10.0, 0.0);/' crates/ps-lang/src/ops/colour.rs
}
plant_ps_any_procedure_is_arithmetic() {
  # What PDF's calculator does not know goes into the page all the same.
  sed -i 's/^            Object::Operator(op) if CALCULATES\.contains(&super::name_of(op)) => {$/            Object::Operator(op) if !CALCULATES.is_empty() => {/' crates/ps-lang/src/ops/shading.rs
}
plant_ps_lines_as_wide_as_pixels() {
  # A mask of one by one is drawn as an image, which fills every pixel it touches.
  sed -i 's/if let (Samples::Mask { painted }, 1, 1) = /if let (Samples::Mask { painted }, 1, 0) = /' crates/ps-page/src/lib.rs
}
plant_ps_transfer_without_effect() {
  sed -i 's/^        self\.look\.curves\.as_ref()\.map_or(colour, |curves| curves\.colour(colour))$/        self.look.curves.as_ref().map_or(colour, |curves| curves.colour(colour))/; s/^        let colour = self\.look\.colour;$/        let colour = self.look.colour;\n        if self.look.curves.is_some() {\n            return colour;\n        }/' crates/ps-lang/src/graphics.rs
}
plant_ps_bound_again() {
  # A procedure that was bound before is bound once more, where its names may mean something else.
  sed -i 's/^                    let access = Access::ReadOnly;$/                    let access = Access::Unlimited;/' crates/ps-lang/src/ops/data.rs
}
plant_ps_font_files_without_end() {
  # A TrueType font whose strings are one large one many times over is put together, however long it is.
  sed -i 's/^    if length > MAX_FILES {$/    if length > MAX_FILES << 10 {/' crates/ps-lang/src/ops/glyph.rs
}
plant_ps_maps_without_end() {
  # The character maps of a program are kept beside its memory, and nobody counts them.
  sed -i 's/^        if self\.ranges > MAX_RANGES {$/        if self.ranges > MAX_RANGES << 12 {/' crates/ps-lang/src/faces.rs
}
plant_ps_odd_byte_kept() {
  # The byte that fills a string up is taken for a part of the TrueType file.
  sed -i 's/usize::try_from(part\.len() & !1)/usize::try_from(part.len())/' crates/ps-lang/src/ops/glyph.rs
}
plant_ps_metrics_added() {
  # The advance that a font's Metrics states is added to the glyph's own.
  sed -i 's/^        self\.advance = metrics\.advance;$/        self.advance = self.advance + metrics.advance;/' crates/ps-lang/src/outlines.rs
}
plant_cid_letters_as_wide_as_kanji() {
  # Which glyphs of a character collection have a width of their own is turned round.
  sed -i 's/} else if cid < self\.first_wide {/} else if cid > self.first_wide {/' crates/cmap/src/predefined.rs
}
plant_ps_eexec_reads_ahead() {
  # An eexec that reads from another filter takes a chunk, and what stands behind the font is lost with it.
  sed -i 's/let ahead = if self\.is_eexec_of_a_filter(id) { 1 }/let ahead = if self.is_eexec_of_a_filter(id) { 64 }/' crates/ps-lang/src/files.rs
}
plant_ps_mask_turned_round() {
  # The places that the image over another masks out are the ones that are painted.
  sed -i 's/painted: decode\.first()\.is_some_and(|v| \*v >= 0\.5) };/painted: decode.first().is_none_or(|v| *v < 0.5) };/' crates/ps-lang/src/ops/image.rs
}
plant_ps_mask_cut_short_paints() {
  # What never came of a mask is painted.
  sed -i 's/let blank = if stencil\.painted { 0 } else { u8::MAX };/let blank = if stencil.painted { u8::MAX } else { 0 };/' crates/ps-page/src/lib.rs
}
plant_ps_masks_without_end() {
  # A mask is held until its image is there, however large it says that it is.
  sed -i 's/^    if mask\.length() > MAX_MASK {$/    if mask.length() > MAX_MASK << 20 {/' crates/ps-lang/src/ops/image.rs
}
plant_ps_widths_of_the_shapes() {
  # A standard font's glyphs are as wide as the shapes that stand in for Adobe's, and not as Adobe's.
  sed -i 's/Some(width) if own > 0\.0 \&\& /Some(width) if own < 0.0 \&\& /' crates/ps-lang/src/standard.rs
}
plant_ps_reads_uncounted() {
  # Whoever reads a string or an array of the program's has to think of charging for it himself.
  sed -i 's/self\.read\.set(self\.read\.get()\.saturating_add(u64::from(units)));/self.read.set(self.read.get().saturating_add(u64::from(units) \/ 4096));/' crates/ps-lang/src/memory.rs
}
plant_ps_frames_hold_without_end() {
  # The texts that are being shown, one within the other, are copies that nobody counts.
  sed -i 's/if grows && self\.shelf\.0\.get() > MOST {/if grows \&\& self.shelf.0.get() > MOST << 20 {/' crates/ps-lang/src/held.rs
}
plant_glyphs_of_millions_of_moves() {
  # A byte or two of a glyph's program make an operation of 56, as often as the fuel allows.
  sed -i 's/^pub(crate) const MAX_OPS: usize = 1 << 18;$/pub(crate) const MAX_OPS: usize = 1 << 30;/' crates/font/src/lib.rs
}
plant_cff_lists_multiply() {
  # Every font DICT of a small file may name a long list of subroutines, and each is held.
  sed -i 's/^const MAX_SUBRS: usize = 1 << 18;$/const MAX_SUBRS: usize = 1 << 40;/' crates/font/src/cff.rs
}
plant_ps_restore_under_a_glyph() {
  # A glyph's own procedure goes back to before the text that shows it, and the font it is of is gone.
  sed -i 's/|saves| Some(saves) > before/|n| n > 999 \&\& Some(n) > before/' crates/ps-lang/src/ops/data.rs
}
plant_ps_mask_outlives_its_page() {
  sed -i '/^        self\.stencil = None;$/d' crates/ps-page/src/lib.rs
}
plant_ps_no_room_no_word() {
  # What has no room is left out, and the page counts as whole.
  sed -i 's/^        self\.is_full |= needed > self\.paper\.room();$/        self.is_full |= needed > self.paper.room().saturating_mul(1 << 20);/' crates/ps-page/src/lib.rs
}
plant_ps_pattern_takes_anothers_drawing() {
  sed -i 's/= self\.patterns\.get_mut(number)\.and_then(Rc::get_mut) {/= self.patterns.get_mut(number ^ 1).and_then(Rc::get_mut) {/' crates/ps-lang/src/graphics.rs
}
plant_replaced_helper_counts_as_crashed() {
  # Four hungry pages, and every page after them is given up.
  sed -i 's/^            if !std::mem::take(&mut self\.is_replaced) {$/            if !std::mem::take(\&mut self.is_replaced) || self.respawns < u32::MAX {/' crates/viewer/src/document.rs
}
plant_zip_leaves_room_between_entries() {
  # Another file could stand there, which other readers find.
  perl -0pi -e 's/if !r\.is_at_end\(\) \{(\n +return refused\("something lies between two entries"\))/if r.remaining() > 64 {$1/' crates/zip/src/local.rs
}
plant_zip_headers_may_differ() {
  # One reader shows what the directory names, another what stands beside the data.
  perl -0pi -e 's/if header\.name != listed\.name (\|\| .*)\n +\{/if header.name < listed.name $1 {/' crates/zip/src/local.rs
}
plant_zip_hides_bytes_behind_data() {
  # Bytes behind the packed data of an entry are passed over, where another reader may see something.
  sed -i 's/None if used != entry\.packed\.len() => {/None if used > entry.packed.len() => {/' crates/zip/src/lib.rs
}
plant_xps_takes_the_first_of_two_starts() {
  # Two documents in one file: which is shown depends on who opens it.
  sed -i 's/if found\.is_some() {$/if found.is_some() \&\& ids.is_empty() {/' crates/xps-syntax/src/package.rs
}
plant_xps_property_said_twice() {
  # Fill as an attribute and as an element: one of them is what the reader does not see.
  sed -i 's/^            if twice {$/            if twice \&\& self.markup == 0 {/' crates/xps-syntax/src/markup.rs
}
plant_xps_leaves_out_what_it_does_not_know() {
  # What it cannot read is not shown, and nobody is told.
  sed -i 's/if self\.knows(namespace) || !self\.may_ignore(namespace)? {/if self.knows(namespace) {/' crates/xps-syntax/src/markup.rs
}
plant_zip_hides_an_entry_in_data() {
  # Who reads from the front finds another page behind the end of the data than the directory has.
  sed -i 's/^    if !has_other {$/    if !has_other || listed.size > 0 {/' crates/zip/src/local.rs
}
plant_xps_inner_dictionary_leaks() {
  # A name within a canvas of a dictionary paints the page.
  sed -i 's/if !(reading\.is_remote \&\& reading\.open\.is_empty()) {/if !reading.is_remote {/' crates/xps-syntax/src/markup.rs
}
plant_xps_namespaces_of_any_length() {
  # Comparing long names took 300 times what was charged.
  sed -i 's/if namespace\.len() > MAX_NAMESPACE {/if namespace.len() > MAX_NAMESPACE * 1000 {/' crates/xps-syntax/src/markup.rs
}
plant_nib_miter_is_dropped() {
  # A miter that is too long becomes a bevel, as in PDF.
  sed -i 's|let on = half \* (limit - cos_half) / sin_half;|let on = 0.0 * half * (limit - cos_half) / sin_half;|' crates/raster/src/nib.rs
}
plant_nib_has_a_least_width() {
  # Hairlines are drawn a pixel wide, five times too heavy.
  sed -i 's|let half = nib\.width / 2\.0;|let half = nib.width.max(1.0 / stretch) / 2.0;|' crates/raster/src/nib.rs
}
plant_gradient_takes_the_larger_circle() {
  # Where circles overlap the largest is taken, as two other readers do.
  sed -i 's|let below = across + inside\.max(0\.0)\.sqrt();|let below = across - inside.max(0.0).sqrt();|' crates/raster/src/brush.rs
}
plant_xps_clip_grows_to_whole_pixels() {
  # The edge of a clip is PDF's, and not that of the shape.
  sed -i 's|if let Some(area) = whole_pixels(path, ctm, width, height) {|if let Some(area) = device_rect(path, ctm).or(whole_pixels(path, ctm, width, height)) {|' crates/raster/src/lib.rs
}
plant_xps_overlap_is_darker() {
  # Fill and stroke of a half opaque path are laid on the page one after the other.
  sed -i 's/!(has(Attribute::Fill) \&\& has(Attribute::Stroke))/!(has(Attribute::Fill) \&\& has(Attribute::StrokeDashCap))/' crates/xps-page/src/paint.rs
}
plant_xps_font_takes_any_map() {
  # The last map that a font lists says which glyph a letter is.
  sed -i 's/best\.is_none_or(|(known, \.\.)| rank > known)/best.is_none_or(|(known, ..)| rank > 0 || rank > known)/' crates/font/src/opentype.rs
}
plant_xps_shows_half_a_page() {
  # A page that takes too much is shown as far as it came: what covers a sentence may come last.
  sed -i 's/^    painter\.content(page\.root, to_device, \&Clip::none())?;$/    painter.content(page.root, to_device, \&Clip::none()).unwrap_or_default();/' crates/xps-page/src/paint.rs
}
plant_picture_of_another_kind_is_taken() {
  # A picture is what its bytes say, whatever the package says: two readers could see two.
  sed -i 's/if kind == Kind::Jpeg \&\& is_jpeg(\&data) {/if is_jpeg(\&data) {/' crates/xps-page/src/pictures.rs
  sed -i 's/} else if kind == Kind::Png \&\& is_png(\&data) {/} else if is_png(\&data) {/' crates/xps-page/src/pictures.rs
}
plant_picture_past_the_first_directory() {
  # Of a TIFF file whose first picture says that it is a small copy, the next is shown.
  sed -i 's/^        \*next = \[0; 4\];$/        *next = u32::from_le_bytes(*next).to_le_bytes();/' crates/picture/src/directory.rs
}
plant_picture_stays_small() {
  # A photo first seen small is not decoded again when it is seen large.
  sed -i 's/Some(Some(image)) => !image\.is_too_small(units),/Some(Some(image)) => image.is_too_small(units) || !image.is_too_small(units),/' crates/xps-page/src/pictures.rs
}
plant_picture_takes_the_profile_within() {
  # The profile beside a picture does not go before the one within.
  sed -i 's/^    if is_done {$/    if is_done \&\& is_off_colour {/' crates/xps-page/src/pictures.rs
}
plant_picture_decoding_is_free() {
  # What decoding a PNG took is not charged.
  sed -i '/let image = paranoid_png::decode_metered/{n;s/budget\.spend(work)?;/budget.spend(work.min(1))?;/}' crates/picture/src/lib.rs
}
plant_picture_rows_begin_a_pixel_late() {
  # Pictures that stand upright are laid on the page half a pixel off.
  sed -i 's/let within = scale \* (f(at) + (i + 0\.5) \* step) + place;/let within = scale * (f(at) + (i + 1.0) * step) + place;/' crates/raster/src/rows.rs
}
plant_xps_broken_glyph_vanishes() {
  # A glyph that the font has not is drawn as a box, and nobody is told.
  sed -i 's/letters\.is_whole = false;/letters.is_whole = true;/' crates/xps-page/src/text.rs
}
plant_xps_geometry_is_free() {
  # The points of a shape are not paid for when a resource is used again.
  sed -i 's/budget\.spend_usize(tree\.weight(segment)\.saturating_mul(READ_WORK))?;/budget.spend_usize(READ_WORK)?;/' crates/xps-page/src/shapes.rs
  sed -i 's/budget\.spend_usize(whole\.len()\.saturating_mul(SEGMENT_WORK))?;/budget.spend_usize(SEGMENT_WORK)?;/' crates/xps-page/src/shapes.rs
}
plant_xps_layers_without_bound() {
  # What is painted apart may take any memory.
  sed -i 's/^const MOST_LAYERS: u64 = 512 << 20;/const MOST_LAYERS: u64 = 512 << 40;/' crates/xps-page/src/paint.rs
}
plant_xps_cluster_goes_on() {
  # A cluster may have more glyphs than are named.
  sed -i 's/if left? > 0 {/if left? > u32::MAX - 1 {/' crates/xps-page/src/text.rs
}
plant_nib_reach_is_short() {
  # A stroke is taken to reach no further than its miters, though the corners of one cut off lie further out.
  sed -i 's/{ self\.limit()\.hypot(1\.0) }/{ self.limit().hypot(0.0) }/' crates/raster/src/nib.rs
}
plant_xps_tiles_have_seams() {
  # Tiles drawn one by one have soft edges, through which the page shows.
  sed -i 's/Some(tile) if tiling\.repeat != Repeat::None => (tile, Transform::IDENTITY),/Some(tile) if tiling.repeat == Repeat::None => (tile, Transform::IDENTITY),/' crates/xps-page/src/paint.rs
}
plant_xps_sideways_leans_up() {
  # Slanted letters on their side lean the other way.
  sed -i 's/Transform::new(1\.0, -lean, 0\.0, 1\.0, 0\.0, 0\.0)/Transform::new(1.0, lean, 0.0, 1.0, 0.0, 0.0)/' crates/xps-page/src/text.rs
}
plant_picture_part_bleeds() {
  # A part of a picture is made smaller together with what lies beside it.
  sed -i 's/^const FEWEST: f64 = 8\.0;/const FEWEST: f64 = 0.0;/' crates/raster/src/brush.rs
}
plant_xps_bottom_link_counts() {
  # Of links over each other the lowest is followed, which nobody sees.
  sed -i 's/self\.links\.iter()\.rposition(|link| {/self.links.iter().position(|link| {/' crates/xps-page/src/reading.rs
}
plant_xps_name_of_another_document() {
  # A name is looked for in all documents, though the one that is meant has it.
  sed -i 's/places\.named(fragment, range)\.or_else/places.named(fragment, (0, range.0)).or_else/' crates/xps-syntax/src/navigate.rs
}
plant_xps_cluster_is_narrow() {
  # A letter shown by two glyphs is only as wide as the last of them for who selects it.
  sed -i 's/stand\.wide += advance;/stand.wide = advance;/' crates/xps-page/src/text.rs
}
plant_text_of_the_page_before() {
  # What was asked of one page is answered with the text of the one before.
  sed -i 's/if !reading\.is_of(page) {/if !reading.is_of(page) \&\& reading.text.is_empty() {/' crates/xps-render/src/lib.rs
}
plant_password_window_on_the_bus() {
  # The window that asks for a password connects to an input method, which is another program.
  sed -i 's/^const NO_INPUT_METHOD: &str = "none";$/const NO_INPUT_METHOD: \&str = "ibus";/' crates/viewer/src/ask.rs
}
plant_picture_squeezed_is_blurred() {
  # A picture made smaller one way is made smaller the other way with it.
  sed -i 's/(\*least >= enough || too_much(\*step))/(*least >= enough || *step >= enough || too_much(*step))/' crates/raster/src/brush.rs
}
plant_xps_layer_misses_the_stroke() {
  # The layer a path is painted on has room for its filling only.
  sed -i 's/^        for within in both {$/        for within in both.into_iter().take(1) {/' crates/xps-page/src/paint.rs
}
plant_sandbox_not_pinned() {
  # Seven digits are enough for cargo, and for whoever finds another commit that begins so.
  sed -i -E 's/^(paranoid-sandbox = .* rev = "[0-9a-f]{7})[0-9a-f]{33}"/\1"/' Cargo.toml
}
plant_helper_starts_its_own_way() {
  sed -i 's/^    unsafe { confined::run(&ARENA, serve) }$/    unsafe { confined::run(\&ARENA, |c| if c.fds == 0 { Ok(()) } else { serve(c) }) }/' crates/ps-run/src/main.rs
}
plant_starved_helper_says_nothing() {
  # A helper that ran out of memory shows half a page, though the pages before it are to blame.
  sed -i 's/^                is_used |= alone\.is_some();$/                is_used \&= alone.is_some();/' crates/pdf-render/src/main.rs
}
plant_proof_without_overflow_checks() {
  # In the proof's own crate only: CP-3 and the helpers keep theirs, and no earlier step can see it.
  printf '[profile.release.package.paranoid-sandbox-proof]\noverflow-checks = false\n' > .cargo/config.toml
}
plant_place_kept_unasked() {
  # Every page that is shown is written down.
  sed -i 's/^    pub(crate) fn keep(&mut self, shown: Shown) -> Result<(), String> {$/&\n        if !self.keeper.is_on() {\n            self.toggle_keeper()?;\n        }/' crates/viewer/src/desk.rs
}
plant_place_of_any_document_of_that_size() {
  sed -i 's/^        self\.kept = like\.into_iter()\.find(|entry| entry\.mark == mark);$/        self.kept = like.into_iter().find(|entry| entry.mark.size == mark.size);/' crates/viewer/src/keeper.rs
}
plant_place_file_read_whole() {
  sed -i 's/^const MOST_BYTES: u64 = 64 << 10;$/const MOST_BYTES: u64 = 64 << 30;/' crates/viewer/src/keeper.rs
}
plant_place_file_for_everybody() {
  sed -i 's/^const FILE_MODE: u32 = 0o600;$/const FILE_MODE: u32 = 0o644;/' crates/viewer/src/keeper.rs
}
plant_place_not_gone_to() {
  sed -i 's/^    let page = left\.filter(|page| \*page < doc\.pages())\.unwrap_or(0);$/    let page = left.filter(|page| *page > doc.pages()).unwrap_or(0);/' crates/viewer/src/run.rs
}
plant_place_of_a_page_to_come_lost() {
  sed -i 's/^    let awaited = left\.filter(.*);$/    let awaited = None;/' crates/viewer/src/run.rs
}
plant_gradient_keeps_its_stops() {
  # Never the next two, only those before.
  sed -i 's/^        self\.start <= place && place < self\.end$/        self.start <= place \&\& self.start < self.end/' crates/raster/src/brush.rs
}
plant_gradient_light_keeps_its_byte() {
  sed -i 's/^            if !(is_above && is_below) {$/            if !(is_above || is_below) {/' crates/raster/src/brush.rs
}
plant_zip_book_has_a_second_name() {
  sed -i 's/ == crc && own == name) {$/ == crc \&\& own <= name) {/' crates/zip/src/local.rs
}
plant_zip_book_names_any_bytes() {
  # Control characters in a name are let through.
  sed -i 's/if name\.chars()\.any(|c| c\.is_control() || /if name.chars().any(|c| /' crates/zip/src/names.rs
}
plant_epub_lock_passed_over() {
  sed -i 's/Some(Scramble::of(algorithm)\.ok_or(Error::Locked)?);$/Some(Scramble::of(algorithm).unwrap_or(Scramble::Idpf));/' crates/epub-syntax/src/package.rs
}
plant_epub_scrambled_chapter_passes() {
  sed -i 's/!matches!(part\.kind, Kind::Font | Kind::Other)/matches!(part.kind, Kind::Style)/' crates/epub-syntax/src/package.rs
}
plant_epub_accents_make_two_names() {
  # Names are compared as if all were ASCII.
  sed -i 's/^    if name\.is_ascii() {$/    if !name.is_empty() {/' crates/epub-syntax/src/names.rs
}
plant_epub_two_parts_with_one_mark() {
  sed -i 's/\.any(|(a, b)| a\.id == b\.id)/.any(|(a, b)| a.id == b.id \&\& a.part == b.part)/' crates/epub-syntax/src/package.rs
}
plant_epub_lists_bring_rules() {
  sed -i "s/^            (None, '\[') => return true,\$/            (None, '[') => return quote.is_some(),/" crates/epub-syntax/src/lib.rs
}
plant_epub_is_an_xps_too() {
  sed -i 's/if book\.find("_rels\/\.rels")?\.is_some() {/if book.find("_rels\/none")?.is_some() {/' crates/epub-syntax/src/package.rs
}
plant_epub_fallbacks_not_followed() {
  # The first alone is looked at, and none of its fallbacks.
  sed -i 's/^const MAX_FALLBACKS: usize = 16;$/const MAX_FALLBACKS: usize = 1;/' crates/epub-syntax/src/package.rs
}
plant_epub_address_leaves_the_book() {
  # A slash that is written as %2F makes two parts of one.
  sed -i "s/matches!(c, '\/' | '\\\\\\\\'))/matches!(c, '\\\\\\\\'))/" crates/epub-syntax/src/names.rs
}
plant_epub_scripts_are_text() {
  sed -i 's/^    matches!(name, "script" | "template")$/    matches!(name, "template")/' crates/epub-syntax/src/tree.rs
}
plant_epub_fault_shows_half_a_block() {
  # What was open where the fault is counts as whole. (What stands before it has a lower number.)
  sed -i 's/take_while(|child| Some(\*child) != broken);$/take_while(|child| Some(*child) <= broken);/' crates/epub-syntax/src/tree.rs
}
plant_epub_part_of_a_table_shows() {
  sed -i 's/^            | "fieldset"$/            | "table"\n            | "fieldset"/' crates/epub-syntax/src/tree.rs
}
plant_epub_chapter_brings_rules() {
  sed -i 's/^                Event::Doctype(_) if crate::has_own_rules(text, event\.at) => {$/                Event::Doctype(_) if text.len() < event.at => {/' crates/epub-syntax/src/tree.rs
}
plant_epub_reading_is_free() {
  sed -i 's/^            if reader\.work() > meter\.left() {$/            if reader.work() == u64::MAX {/' crates/epub-syntax/src/tree.rs
}
plant_epub_headings_without_end() {
  sed -i 's/^        if self\.found\.len() >= MAX_HEADINGS {$/        if self.found.len() > 2 * MAX_HEADINGS {/' crates/epub-syntax/src/contents.rs
}
plant_xps_is_a_book_too() {
  sed -i 's/if package\.find("META-INF\/container\.xml")\.is_some() {/if package.find("META-INF\/none").is_some() {/' crates/xps-syntax/src/package.rs
}
plant_css_wrong_selector_spoils_itself_only() {
  # The standard drops the whole rule; so what stood before the wrong one counts.
  sed -i 's/let Some(selector) = reading\.selector()? else { return Ok(None) };/let Some(selector) = reading.selector()? else { return Ok(Some(all)) };/' crates/css/src/selector.rs
}
plant_css_child_is_any_within() {
  sed -i 's/Joint::Child => parent\.own\.has(before),/Joint::Child => parent.own.has(before) || parent.around.has(before),/' crates/css/src/matching.rs
}
plant_css_elders_are_forgotten() {
  sed -i '/^            parent\.children\.add(&own);$/d' crates/css/src/matching.rs
}
plant_css_important_is_nothing() {
  sed -i 's/\.chain(marked(false))\.chain(marked(true))/.chain(marked(true)).chain(marked(false))/' crates/css/src/matching.rs
}
plant_css_own_rules_win_by_weight() {
  sed -i 's/(found\.block >= self\.own, found\.weight, found\.block)/(false, found.weight, found.block)/' crates/css/src/matching.rs
}
plant_css_matching_is_free() {
  sed -i 's/^            spend(meter, units(list\.len(), PART_WORK))?;$/            spend(meter, units(0, PART_WORK))?;/' crates/css/src/matching.rs
}
plant_css_styles_are_free() {
  sed -i 's/^const SET_WORK: u64 = 20;$/const SET_WORK: u64 = 0;/' crates/css/src/style.rs
}
plant_css_brackets_without_end() {
  sed -i 's/^const MAX_DEPTH: usize = 64;$/const MAX_DEPTH: usize = 1 << 40;/' crates/css/src/sheet.rs
}
plant_css_print_is_a_page_too() {
  sed -i 's/fits &= kind\.eq_ignore_ascii_case("all") || kind\.eq_ignore_ascii_case("screen");/fits \&= !kind.is_empty();/' crates/css/src/sheet.rs
}
plant_css_typewriter_shrinks_twice() {
  sed -i 's/if !style\.has_fixed_letters && style\.is_typewriter() != parent\.is_typewriter() {/if !style.has_fixed_letters \&\& style.is_typewriter() {/' crates/css/src/style.rs
}
plant_css_lengths_without_end() {
  sed -i 's/^    pub const MOST: Self = Self(1_000_000 \* Self::PARTS);$/    pub const MOST: Self = Self(i32::MAX);/' crates/css/src/value.rs
}
plant_look_sheets_the_other_way_round() {
  sed -i 's/for (part, sheet) in last\.into_iter()\.rev() {/for (part, sheet) in last {/' crates/epub-page/src/sheets.rs
}
plant_look_sheets_without_end() {
  sed -i 's/^const MAX_SHEETS: usize = 64;$/const MAX_SHEETS: usize = 1 << 24;/' crates/epub-page/src/sheets.rs
}
plant_look_styles_shared_with_strangers() {
  # Elements by the same rules look alike, whatever they are in.
  sed -i 's/self\.style((parent, found, said), &sets, meter)?/self.style((parent.min(1), found, said), \&sets, meter)?/' crates/epub-page/src/styled.rs
}
plant_look_attributes_shared() {
  sed -i 's/let is_common = hints\.is_empty();/let is_common = hints.len() < 9;/' crates/epub-page/src/styled.rs
}
plant_look_cells_of_the_outer_table() {
  sed -i 's/^            if name == "table" \&\& is_known {$/            if name == "table" \&\& is_known \&\& open.len() < 4 {/' crates/epub-page/src/styled.rs
}
plant_boxes_line_goes_on_without_its_elements() {
  # After a block within it an element is open no more.
  sed -i 's/^        for (style, node) in \&flow\.open {$/        for (style, node) in flow.open.iter().skip(1) {/' crates/epub-page/src/boxes.rs
}
plant_boxes_spaces_pile_up() {
  sed -i 's/^        (flow\.after_space, flow\.has_ink, flow\.at_word) = (true, false, true);$/        (flow.after_space, flow.has_ink, flow.at_word) = (true, true, true);/' crates/epub-page/src/boxes.rs
}
plant_boxes_text_is_free() {
  sed -i 's/^const BYTE_WORK: u64 = 8;$/const BYTE_WORK: u64 = 0;/' crates/epub-page/src/boxes.rs
}
plant_boxes_styles_add_without_end() {
  sed -i 's/^const MAX_ADDED_ALL: usize = 1 << 20;$/const MAX_ADDED_ALL: usize = 1 << 40;/' crates/epub-page/src/boxes.rs
}
plant_boxes_span_what_they_like() {
  sed -i 's/^const MAX_COLUMNS: u32 = 1000;$/const MAX_COLUMNS: u32 = 100_000;/' crates/epub-page/src/boxes/tables.rs
}

plant_fonts_of_any_weight() {
  perl -0pi -e 's/if distance\(says\.weight\.clone\(\), weight\) != best/if distance(says.weight.clone(), weight) < best/' crates/epub-page/src/fonts.rs
}
plant_fonts_for_all_characters() {
  perl -0pi -e 's/is_for && self\.face/(is_for || own.is_some()) && self.face/' crates/epub-page/src/fonts.rs
}
plant_fonts_read_free() {
  perl -0pi -e 's/bytes\.saturating_mul\(BYTE_WORK\)/bytes.min(BYTE_WORK)/' crates/epub-page/src/fonts.rs
}
plant_fonts_first_file_or_none() {
  # What is no font is taken for one, and the next file is never tried.
  sed -i 's/^    Ok(Face::parse(&data, 0)\.is_ok()\.then_some(data))$/    Ok(Some(data))/' crates/epub-page/src/fonts.rs
}
plant_ends_as_the_annex_has_them() {
  sed -i "s/^            \&\& let Some(may) = pair(first, last, c)$/            \&\& let Some(may) = pair(first, last, c).filter(|may| !may)/" crates/epub-page/src/ends.rs
}
plant_ends_are_free() {
  sed -i 's/^const CHARACTER_WORK: u64 = 20;$/const CHARACTER_WORK: u64 = 0;/' crates/epub-page/src/ends.rs
}
plant_flow_later_floats_go_first() {
  sed -i 's/^                            let waits = last\.is_some_and(|(_, float)| !float\.2);$/                            let waits = last.is_some_and(|(at, _)| *at > number);/' crates/epub-page/src/flow/lines.rs
}
plant_flow_float_ends_too_early() {
  # A float seems to end ten pixels higher than it does.
  sed -i 's/^        let bottom = y\.saturating_add(height\.max(0));$/        let bottom = y.saturating_add(height.saturating_sub(640));/' crates/epub-page/src/flow/floats.rs
}
plant_flow_letters_are_free() {
  sed -i 's/^const FUEL_WORK: u64 = 64;$/const FUEL_WORK: u64 = 1;/; s/^const UNIT_WORK: u64 = 200;$/const UNIT_WORK: u64 = 0;/' crates/epub-page/src/paragraph.rs
}
plant_flow_widths_asked_again() {
  # What stands in itself over and over is measured twice at each level.
  sed -i 's/^        self\.widths\.0\.insert(id, found);$/        if found.0 > found.1 {\n            self.widths.0.insert(id, found);\n        }/' crates/epub-page/src/flow/widths.rs
}
plant_flow_cells_leave_their_group() {
  sed -i 's/if rows == 0 { left } else { rows\.min(left) };$/if rows == 0 { left } else { rows };/' crates/epub-page/src/flow/tables.rs
}
plant_css_lengths_are_rounded() {
  sed -i 's/^        let parts = (parts + SLACK\.copysign(parts))\.trunc();$/        let parts = (parts + SLACK.copysign(parts)).round();/' crates/css/src/value.rs
}
plant_pages_cut_through_floats() {
  # Only what comes right before counts, and not what reaches further down.
  sed -i 's/^                Some(before) if before\.bottom > thing\.bottom => Some(before),$/                Some(before) if before.bottom > Down::MAX - 1 => Some(before),/' crates/epub-page/src/pages.rs
}
plant_pages_lose_lines_of_cells() {
  sed -i 's/^        let is_left = |thing: \&\&Thing| thing\.bottom > page\.to \&\& thing\.top > page\.from;$/        let is_left = |thing: \&\&Thing| thing.top >= page.to;/' crates/epub-page/src/pages.rs
}
plant_pages_without_end() {
  sed -i 's/^            if pages\.len() >= MAX_PAGES {$/            if pages.len() > MAX_PAGES * 1000 {/' crates/epub-page/src/pages.rs
}
plant_flow_floats_do_not_wait() {
  # A float at the top of a box stands where the box would without the margins to come.
  sed -i 's/^            if at\.first\.is_some() {$/            if at.y >= 0 {/' crates/epub-page/src/flow/lines.rs
}
plant_flow_hidden_spaces_end_a_line() {
  sed -i 's/^                if unit\.end != Break::No \&\& number > start \&\& place\.at > fine(indent) {$/                if unit.end != Break::No \&\& number > start {/' crates/epub-page/src/flow/lines.rs
}
plant_flow_chinese_is_not_filled() {
  sed -i "s/^    matches!(c, ' ' | '\\\\u{A0}') || is_ideograph(c) || next\.is_some_and(is_ideograph)$/    matches!(c, ' ' | '\\\\u{A0}') || (is_ideograph(c) \&\& next.is_none())/" crates/epub-page/src/paragraph.rs
}
plant_flow_shifts_nothing() {
  # What is painted beside its place has its lines left behind.
  sed -i 's/^            lines: self\.lines\.\.out\.lines\.len(),$/            lines: self.lines..self.lines,/' crates/epub-page/src/flow.rs
}
plant_flow_tables_never_smaller() {
  sed -i 's/^const SMALLEST: f64 = 0\.6;$/const SMALLEST: f64 = 1.0;/' crates/epub-page/src/flow.rs
}
plant_pages_heads_once() {
  sed -i 's/^        let before = self\.heads\.partition_point(|head| head\.bottom <= from);$/        let before = self.heads.partition_point(|head| head.bottom <= from \&\& head.end < from);/' crates/epub-page/src/pages.rs
}
plant_paint_every_line_on_every_page() {
  sed -i 's/^            self\.page\.shows(top, bottom)$/            self.page.shows(top, bottom) || top <= bottom/' crates/epub-page/src/walk.rs
}
plant_paint_hidden_shown() {
  sed -i 's/^            if style\.is_visible {$/            if style.is_visible || !text.is_empty() {/; s/^            let style = self\.styled\.style_of(stretch\.style);$/&\n            let text = self.boxes.text(stretch.start, stretch.end.saturating_sub(stretch.start));/' crates/epub-page/src/paint.rs
}
plant_paint_spaces_not_filled() {
  sed -i 's/^            let filled = if opens { stretch\.wider\.pixels() } else { 0\.0 };$/            let filled = if opens { stretch.wider.pixels() \/ 9.0 } else { 0.0 };/' crates/epub-page/src/paint/letters.rs
}
plant_paint_borders_blurred() {
  # Borders are as wide as is said, and not whole pixels.
  sed -i 's/(width \* scale)\.floor()\.max(1\.0)/width * scale/' crates/epub-page/src/paint/borders.rs
}
plant_paint_ground_forgotten() {
  sed -i 's/^        if colour\.alpha > 0 {$/        if colour.alpha > 0 \&\& look.scale < 0.0 {/' crates/epub-page/src/paint.rs
}
plant_paint_shifts_do_not_end() {
  sed -i 's/^        if let Some(end) = all\.get_mut(range\.end) {$/        if let Some(end) = all.get_mut(range.end).filter(|_| range.start > range.end) {/' crates/epub-page/src/walk.rs
}
plant_reader_known_fonts_are_free() {
  sed -i 's/^            spend(meter, known\.cost)?;$/            spend(meter, known.cost.min(1))?;/' crates/epub-page/src/fonts.rs
}
plant_reader_lost_pictures_untold() {
  sed -i 's/^            self\.is_missing = true;$/            self.is_missing |= self.is_out_of_memory;/' crates/epub-page/src/shelf.rs
}
plant_reader_empty_chapter_has_no_page() {
  sed -i 's/^        } else if pages\.is_empty() {$/        } else if pages.is_empty() \&\& is_cut {/' crates/epub-page/src/reader.rs
}
plant_reader_picture_over_the_page() {
  sed -i 's/less(held, below\.max(Px::default()))/less(held, below.min(Px::default()))/' crates/epub-page/src/flow/lines.rs
}
plant_count_lost_chapter_untold() {
  # A chapter that cannot be counted leaves a page that does not say so.
  sed -i 's/^        if let Some(page) = self\.counting\.as_mut()\.map(Counting::lose) {$/        if let Some(page @ ..=0) = self.counting.as_mut().map(Counting::lose) {/' crates/viewer/src/document.rs
}
plant_count_new_helper_untold() {
  sed -i 's/^        self\.chapters\.chunks(KNOWN)\.zip(firsts)\.map(tell)\.collect()$/        self.chapters.chunks(KNOWN).zip(firsts).map(tell).take(self.chapters.len() \/ 99).collect()/' crates/viewer/src/counting.rs
}
plant_count_any_answer_taken() {
  sed -i 's/^        if self\.due\.take()\.is_none() || chapter != self\.next() {$/        if self.due.take().is_none() || chapter == u32::MAX {/' crates/viewer/src/counting.rs
}
plant_ipc_counts_unbounded() {
  sed -i 's/^                if !(1\.\.=MAX_CHAPTER_PAGES)\.contains(\&w1) || w2 > 1 {$/                if w1 == 0 || w2 > 1 {/' crates/ipc/src/lib.rs
}
plant_places_by_the_first_line() {
  # What is left out at the top of a page is counted to the one before.
  sed -i 's/partition_point(|page| page\.after <= top);$/partition_point(|page| page.from <= top);/' crates/epub-page/src/reader.rs
}
plant_places_link_has_no_end() {
  # A link goes on to the end of the chapter.
  sed -i 's/^        self\.links\.get(at)\.filter(|link| node <= link\.last)\.map(|_| at)$/        self.links.get(at).map(|_| at)/' crates/epub-page/src/places.rs
}
plant_saying_spaces_not_wider() {
  # Letters of a line that is filled are looked for where they would stand if it were not.
  sed -i 's/^            x += wide + more;$/            x += wide + more.min(0.0);/' crates/epub-page/src/saying.rs
}
plant_contents_all_at_the_beginning() {
  sed -i 's/^        if name\.is_empty() {$/        if name.is_empty() || name.len() < 1000 {/' crates/epub-page/src/reader.rs
}
plant_gif_out_of_place() {
  sed -i 's/^    for (to, from) in data\.chunks_exact_mut(row\.max(1))\.skip(top)\.zip(from) {$/    for (to, from) in data.chunks_exact_mut(row.max(1)).skip(top >> 1).zip(from) {/' crates/picture/src/lib.rs
}
plant_gif_is_free() {
  sed -i 's/^    budget\.spend(frames\.spent()\.min(max_work))?;$/    budget.spend(frames.spent().min(1))?;/' crates/picture/src/lib.rs
}
plant_reader_fixed_pages_have_margins() {
  sed -i 's/margin: 0, zoom: 1\.0 }$/margin: 9, zoom: 1.0 }/' crates/epub-page/src/reader.rs
}
plant_reader_page_of_any_size() {
  sed -i 's/^        const MOST: f64 = 10_000\.0;$/        const MOST: f64 = 60_000.0;/' crates/epub-page/src/reader.rs
}
plant_letters_lose_the_place() {
  # With larger letters the page keeps its number, and something else is on it.
  sed -i 's/^        Ok(Reply::PageIs { page: self\.page_of(chapter, page)\.ok_or(Failure::NoSuchPage)? })$/        Ok(Reply::PageIs { page: self.page_of(chapter, page >> 3).ok_or(Failure::NoSuchPage)? })/' crates/epub-render/src/lib.rs
}
plant_letters_by_any_step() {
  sed -i 's/^        let Some((_, is_dark)) = self\.look\.filter(|_| step < last) else {$/        let Some((_, is_dark)) = self.look.filter(|_| step > 0 || last > 0) else {/' crates/viewer/src/document.rs
}
plant_letters_not_kept() {
  sed -i 's/^        let look = look\.map_or_else(String::new, |(step, is_dark)| {$/        let look = look.map_or_else(String::new, |(step, is_dark)| {\n            let step = step.min(1);/' crates/viewer/src/keeper.rs
}
plant_webp_is_free() {
  sed -i 's/^    budget\.spend(work\.min(max_work))?;$/    budget.spend(work.min(1))?;/' crates/picture/src/lib.rs
}
plant_drawing_has_no_colour_of_the_text() {
  sed -i 's/^            put("color", format!("#{:02x}{:02x}{:02x}", colour\.red, colour\.green, colour\.blue));$/            put("colour", format!("#{:02x}{:02x}{:02x}", colour.red, colour.green, colour.blue));/' crates/epub-page/src/drawing.rs
}
plant_dark_pictures_have_no_paper() {
  # Black lines that are drawn on nothing are lost on a dark page.
  sed -i 's/^        if self\.is_dark \&\& picture\.has_opacity() {$/        if self.is_dark \&\& !picture.has_opacity() {/' crates/epub-page/src/paint.rs
}
plant_dark_loses_the_hue() {
  sed -i 's/^        let it = i32::from(it)\.saturating_add(by)\.clamp(0, u8::MAX\.into());$/        let it = (i32::from(it) \/ 9).saturating_add(by).clamp(0, u8::MAX.into());/' crates/epub-page/src/paint.rs
}
plant_dark_fixed_pages() {
  sed -i 's/^            let is_dark = self\.is_dark\.get() \&\& !asked\.is_fixed;$/            let is_dark = self.is_dark.get() \&\& (!asked.is_fixed || width > 1);/' crates/epub-page/src/reader.rs
}
plant_dark_until_the_helper_dies() {
  # A new helper is not told, and the next page glares.
  sed -i 's/^                    if self\.is_dark() {$/                    if self.is_dark() \&\& self.look.is_none() {/' crates/viewer/src/document.rs
}
plant_book_is_not_told() {
  sed -i 's/^    has(b"META-INF\/container\.xml") \&\& !has(b"_rels\/\.rels")$/    has(b"META-INF\/container.xml") \&\& has(b"_rels\/.rels")/' crates/xps-syntax/src/package.rs
}
plant_book_from_its_end() {
  # The other viewer gets the file as this one left it: read to its end.
  sed -i 's/^    file\.rewind()\.map_err(said)?;$/    file.seek(std::io::SeekFrom::End(0)).map_err(said)?;/' crates/viewer/src/lib.rs
}
plant_inline_drawing_is_no_drawing() {
  sed -i 's/^    let is_drawing = words\.next() == Some("image\/svg+xml");$/    let is_drawing = words.next() == Some("image\/svg");/' crates/epub-page/src/inline.rs
}
plant_css_class_letters_are_free() {
  sed -i 's/^        let of = |letters: usize| units(letters, 1)\.saturating_add(CONDITION_WORK);$/        let of = |letters: usize| units(letters, 0).saturating_add(CONDITION_WORK);/' crates/css/src/matching.rs
}
plant_css_long_selector_is_passed_over() {
  sed -i 's/^                return Err(Error::Limit("the conditions of a selector"));$/                return Ok(None);/' crates/css/src/selector.rs
}
plant_css_comment_is_a_space() {
  # As it was: a name, a comment and a name were one within the other.
  sed -i 's/^        let token = self\.token();$/        let token = if self.rest().starts_with("\/*") { Some(Token::Space) } else { self.token() };/; s/^        self\.comments();$/        if token == Some(Token::Space) {\n            self.comments();\n        }/' crates/css/src/token.rs
}
plant_css_unknown_layout_keeps_it_hidden() {
  sed -i 's/^        ("flex", Display::Block),$/        ("flex", Display::None),/' crates/css/src/reading.rs
}
plant_sheets_of_any_title() {
  sed -i 's/^            if !title\.is_empty() \&\& self\.set/            if title.len() > 99 \&\& self.set/' crates/epub-page/src/sheets.rs
}
plant_sheets_counted_after_all() {
  sed -i 's/^        self\.selectors = self\.selectors\.saturating_add(sheet\.selectors());$/        self.selectors = sheet.selectors();/' crates/epub-page/src/sheets.rs
}
plant_tree_long_value_is_not_told() {
  sed -i 's/^                self\.lacks = true;$/                self.lacks |= name.is_empty();/' crates/epub-syntax/src/tree.rs
}
plant_hidden_text_is_seen() {
  sed -i 's/^        if self\.hidden\.is_empty() {$/        if self.hidden.len() < 99 {/' crates/epub-page/src/flow.rs
}
plant_edge_is_not_told() {
  sed -i 's/^        to > self\.paper\.1 || /        to > self.paper.1 * 99.0 || /' crates/epub-page/src/pages.rs
}
plant_block_over_the_edge() {
  sed -i 's/^        if end(width\.max(least)) <= self\.limit {$/        if end(width.max(least)) <= Px::MOST {/' crates/epub-page/src/flow.rs
}
plant_drawing_of_another_size() {
  sed -i 's/^            Source::Chapter => (self\.chapter\.part, Some(\*number), Made::Drawn(wanted\.0, wanted\.1)),$/            Source::Chapter => (self.chapter.part, Some(*number), Made::Whole),/' crates/epub-page/src/shelf.rs
}
plant_picture_known_is_free() {
  sed -i 's/^            self\.budget\.spend(kept\.cost)?;$/            self.budget.spend(kept.cost.min(1))?;/' crates/epub-page/src/shelf.rs
}
plant_place_without_pictures() {
  sed -i 's/^            self\.tops\.spots\.push((block\.at\.saturating_add(number(before)), top));$/            self.tops.spots.push((block.at.saturating_add(number(before >> 9)), top));/' crates/epub-page/src/places.rs
}
plant_floats_lie_on_each_other() {
  sed -i 's/^            self\.all = vec!\[One { is_left: true, edge: Px::MOST, top, bottom }\];$/            self.all = vec![One { is_left: true, edge: Px::default(), top, bottom }];/' crates/epub-page/src/flow/floats.rs
}
plant_text_in_the_order_of_paint() {
  sed -i 's/^        self\.letters\.sort_by_key(|(byte, \.\.)| \*byte);$/        self.letters.sort_by_key(|(byte, ..)| *byte >> 24);/' crates/epub-page/src/saying.rs
}
plant_last_page_ends_with_its_lines() {
  sed -i 's/ (anchor < to || self\.page\.is_last)$/ (anchor < to || (self.page.is_last \&\& self.page.lacks))/' crates/epub-page/src/walk.rs
}
plant_dark_light_picture_behind() {
  sed -i 's/^    if onto\.is_dark {$/    if onto.is_dark \&\& style.is_clipped {/' crates/epub-page/src/paint.rs
}
plant_missing_letters_are_gaps() {
  sed -i 's/^                self\.lacks_letters = true;$/                self.lacks_letters |= em < 0.0;/' crates/epub-page/src/paint/letters.rs
}
plant_spine_of_anything() {
  sed -i 's/^            (PACKAGE, "itemref") if depth == ITEM \&\& self\.within == List::Spine => {$/            (PACKAGE, "itemref") if depth >= ITEM => {/' crates/epub-syntax/src/package.rs
}
plant_encrypted_as_the_one_before() {
  sed -i 's/^                "EncryptedData" => scramble = None,$/                "EncryptedData" => scramble = scramble.or(None),/' crates/epub-syntax/src/package.rs
}
plant_links_to_places_as_written() {
  sed -i 's/^            places\.ids\.get(name\.as_str())\.copied()$/            places.ids.get(name.as_str()).copied().filter(|_| name.is_ascii())/' crates/epub-page/src/places.rs
}
