# Contributing

Start with [AGENTS.md](AGENTS.md), the single maintenance guide. For setup and product entrypoints, use [README.md](README.md).

## Before opening a PR

Use the branch you are actually targeting. The checker resolves its merge base with your head, so unrelated changes on the target are not counted:

```bash
python scripts/check_repository_structure.py --base origin/integration/companion-next --head HEAD
```

Replace that example branch when targeting another branch; do not freeze the baseline to a historical audit commit. The target and head commits and their common history must be fetched.

For staged local changes:

```bash
python scripts/check_repository_structure.py --staged
```

The check reviews changed paths and new files. It does not require the pre-existing repository to meet a new size limit. Read warnings, explain relevant tradeoffs in the PR, and run the tests for the behavior you changed. The existing `scripts/validation/release_portable.py` provides software-check modes; renderer-only changes can also use:

```bash
node --test frontend/tests/*.test.mjs
```

Do not interpret a structural check or Node fixture pass as a Windows, browser, XR, real-model or device acceptance result. The current release workflow remains the place for full candidate checks.

For a fork contribution, include its source commit and explain any adaptation to the current interfaces. See [the maintenance guide](AGENTS.md#work-with-branches-and-forks) for branch and attribution conventions.
