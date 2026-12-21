# Publishing tpt-wasm to crates.io

This is the runbook for the first crates.io release, `v0.1.0`. Publishing is a manual step. No CI job
uploads to crates.io, and the release workflow only attaches the release bundle to a GitHub release.

**Publishing cannot be undone.** A published version can be yanked but not deleted, and the crate
names stay taken. Run the publish steps only after the pre-flight checks pass on a committed tree.

## Release tracker

Release: `tpt-wasm` `v0.1.0`. Changelogs are cut to `[0.1.0] - 2026-12-22`.

| # | Crate | Status | Published |
|---|---|---|---|
| 1 | `tpt-wasm-types` | published | 2026-12-22 |
| 2 | `tpt-wasm-capability` | published | 2026-12-22 |
| 3 | `tpt-wasm-format` | published | 2026-12-22 |
| 4 | `tpt-wasm-resource` | published | 2026-12-22 |
| 5 | `tpt-wasm-semantics` | published | 2026-12-22 |
| 6 | `tpt-wasm-decode` | published | 2026-12-22 |
| 7 | `tpt-wasm-validate` | published | 2026-12-22 |
| 8 | `tpt-wasm-micro` | published | 2026-12-22 |
| 9 | `tpt-wasm-ir` | published | 2026-12-22 |
| 10 | `tpt-wasm-codegen` | published | 2026-12-22 |
| 11 | `tpt-wasm-opt` | published | 2026-12-22 |
| 12 | `tpt-wasm-jit` | published | 2026-12-22 |
| 13 | `tpt-wasm-aot` | published | 2026-12-22 |
| 14 | `tpt-wasm-runtime` | published | 2026-12-22 |
| 15 | `tpt-wasm-host` | published | 2026-12-22 |
| 16 | `tpt-wasm-wasi` | published | 2026-12-22 |
| 17 | `tpt-wasm-spec` | published | 2026-12-22 |
| 18 | `tpt-wasm-verify` | published | 2026-12-22 |
| 19 | `tpt-wasm-component` | published | 2026-12-22 |
| 20 | `tpt-wasm` | published | 2026-12-22 |
| 21 | `tpt-wasm-cli` | published | 2026-12-22 |

All 21 crates are published at `0.1.0`, confirmed on crates.io on 2026-12-22.

crates.io's new-crate rate limit (HTTP 429) applied after the first five crates and again for
each crate after `tpt-wasm-decode`, roughly one new crate every ten minutes. Each rate-limited
publish failed before upload and was retried after the window it named. No crate was uploaded twice.

Status values: `pending`, `published`, `failed` (with the error noted under the table).

## 1. Scope

21 crates are published. All are at version `0.1.0`, inherited from `[workspace.package]`.

| Crate | Purpose |
|---|---|
| `tpt-wasm` | Public embedding facade (the crate most users depend on) |
| `tpt-wasm-cli` | Command-line runner (binary `tpt-wasm`) |
| `tpt-wasm-types` | Semantic value and type definitions |
| `tpt-wasm-format` | Module structure representation |
| `tpt-wasm-decode` | Binary decoder |
| `tpt-wasm-validate` | Validator |
| `tpt-wasm-micro` | Micro interpreter (golden reference) |
| `tpt-wasm-ir` | Intermediate representation |
| `tpt-wasm-codegen` | Baseline code generation |
| `tpt-wasm-opt` | Optimizing passes |
| `tpt-wasm-jit` | JIT compiler |
| `tpt-wasm-aot` | AOT compiler |
| `tpt-wasm-runtime` | Store, Instance, Linker, Engine |
| `tpt-wasm-capability` | Capability types |
| `tpt-wasm-resource` | Host resource table and handles |
| `tpt-wasm-host` | Capability-oriented host |
| `tpt-wasm-wasi` | Capability-backed WASI adapter |
| `tpt-wasm-component` | Component Model envelope |
| `tpt-wasm-semantics` | Formal abstract machine |
| `tpt-wasm-spec` | Spec test harness |
| `tpt-wasm-verify` | Verification infrastructure |

Not published (`publish = false`): `tpt-wasm-oracle`, `tpt-wasm-playground`. The `fuzz/` and
`templates/` directories are not workspace members and are not published.

All 21 names were unclaimed on crates.io when this was checked (HTTP 404 for each).

## 2. Prerequisites

- A crates.io account, with the email verified, and an API token from
  <https://crates.io/settings/tokens>, scoped to publish new crates.
- Log in once on the publishing machine: `cargo login`. The token is stored in the local cargo
  credentials file. Never commit it or paste it into a file in the repository.
- The working tree is clean: everything is committed and `git status --porcelain` prints nothing.
  Never pass `--allow-dirty`. A published crate must match a commit, and cargo refuses a dirty
  tree by default.

## 3. Pre-flight checks

Run these from the repository root, on the committed tree:

```sh
git status --porcelain                                   # must print nothing
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
cargo deny check
cargo package --workspace --exclude tpt-wasm-oracle --exclude tpt-wasm-playground
```

The last command is the most important one. It packages all 21 crates, unpacks them into a temporary
registry, and builds each one against the others. This is how the dependents are verified before
any of them exists on crates.io.

## 4. Dry run

Each crate can be dry-run on its own:

```sh
cargo publish --dry-run -p tpt-wasm-types
```

Only the crates with no workspace dependencies pass this alone (`tpt-wasm-types` and
`tpt-wasm-resource`). Every other crate fails with `no matching package named ... found`, because
its dependencies are not on crates.io yet. That is expected and is not a packaging defect. Use the
`cargo package --workspace` check above as the real verification, and dry-run each crate again
just before it is published.

### Changes made for this release

Nine crates listed workspace crates as `[dev-dependencies]` with a version. `cargo package` needs
every versioned dependency, dev-dependencies included, to be on crates.io, so packaging failed with
`no matching package named tpt-wasm-runtime found` (first seen on `tpt-wasm-opt`). The fix is to
make those dev-dependencies path-only, which cargo strips from the published manifest:

```toml
# before
tpt-wasm-format.workspace = true
# after
tpt-wasm-format = { path = "../tpt-wasm-format" }
```

The affected manifests are `tpt-wasm-aot`, `-codegen`, `-host`, `-ir`, `-jit`, `-opt`, `-spec`,
`-verify` and `-wasi`. Normal `[dependencies]` are unchanged. Dev-dependencies still work for
`cargo test`, which is why the tests are not affected.

## 5. Publish order

A crate can only be published after every crate it depends on (normal and optional dependencies)
is live. Publish in this order:

1. `tpt-wasm-types`
2. `tpt-wasm-capability`
3. `tpt-wasm-format`
4. `tpt-wasm-resource`
5. `tpt-wasm-semantics`
6. `tpt-wasm-decode`
7. `tpt-wasm-validate`
8. `tpt-wasm-micro`
9. `tpt-wasm-ir`
10. `tpt-wasm-codegen`
11. `tpt-wasm-opt`
12. `tpt-wasm-jit`
13. `tpt-wasm-aot`
14. `tpt-wasm-runtime`
15. `tpt-wasm-host`
16. `tpt-wasm-wasi`
17. `tpt-wasm-spec`
18. `tpt-wasm-verify`
19. `tpt-wasm-component`
20. `tpt-wasm`
21. `tpt-wasm-cli`

`tpt-wasm-runtime` must come after `jit` and `aot` even though they are optional features, because
the manifest still names them.

## 6. Publish

Publish one crate at a time, and stop at the first failure:

```sh
set -e
for c in tpt-wasm-types tpt-wasm-capability tpt-wasm-format tpt-wasm-resource \
         tpt-wasm-semantics tpt-wasm-decode tpt-wasm-validate tpt-wasm-micro \
         tpt-wasm-ir tpt-wasm-codegen tpt-wasm-opt tpt-wasm-jit tpt-wasm-aot \
         tpt-wasm-runtime tpt-wasm-host tpt-wasm-wasi tpt-wasm-spec tpt-wasm-verify \
         tpt-wasm-component tpt-wasm tpt-wasm-cli; do
  cargo publish -p "$c"
done
```

Recent cargo waits until each published crate is visible in the index before returning. If a publish
fails, fix the cause and resume from the failed crate. Do not re-run crates that already succeeded,
because crates.io rejects a version that is already published.

Some errors to expect and their meaning:

- `crate version 0.1.0 is already uploaded`: that crate was published earlier. Skip it.
- `no matching package named ...`: a dependency earlier in the order was not published or has not
  reached the index yet. Wait a minute and retry.

## 7. After publishing

1. Confirm all 21 crates resolve: `cargo search tpt-wasm` and check each page on crates.io.
2. Tag the release on the commit that was published, then push the tag. The tag must match the
   workspace version:
   ```sh
   git tag v0.1.0
   git push origin v0.1.0
   ```
   The `Release` workflow checks the tag against `Cargo.toml`, builds the release bundle, and attaches
   it to a GitHub release.
3. Update the docs that still say the crates are not published:
   - `README.md`: the "not yet on crates.io" paragraph, which tells readers to depend on git.
   - `templates/host-with-capability`: its dependencies are git dependencies, and can now name the
     crates.io version.
   - `todo.md`: the item "Publish a preview release to crates.io" can be checked off.
   - `CHANGELOG.md` in each crate: move the `[Unreleased]` entries under a `[0.1.0]` heading with the
     release date.
4. The `docs.rs` links in each manifest start working once the crate is published. docs.rs builds
   the documentation itself.

## 8. If something is wrong after publishing

- A published version cannot be replaced. Fix the problem and publish `0.1.1`.
- `cargo yank --version 0.1.0 <crate>` stops new projects from picking that version. Existing
  lockfiles keep working. Yanking does not delete the code.
