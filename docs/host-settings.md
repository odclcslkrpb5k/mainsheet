# Host settings (RP-8)

These are the GitHub repository settings that the code can't show. A drift check is planned for M0
(`tools/host-settings --check`, using `gh api`).

| Setting | Value | Reason |
|---|---|---|
| Repository | `odclcslkrpb5k/mainsheet` | |
| Visibility | public | Owner's instruction |
| Default branch | `main` | |
| GitHub Actions | none configured | No CI, by owner's choice; the local gate decides what ships |
| Releases | named by commit and published by `tools/publish` | `docs/plan.md` §10 |
| Force-push to `main` | never done; branch protection to be recorded in M0 | SH-6 |
