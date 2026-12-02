# Shared offline verification

Cortex can share one **in-flight** offline Cargo check between independent tasks when both plans opt into the same owner-enabled container check. Each task retains its own review, verification intent, command reference, checkout binding, output receipt and final verification decision. A shared process does not share task authority or independent review.

Ordinary host `cargo`, scripts and `test-fast` commands remain independent. A read-only filesystem grant does not prove that their HOME, tool caches, configuration, network responses or other ambient inputs agree. Historical passing receipts are never a cache for this feature.

## Enable and select a check

The owner configures the service's startup environment with `CORTEX_SHARED_VERIFICATION_IMAGE=sha256:<64 lowercase hexadecimal digits>`, naming one already installed, trusted local image. A model-provided image ID cannot enable the feature. Restarting or configuring the production service is an owner operation. Cortex never pulls, builds or changes an image for a check.

The image must provide Cargo and its offline dependencies at `/opt/cargo`, Rust toolchains at `/opt/rustup`, `/usr/bin/env`, GNU `/usr/bin/timeout`, `/bin/sh`, `cp`, `chmod`, `ln` and `mkdir`. The image must have no declared volumes. The image ID binds its filesystem, tools, dependencies and configuration. Image contents are trusted code selected by the owner.

An opted-in plan verification command has this form (replace the image placeholder):

```json
["cortex-verify-container", "sha256:<64 lowercase hexadecimal digits>", "--", "cargo", "test", "--locked", "--offline", "-p", "my-package", "--lib"]
```

The supported inner command is the existing selected Cargo test shape: `cargo test --locked --offline -p PACKAGE --lib`, or `--test TARGET`, optionally with one test filter and harness arguments after `--`. Shell wrappers, arbitrary Docker flags, remote image references, tags and other inner command types are refused. This changes where the selected test runs; it does not authorize an arbitrary host command.

## Identity and isolation

A complete source observation supplies the file manifest and raw SHA-256 witnesses. Cortex copies only those witnessed regular files and empty directories into a private snapshot, verifies every file's bytes and mode against that observation and checks the live source digest again. It rejects symlinks, submodules, missing witnesses, recognized secret paths, private stores, invalid paths and snapshots over 256 MiB. Ignored build output and dependency directories are absent; dependencies must be in the pinned image. The container cannot read Git metadata or unrelated checkout files.

The sharing identity binds the complete source digest, every copied file and executable bit, empty directories, exact image ID, exact inner argv and the fixed execution profile. Different identities run separately. Snapshot identity must also match each task's original reviewed source digest after execution; changed or unobservable identity blocks a pass.

Cortex uses the root-owned `/usr/bin/docker`, explicitly bound to `unix:///var/run/docker.sock`, with an empty private Docker configuration and cleared host environment. Remote contexts, user Docker configuration, credentials and plugins are not inputs. It overrides the image entrypoint and clears its environment. The container has no network, healthcheck, host cache, credential mount or Docker socket; its root and source mount are read-only. UID 65534 runs without capabilities, with no-new-privileges, bounded memory/CPU/process counts and private bounded tmpfs storage at `/tmp` and `/work`. The snapshot is copied into `/work` for private compilation output. HOME, Cargo/Rust paths, locale and timezone are fixed.

A consumer cancelling detaches only that task. The shared process stops when no consumers remain. Failure and incomplete output propagate to every remaining consumer; no exit is inferred from silence. Completion is not reused by later callers. The physical run holds one heavy-command resource permit. Per-task consumers retain their own memory and authority checks, and the task driver releases its project-wide scheduling lock only for an entirely opted-in verification list, while a task-local lease prevents duplicate verification of that task.

The runtime removes only the exact container ID returned in its private CID file and independently checks its absence before releasing its private snapshot; cleanup uncertainty blocks a pass. A deterministic container name binds the immutable execution identity, so a restart or another service process cannot start a second physical run while the old one remains. A collision is refused and never authorizes removing the other run. Cancelled in-process flights also refuse re-entry until retirement finishes. An in-container timeout bounds orphaned execution if the service dies. Abrupt host termination can leave a private scratch directory requiring removal after confirming that its named container is absent.

Docker provides the additional isolation used by this opt-in route; ordinary command profiles retain their documented host filesystem and network behavior. Docker availability and permission, installed images and image dependencies are prerequisites, never inferred successes. No owner service setting is changed automatically.

## Verification

Focused unit checks cover strict image identity, immutable snapshot bytes, symlink rejection, in-flight-only sharing, consumer cancellation and failed-result propagation:

```sh
umask 022
timeout --kill-after=5 900 scripts/with-build-storage.sh ~/.cargo/bin/cargo test --locked --offline -p workspace-service --lib native_shared_verification::tests
```

The explicit real-Docker test runs a dependency-free Cargo fixture in one container for two consumers and detaches a third cancelled consumer. It then invokes the normal driver for two independent same-project tasks and checks distinct task receipts with the same shared run identity. It asserts real successful exits and absence of an unmounted private host sentinel and Docker socket, plus the fixed container HOME. It is ignored in the default no-paid suite; running the command is the observation, not the presence of the test:

```sh
CORTEX_SHARED_VERIFICATION_IMAGE=sha256:<owner-selected-local-image-id> \
  timeout --kill-after=5 900 scripts/with-build-storage.sh ~/.cargo/bin/cargo test --locked --offline -p workspace-service --lib \
  native_shared_verification::tests::real_docker_shares_one_offline_test_and_detaches_a_cancelled_consumer -- --ignored --exact
```

This explicit check uses no model engine. It does not qualify desktop behavior, production service configuration or arbitrary project test suites.
