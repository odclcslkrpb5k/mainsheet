# Tool reviews

The gate tools taken from the family standard (paranoid-typescript, `tools/rust`), at the commit the
Dockerfile pins, each reviewed before adoption (AD-7; adopted by the owner, 2026-12-22).
`rust-checks tool-reviews` refuses a pin with no review here. They are built into the build image and
never into Mainsheet, whose dependencies they do not touch.

## 87f6dffe3ce3f27367352ee895471eed66fe138a

From: 5a8147f19e31cc54417c7ba9dce738c72fc3e8ab
Ran: every change since read (2027-01-02); `prove-checks` and `panic-sites` changed, and no dependency. `prove-checks` gives a quick
step only the files that a plant changed (`{changed}`), which ours now uses: with the formatter over the whole tree for each of 352
plants that step had grown to some nine minutes of every gate. It tells a gate that ran out of time from one that failed, which cost two
runs here. `panic-sites --record` marks the lines it adds as unreviewed, and `--check` refuses them until the mark is taken away.
Found: nothing.

## 5a8147f19e31cc54417c7ba9dce738c72fc3e8ab

From: 15ccb14763ffa8fcf5cf26bbd9bac6c45b5b4655
Ran: every change since read; only `prove-checks` changed, and no dependency. Adopted by the owner,
2026-12-23. Its new checks are on for our plants (the settings at the top of tools/plants.txt), and
each was seen to fail on a plant spoiled for it: one that lost a place, one whose reason named a
test that is gone, and one that the formatter would stop.
Found: nothing.

## 15ccb14763ffa8fcf5cf26bbd9bac6c45b5b4655

From: none
Ran: all the source read at a19c5fd, and every change since. Their own tests and clippy, on our Rust
1.100.1. `prove-checks`: all 112 of our plants at a19c5fd (its source has not changed since), 105 caught;
one was a timing test on a busy machine, and six were stale here, caught by an earlier step than the one
each proves (repaired in 5dcbf51). `panic-sites`: two infallible allocations planted beside reviewed ones
in `Fax::decode`, both listed. `constants`, `hidden-chars`, `workspace-lints` and `test-floor` agreed with
our own scripts, or found what those had missed.
Found: nothing at this commit. On the way: clippy failures on 1.100.1, a README line out of date
(corrected in 6281f36), and, by others, that `panic-sites` listed a function once for each kind of panic, so
that a new allocation beside a reviewed one showed nowhere (09a8c6a). The first review here missed that:
it judged the lines and planted nothing.

What each replaced:

- `prove-checks`: tools/prove-checks, now tools/plants.txt and tools/plants.sh. Ours searched the whole log
  for a plant's reason, so that a line of a test that passed could meet it. An audit of 58 logs found none
  proved so.
- `panic-sites`: tools/panic-sites, now tools/panic-crates.txt. Ours left out failed allocations, and missed
  `Vec::remove`, `rem_euclid` and `sort`. Its first list here found two allocations as large as a decoded
  stream (the predictors'), either of which ended the render helper when it failed.
- `rust-checks`: tools/check-test-floor, the hidden-character scan in `check`, and two rules of
  tools/check-structure (lints and profiles, explained constants). It passes over constants in tests, so
  that rule stays for those.
