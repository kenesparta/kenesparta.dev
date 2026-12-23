# Branch and commit template

Use `<type>/<short-kebab-case-description>`, optionally starting the description with an issue number. Branch from up-to-date `origin/main`. For example, run `git switch --no-track -c fix/123-atomic-export origin/main`.

Choose `feat`, `fix`, `docs`, `test`, `refactor`, `perf`, `build`, `ci`, `chore`, `style`, `revert`, `security` or `deps`. Use `type(scope): summary` for the PR title and each non-merge commit. The scope is optional. Add `!` before the colon for a breaking change. The check also accepts `dependabot/` branches and the branch, title and commit that GitHub's Revert button generates. A pull request from a fork can keep any branch name.

For example, `fix(export): keep the original file on write failure`. To enable the commit prompt in this clone, run `git config --local commit.template .gitmessage` from the repository root after checking for an existing template. Wait until your active branches contain `.gitmessage`, because Git refuses an editor commit where it is missing. Undo it with `git config --local --unset commit.template`.

Check a proposed branch with `python3 .github/working-tree/guard.py branch fix/123-atomic-export`. Run `python3 .github/working-tree/guard.py check` before opening the PR. Merge through the protected branch. Only the release owner pushes a version tag.
