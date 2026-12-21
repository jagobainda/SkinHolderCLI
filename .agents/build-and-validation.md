# Build and validation

Use Rust 1.95.0 with rustfmt and Clippy. Commit Cargo.lock. From the repository
root on Ubuntu x86_64 and Windows x64 (MSVC Build Tools), run

```sh
cargo fmt --check
cargo clippy --all-targets -- -D warnings
cargo test
cargo build --release
```

With cargo-audit installed, run `cargo audit` against the committed lockfile.
For the release on Windows use `cargo build --locked --release --target x86_64-pc-windows-msvc`.
Build and check Linux on Ubuntu in Bash with binutils and musl-tools, per
[ADR-0005](adr/ADR-0005-tls-build.md).

```bash
set -euo pipefail
sudo apt-get update
sudo apt-get install -y musl-tools binutils
rustup target add x86_64-unknown-linux-musl
export CARGO_TARGET_X86_64_UNKNOWN_LINUX_MUSL_LINKER=musl-gcc
export CC_x86_64_unknown_linux_musl=musl-gcc
cargo build --locked --release --target x86_64-unknown-linux-musl
elf="${CARGO_TARGET_DIR:-target}/x86_64-unknown-linux-musl/release/skinholder-cli"
headers=$(LC_ALL=C readelf -hW "$elf")
program=$(LC_ALL=C readelf -lW "$elf")
dynamic=$(LC_ALL=C readelf -dW "$elf")
grep -q 'ELF64' <<<"$headers"
grep -q 'X86-64' <<<"$headers"
if grep -Eq 'INTERP|Requesting program interpreter' <<<"$program" || grep -q '(NEEDED)' <<<"$dynamic"; then exit 1; fi
```

The two exclusions cover PT_INTERP and DT_NEEDED respectively. Fail on any
readelf error. Run the resulting binaries on their target runners.

## GitHub Actions

- `ci.yml` on push and pull request runs the native checks on both runners,
  audit once and the musl check. Use clean disposable runners. Exercise real
  `install`, `status`, `uninstall` with no credentials or enabled slots.
  On Ubuntu use sudo from the runner user and check systemd enabled, active
  and running as that user. On elevated Windows check SCM Automatic and Running.
  Check permissions and prompt stop, always clean up and verify removal.
- `release.yml` on tag `v1.0.0` requires green checks for the tagged SHA.
  Build both targets with the lockfile and repeat the ELF check. Publish only
  `skinholder-cli-linux-x86_64`, `skinholder-cli-windows-x86_64.exe` and
  `SHA256SUMS` generated from those final bytes with `sha256sum`. Verify with
  `sha256sum -c SHA256SUMS`. Grant contents write only to publication.

## Evidence

- Test real process contention, refresh rotation and lost responses, interrupted
  writes, untrusted text, bounded HTTP, Desktop pricing fixtures and partial failures.
- Inject time for both DST changes, zero slots, reload, suspension, clock jumps,
  cancellation during waits and a simulated service run. Measure idle CPU and
  resident memory after a run. Target 0% and a few MiB at rest.
- Use ratatui TestBackend and a real console. Compare captures with nginx-monitor
  and check cursor and raw mode after exit, errors and signals.
- Separately exercise login and a real recording with the disposable local API,
  PostgreSQL and test account. Verify Steam priceoverview HTTP 200, CSFloat and
  Buff, then confirm the record in the database and Web. Keep secrets out of
  artifacts. Report unavailable checks explicitly.
