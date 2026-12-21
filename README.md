<div align="center">

# skinholder-cli

**SkinHolder price records from a terminal or a background service.**

[![Release](https://img.shields.io/github/v/release/jagobainda/SkinHolderCLI?color=a78bfa)](https://github.com/jagobainda/SkinHolderCLI/releases/latest)
![Linux x86_64](https://img.shields.io/badge/linux-x86__64-60a5fa)
![Windows x64](https://img.shields.io/badge/windows-x64-60a5fa)
![Rust](https://img.shields.io/badge/rust-1.95%2B-f97316)

<img src="docs/screenshot.png" alt="skinholder-cli status view with the last record, the enabled Madrid hours and the service state" width="900">

</div>

## What it does

skinholder-cli creates the same price records as SkinHolder Desktop: it loads
your items from the SkinHolder API, prices them on Steam, CSFloat and Buff and
saves the record to your account.

- **Terminal interface**: log in once, choose which of the eight fixed Madrid
  hours (01:00, 04:00, 07:00, 10:00, 13:00, 16:00, 19:00 and 22:00) record
  automatically, see the last result, the next hour and the service state,
  and record now.
- **Service**: `install` registers a systemd unit on Linux or a Windows Service
  that records at the enabled hours and sleeps in between. Missed hours are
  skipped.

Only a renewable session token is stored, never your password. It is one
binary per platform, with nothing else to install.

## Quick start

On a Linux server, from the account that will run the service:

```sh
curl -fLO https://github.com/jagobainda/SkinHolderCLI/releases/latest/download/skinholder-cli-linux-x86_64
sudo install -o root -g root -m 0755 skinholder-cli-linux-x86_64 /usr/local/bin/skinholder-cli
skinholder-cli
sudo /usr/local/bin/skinholder-cli install
```

The [installation guide](docs/install.md) verifies the download with
`SHA256SUMS`, covers Windows and can be pasted as a prompt to an agent on the
server.

## Documentation

- [Installation](docs/install.md): download, verify, log in and install the service.
- [Usage](docs/usage.md): commands, keys, hours and local files.

## Build

With Rust 1.95 and, on Windows, the MSVC build tools:

```sh
cargo build --release
```

The release binaries are built on GitHub Actions, the Linux one as a static
musl executable. See [build and validation](.agents/build-and-validation.md).
