# Development

- **Builds.** Use release builds only and the toolchain pinned in `rust-toolchain.toml`. Treat compiler warnings as errors (`RUSTFLAGS=-D warnings`). For the local test-compilation lane, build only the test binaries:

  ```sh
  env CARGO_PROFILE_RELEASE_OPT_LEVEL=3 CARGO_PROFILE_RELEASE_LTO=off CARGO_PROFILE_RELEASE_CODEGEN_UNITS=16 cargo test --release --locked --workspace --no-run
  ```

  `--no-run` compiles the workspace test targets without executing them; the ordinary server binary is not rebuilt or delivered on each local gate, and deployment is unchanged. To also run the non-database tests in the same lane, repeat the command without `--no-run`. Build the server binary itself with `cargo build --release` only when a local run needs it. When a compile check over every target is needed, run `cargo check --release --locked --workspace --all-targets`; it type-checks all targets and reports warnings without producing linked artifacts.

  These command-scoped overrides must not be exported globally. They change only release LTO for this lane: optimization level 3, 16 codegen units, assertions, overflow checks and panic behavior remain unchanged. The lane uses the same target directory and linker; it does not claim to reduce memory use. `[profile.test]` does not control `--release`, and disabling LTO is not a `cargo check` speedup.

  Lane-built binaries are for tests and local runs only, never deployment. Team gates, including startup log comparisons, may use them, but log comparison is not performance verification. Deployment binaries come from the default `cargo build --release`, Docker builds or release packaging, without the overrides; the root release profile remains opt3/thin/16. Do not deploy a binary left by the test lane. No thin rebuild is required after each test gate. Hosted CI uses the separate memory-bounded test profile described below.

## Test ownership

The process host is `server`; gameplay and protocol tests belong to
`infinity-space-sim`. Test lower libraries directly with
`cargo test --release --locked -p <package>`, using the command-scoped
overrides above. Selecting runtime tests does not execute dependency libraries'
unit tests. Workspace test builds include both.

Lower-library packages are `infinity-core`, `infinity-config`,
`infinity-content`, `infinity-wire`, `infinity-sde`, `infinity-storage`,
`infinity-dogma`, `infinity-service`, `infinity-economy` and `infinity-social`.
Pure parsing, arithmetic and policy tests live with those owners; database,
actor, Lua and protocol integration fixtures stay in the runtime domains below.
Shared synthetic static-data fixtures use the non-default
`infinity-sde/test-support` development feature.

- **Runtime and host test domains.** Runtime unit tests compile in sixteen
  domains selected by Cargo feature. A test module declaration names its
  physical source domain: `#[cfg(all(test, feature = "tests-<domain>"))] mod tests;`.

  | Feature | Source paths under `crates/space-sim/src` |
  |---|---|
  | `tests-effects` | `services/effects`, `services/fit`, `services/fitting`, `services/dogma`, `services/dynamic_items` |
  | `tests-combat` | `services/combat`, `services/drones`, `services/crimewatch`, `services/bounty` |
  | `tests-ships` | `services/ship`, `services/ship_cosmetics_mgr`, `services/ship_adaption`, `services/clones`, `services/repair` |
  | `tests-inventory` | `services/inventory`, `services/items`, `services/item_launch`; pure item-volume/row/quantity tests belong to `infinity-service` |
  | `tests-skills` | `services/skills`, `services/skill_plans`, `services/expert_systems`, `services/subscriptions` |
  | `tests-economy` | `services/market`, `services/contracts`, `services/industry`, `services/mining`, `services/trade`, `services/wallets`, `services/corpwallet`, `services/bills`, `services/store`, `services/crates`, `services/plex_vault`, `services/insurance` |
  | `tests-social` | `services/corps`, `services/alliances`, `services/offices`, `services/fleets`, `services/chat`, `services/mail`, `services/presence`, `services/standings`, `services/wars`, `services/access_groups`, `services/bookmarks` |
  | `tests-content` | `services/sovereignty`, `services/daily_goals`, `services/exploration`, `services/missions`, `services/hacking`, `services/planet_mgr`, `services/agency`, `services/fw_victory_point_mgr`, `services/map`, `services/universe` |
  | `tests-slash` | `services/slash` |
  | `tests-services` | every other `services/` path, including `services/tests.rs` and `services/tests/` |
  | `tests-space` | `space` |
  | `tests-lua` | `lua`, `tests/lua_events` |
  | `tests-storage` | `dao`, `db`, `progress`, `scheduler` |
  | `tests-gateway` | `gateway` |
  | `tests-sde` | `sde` |
  | `tests-runtime` | Runtime client, handshake, live sessions, chat, watchdog, planned shutdown and runtime root/database fixture coverage. Separately, server `tests-runtime` owns host admission/listeners, process diagnostics, images/CDN and host startup-boundary coverage; pure configuration tests belong to `infinity-config` |

  A listed stem covers both `P.rs` and the `P/` directory, and matches whole path components only, so `ship_adaption` is not part of `ship`. Domains are physical path partitions, not feature areas: the tests of the skills service belong to `tests-skills`, but the matching data access is `tests-storage`, the gateway module is `tests-gateway`, the static data is `tests-sde`, and a GM command entry under `services/slash` is `tests-slash`. A test mounted across directories belongs to its actual source file's path, not the mounting module's name. A cross-layer change selects the union of the domains it touches; for example a change spanning the skills service, its dao, the gateway skill plans, the SDE definitions and the GM entry point selects `tests-skills,tests-storage,tests-gateway,tests-sde,tests-slash`. Domains never enable each other. Host `images/tests.rs`, including the CDN catalogue checkpoint, belongs to the host's `tests-runtime` domain.

  Domain size is measured by the total lines in physical test source files, including helpers, comments and blank lines. Each physical file is counted once and assigned to its path owner; no domain may exceed 15% of the total lines. This is not a count of registered tests.

  To compile only the tests of one domain, keep the usual test-lane overrides and select the feature:

  ```sh
  env CARGO_PROFILE_RELEASE_OPT_LEVEL=3 CARGO_PROFILE_RELEASE_LTO=off CARGO_PROFILE_RELEASE_CODEGEN_UNITS=16 cargo test --release --locked -p infinity-space-sim --lib --no-default-features --features tests-skills --no-run
  ```

  Each package defaults to `tests-all`, preserving full workspace/CI coverage. A focused selection needs `--no-default-features`, because Cargo features are additive. Runtime domains execute only in the `infinity-space-sim` library test executable, not when testing its server consumer. The server depends on space-sim with `default-features = false`; its only test domain is `tests-runtime`, and its `tests-all` enables that domain alone. Select runtime domains directly on `infinity-space-sim`; the host does not forward obsolete domain flags. To exercise both owners, select both packages and qualify their features, for example `-p server -p infinity-space-sim --no-default-features --features server/tests-runtime,infinity-space-sim/tests-runtime`. A workspace default selection includes both complete test executables. Selecting no domain at all rejects the corresponding unit-test target; production builds do not require test-domain features.

  When adding a test module, declare it under the domain of the longest matching path prefix in the table; a new `services/` subtree falls into `tests-services` and any other unlisted path into `tests-runtime`. A mixed parent container may remain reachable for consumers in several domains, but each new behavioral child is gated separately by the owner of its actual source file. Children already enclosed by a pure owner gate need not repeat it. Forgetting the feature is safe but wasteful: a plain `#[cfg(test)]` declaration compiles in every selection, so a missed domain costs compile time instead of coverage. A test helper shared by several domains is gated per item with `all(test, any(feature = "tests-a", feature = "tests-b"))` over exactly the domains that consume it; that consumer set does not determine the owner of behavioral tests. Selecting one domain never pulls a whole other domain's tests in just to compile a shared helper.

  A workspace-wide `cargo check --release --locked --workspace --all-targets` type-checks both owners and lower-crate test targets without producing executable test lists. Runtime `cargo test -p infinity-space-sim --lib ... --no-run` produces the runtime library test binary; host `cargo test -p server --bin infinity-server --no-default-features --features tests-runtime --no-run` produces the host binary's tests. Select the matching `compiler-artifact` executable and list it with `--list` before invoking exact test names. A name filter never changes which domains compile.

  The runtime-local `tests::startup::authored_lua_completes_startup_with_retained_hubs` scenario invokes an independently built production host through `INFINITY_TEST_SERVER_BIN`; it never runs Cargo inside the test. If the dedicated database contains retained content identities, set `INFINITY_TEST_CONTENT_PACK_DIR` to their authenticated deployment archive. The scenario copies those packages into its own single archive for the publisher and child processes. Host startup and handshake/admission scenarios execute in the host test binary; the disabled-Lua refusal test needs no database, while the handshake deadline and cancellation cases need the dedicated database and listener lock.

- **Database tests.** The tests marked `#[ignore]` need a dedicated, already initialized database with the SDE imported: point `INFINITY_TEST_DATABASE_URL` at it. Compile the test binaries before acquiring the dedicated database lock:

  ```sh
  env CARGO_PROFILE_RELEASE_OPT_LEVEL=3 CARGO_PROFILE_RELEASE_LTO=off CARGO_PROFILE_RELEASE_CODEGEN_UNITS=16 cargo test --release --locked --workspace --no-run --message-format=json
  ```

  Capture Cargo's `compiler-artifact` messages and select the exact reported test executables. Under the dedicated database lock, invoke those executables directly with the relevant name filter and `--ignored --test-threads=1`; do not use executable globs or run Cargo compilation or `cargo test` while holding the lock. A libtest name filter only reduces which tests execute within the selected feature set; domains outside the selection are left out of the compile by the Cargo features, not by the filter. Tests of the scheduler runner and of the fixed periodic seed refuse to start while the database has scheduled or running jobs they did not create; the industry and skill seeding tests also refuse while it has industry or skill state they would seed. Use a dedicated, quiet database; never clear jobs or player state from a live or shared one to make the tests pass.

  Ordinary `#[ignore]` database tests still share one process in the serial
  batch above. A test annotated `run this exact test in its own process`
  runs as one complete exact name per process, for example
  `<reported-test-executable> <fully-qualified-test-name> --exact --ignored
  --test-threads=1`, still the compiler-artifact executable run under the
  dedicated lock plus any listener or publication lock it names:
  `--test-threads=1` does not reset `OnceLock` or other process-local state.

  Exclude capture/export tests marked as requiring capture source metadata from ordinary database batches with `--skip <fully-qualified-test-name>`; run them explicitly by exact name only when their declared inputs are available.

  The first call to the synchronous `crate::tests::database::test_database` helper initializes the schema once per process: it runs the complete production `Db::connect` startup (schema application and cutover, then the usual seed and reprice steps) on its own OS thread with its own runtime, while every concurrent caller waits for the same result. The temporary `Db` and its pool are dropped inside that worker; no connection, runtime or world escapes to be shared, and each test still opens its own `Db`. Initialization failure is sticky: the first and every later call panic with the underlying error, and after fixing the environment the test process must be restarted. One process binds one dedicated database; the URL and dataset never switch mid-run.

  Once initialization has succeeded, the returned configuration carries `schema_on_start: false`, so each test's own `Db::connect` runs migration validation and the remaining startup steps without replaying the schema. A test that needs the replay passes an explicit `schema_on_start: true` on its own connect; `false` still validates, and neither setting undoes the initialization that already ran. The shared configuration also carries `schema_downgrade_guard: false`, so test connects never refuse on recorded schema history; coverage of the guard sets the flag explicitly.

  Test helpers share one `Arc<Sde>` per process: the first caller loads the static data once and later callers clone the same `Arc`. The shared test client and gateway factories both use it. The cache holds owned, read-only data and does not retain the `Db` it was loaded from, so it outlives individual test runtimes; a successfully loaded `Sde` is never reloaded, while a failed or cancelled first load may be retried by a later caller. Do not modify the dedicated database's static data externally while tests run, and a test that itself writes static-data rows must not feed the mutated input into the shared cache: it loads a fresh `Arc<Sde>` and passes it through `client_with_sde` instead of the shared client helper. Each test still creates and cleans up its own fixture rows.
  The raw client factory takes the caller's database, static data, world, configuration and login; it does not load static data. Character selection, session registration and startup stay with the caller. Its listener and peer stay in the caller's original scope.
  The daily-goal and ship-adaptation Lua consumer fixtures inherit `Config::load` with the server's actual progress-log entry size before applying their existing script/data overrides. Use a configuration matching the namespaces installed by that fixture: attaching an unrelated external bundle correctly fails the missing-consumer check. Do not replace the loader with defaults or weaken that validation to make a test run.
  Database fixtures that schedule jobs must remove only their own exact job IDs,
  including after a caught scenario failure, before deleting the referenced rows.
  Do not assume the jobs table is globally empty.

  Run the database tests before any startup comparison. A job-free case on
  an already startup-seeded database needs a clean dedicated clone; never
  delete or back up and restore jobs the fixture did not create, and never
  relax the existing guards. Teardown verifies only the absence of owned
  rows whose keys were captured before the first delete; a refusal or
  rollback compares only the affected rows.

- **CI.** Every pull request to `main` must pass the `CI` workflow before it can merge:
  - `test-linux`: require all five Linux matrix shards to succeed. Documentation-only changes pass this aggregate without running shards; failed or cancelled shards cannot pass it.
  - `build-windows`: build on Windows.
  - Both treat compiler warnings as errors.
  - Code changes under `crates/`, the Cargo files, `rust-toolchain.toml`, workflows or `.github/scripts/` run both platforms. For documentation-only changes, the Linux aggregate passes without shards and the Windows build is skipped.
  - Linux test shards in both CI and Release use `CARGO_PROFILE_RELEASE_OPT_LEVEL=1`, `CARGO_PROFILE_BENCH_OPT_LEVEL=1`, both profile LTO overrides set to `false`, `CARGO_BUILD_JOBS=2` and `CARGO_INCREMENTAL=0`. All commands still use `--release` and deny warnings. Each shard has an independent runner and cache; `.github/scripts/test-linux-shard.sh` is the shared command entry point.
  - The workspace shard builds every target and runs tests outside `infinity-space-sim`, including the server host, then runs runtime doctests without default features. Four runtime shards cover all sixteen test domains: combat/effects; ships/space/runtime/combat; storage/economy/inventory/skills/SDE; Lua/services/slash/social/content/gateway. Combat is intentionally present in two shards to preserve both combat/effects and ships/combat tests; ships/runtime also remains together. No shard enables the monolithic `tests-all` runtime test binary.
  - The Linux test runner reserves 12 GiB of temporary swap when at least 8 GiB of disk would remain, preferring `/mnt` and then `/`. This protects the runner during transient compiler peaks; it is not a production-host setting. Release packaging does not inherit the test-job overrides and retains the default opt3/thin/16 production profile.
- **Dev loop.** `scripts/iterate.ps1` does the following:
  - rebuilds and restarts the server container;
  - launches the client into the game;
  - waits (`-Seconds`, default 70);
  - prints the run's unhandled calls, server errors and client exceptions.

  `-NoBuild` skips the rebuild.

  Run the changed client workflow on a graphical host and record the exercised
  path and result in the pull request. If that host is unavailable, record the
  missing coverage there. The shared validation boundary is documented in
  [Known limitations](limitations.md).

- **Tools.**
  - `marshal-dump [--check] <file>...` decodes `blue.marshal` files. `--check` re-encodes them and reports only the status.
  - `blue-patch [--check] <bin64/blue.dll>` is the patcher used by `patch-client.ps1`.
- **Contributing.** Contributor and coding-agent guidelines are in [AGENT.md](../AGENT.md).

## Repository layout

| Path | Contents |
|---|---|
| `crates/server` | Thin process host (`infinity-server` binary): startup, listeners, admission, diagnostics, image/CDN and shutdown orchestration |
| `crates/space-sim` | `infinity-space-sim`: cohesive gameplay runtime and protocol handlers, with private owner-local fixtures and domain-gated library tests |
| `crates/core` | `infinity-core`: shared game constants, player-visible messages and session data; depends only on `marshal` |
| `crates/content` | `infinity-content`: retail CDN content and cached calls, the verified achievement catalogue and UUID text encoding; payload resources remain under `crates/space-sim/retail` |
| `crates/space-sim/lua` | Lua scripts the server loads at start (see [docs/lua.md](lua.md)) |
| `crates/space-sim/src/services` | Remote services the client calls (`sm.RemoteSvc(name).Method(...)`), one module per feature area |
| `crates/space-sim/sql` | `game_schema.sql` (applied at every start) and standalone `integrity_checks.sql`; market seed SQL belongs to `crates/storage/sql` |
| `crates/space-sim/retail` | Data captured from the retail server for this build (CDN content, cached machoNet calls) |
| `crates/wire` | `infinity-wire`: packet socket framing, framed marshal transport, machoNet packets and addresses, and the shared default write timeout |
| `crates/marshal` | `blue.marshal` codec, plus the `marshal-dump` tool |
| `crates/sde-import` | Loads static data bundles (JSONL) into PostgreSQL |
| `crates/lp-import` | Operator tool that imports NPC corporations' LP store offers from ESI (see [docs/lp-import.md](lp-import.md)) |
| `crates/blue-patch` | Patches the client's `blue.dll` so an edited `start.ini` still loads |
| `db/` | Per-table database dumps that are loaded into a fresh database |
| `scripts/` | Database init and dump, client patching and launching, and the dev loop |

## Build identity

The server binary carries a compile-time identity: the server package version and the commit captured while compiling from `INFINITY_BUILD_COMMIT`, falling back to `dev` when the variable is unset. Neither value is read at runtime. Startup writes one `server build` INFO line with both fields, and the GM command `/version` reports the same values.

A Docker build stamps the commit with `--build-arg INFINITY_BUILD_COMMIT=<sha>`; the `dev` default keeps the image buildable without it. The GitHub release workflow sets `INFINITY_BUILD_COMMIT` to the triggering commit's `github.sha` in the shared binary build step for both platforms. A source tree synchronized out of the original repository can legitimately carry a commit ID that does not exist in that repository's history, so the value is meaningful only together with the build context that produced it; comparing SHAs across different source trees does not prove the sources are the same or different.

## Releases

Tagged versions are published on the repository's GitHub releases page. Each release contains:

- `infinity-<version>-x86_64-linux.tar.gz`
- `infinity-<version>-x86_64-windows.zip`
- `SHA256SUMS`

Each package holds `infinity-server`, `sde-import`, `marshal-dump`, `blue-patch`, the README, the `docs` folder and authored Lua scripts under `crates/space-sim/lua`, matching the default script path when launched from the package root.

To release, a maintainer pushes a tag `vMAJOR.MINOR.PATCH` that points at a commit on `main`, for example `git tag v0.1.0 && git push origin v0.1.0`. Tags with any other name do not start a release.
