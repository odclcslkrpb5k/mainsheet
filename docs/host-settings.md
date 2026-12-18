# Host settings (RP-8)

These are the GitHub repository settings that the code can't show. `tools/host-settings` checks
them with `gh api` (run on the host).

| Setting | Value | Reason |
|---|---|---|
| Repository | `odclcslkrpb5k/mainsheet` | |
| Visibility | public | Owner's instruction |
| Default branch | `main` | |
| GitHub Actions | none configured | No CI, by owner's choice; the local gate decides what ships |
| Releases | named by commit and published by `tools/publish` | `docs/plan.md` §10 |
| Protection of `main` | none (`protected: false`) | Recorded as found on 2026-12-18. Nothing on GitHub blocks a force-push; SH-6 is kept by the agent hook and practice. Turning protection on is proposed to the owner |
