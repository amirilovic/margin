# Margin

A macOS editor for any file type, built in Rust with GPUI. One tab is one file, and each file has its own chat with an ACP coding agent.

Read before changing anything:

- `designs/PLAN.md`: the current build plan and task briefs. Your task's brief is the source of truth.
- `designs/DESIGN.md`: colours, type, spacing, components and the UI model.
- `designs/PROTOCOL.md`: the editor protocol for extension editors.
- `designs/*.png`: the mockups the UI must match.

Conventions:

- Workspace crates live in `crates/`, spikes in `spikes/`. Shared dependency versions go in `[workspace.dependencies]`.
- Extension editors live in `extensions/<name>/`, each its own Cargo workspace with its own lock, excluded from the root workspace, because each pins its own egui. `editors/margin-editor` is the shared child-side library they use by path.
- GPUI is pinned to `=0.3.0` from crates.io, with `gpui_platform`'s `runtime_shaders` feature.
- No `unwrap`, `expect` or `panic!` outside tests.
- Gates: `cargo fmt --check`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace`.
- Prose in docs and commit messages: plain sentences, sentence-case headings, no em dashes.

Pictures in issues and PRs:

- Pictures live on the branch `pr-screenshots`, in `issue-<number>/` or `pr-<number>/`. It shares no history with `main`. Never merge it.
- Before building from an issue, download its folder, if it has one, and open every picture. The UI must match them. Run `git fetch origin pr-screenshots`, then `git archive origin/pr-screenshots issue-<number> | tar -x -C <temp dir>`.
- A PR that changes the UI has a Screenshots section, in light and dark, next to the design it follows. Use sample data and a temporary `MARGIN_HOME`, never the user's own files or chats.
- `gh` cannot upload images. Add them to `pr-screenshots` through a temporary worktree, push without force, and link them as `https://github.com/amirilovic/margin/blob/pr-screenshots/pr-<number>/<name>.png?raw=true`.
- Implementers may push to `pr-screenshots`. The rule below against pushing still covers every other branch.

Repository:

- The repo is on GitHub at `amirilovic/margin`, remote `origin`. Agents never change its visibility or settings.
- After every merge to `main`, run `git push origin main` and check that it succeeded. Never force-push. Implementers commit on their own branches and do not push; the coordinator merges and pushes.
- Never mention any employer or client (names, emails, internal hosts, ticket keys) in code, docs, commit messages, branch names or PRs.
