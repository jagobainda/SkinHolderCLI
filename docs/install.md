# Install skinholder-cli as a service

Paste this whole document into an agent running on the target server. The agent
installs `skinholder-cli` v1.0.0 as a system service on Linux (systemd) or
Windows (Windows Service). The service records SkinHolder prices at the Madrid
hours the user enables: 01:00, 04:00, 07:00, 10:00, 13:00, 16:00, 19:00, 22:00.

## Rules for the agent

- Run each command yourself and check its result before the next step. Stop and
  report on any failure, checksum mismatch or unexpected output.
- Never ask for, type, store or log the user's SkinHolder password. The user
  logs in personally in the terminal interface. The program stores only a
  renewable session token.
- Do not disable TLS checks, do not pipe downloads into a shell and do not
  change files other than those listed here.
- The terminal interface is in Spanish. The text to look for is quoted below.

## 1. Ask the user

Ask these questions before changing anything and wait for the answers:

1. Which SkinHolder API URL to use. The default is `https://shapi.jagoba.dev`.
2. On Linux, which existing non-root account runs the service. Its home holds
   the settings and the session. It must be able to run `sudo`.
3. Whether that account sets `XDG_CONFIG_HOME` or `XDG_STATE_HOME`. Usually no.

Also tell the user that they will log in and choose the hours themselves in step 4.

Detect the system with `uname -sm` on Linux or `$env:PROCESSOR_ARCHITECTURE`
in PowerShell on Windows. Only Linux x86_64 with systemd and Windows x64 are
supported. On Linux check `systemctl --version`.

## 2. Download and verify

Release page: https://github.com/jagobainda/SkinHolderCLI/releases/tag/v1.0.0

### Linux

Run as the service account in a new temporary directory:

```sh
cd "$(mktemp -d)"
curl -fLO https://github.com/jagobainda/SkinHolderCLI/releases/download/v1.0.0/skinholder-cli-linux-x86_64
curl -fLO https://github.com/jagobainda/SkinHolderCLI/releases/download/v1.0.0/SHA256SUMS
sha256sum --ignore-missing -c SHA256SUMS
```

The last command must print `skinholder-cli-linux-x86_64: OK`.

### Windows

Run in an elevated PowerShell (Run as administrator):

```powershell
Set-Location (New-Item -ItemType Directory (Join-Path $env:TEMP ([guid]::NewGuid())))
$base = 'https://github.com/jagobainda/SkinHolderCLI/releases/download/v1.0.0'
Invoke-WebRequest "$base/skinholder-cli-windows-x86_64.exe" -OutFile skinholder-cli-windows-x86_64.exe
Invoke-WebRequest "$base/SHA256SUMS" -OutFile SHA256SUMS
$expected = (Select-String -Path SHA256SUMS -Pattern 'skinholder-cli-windows-x86_64.exe$').Line.Split(' ')[0]
$actual = (Get-FileHash skinholder-cli-windows-x86_64.exe -Algorithm SHA256).Hash.ToLower()
if ($actual -ne $expected) { throw 'SHA256 mismatch' }
```

## 3. Place the binary

The service runs the binary from where it was installed, so the location must be
owned and writable only by administrators.

Linux:

```sh
stat -c '%U %a %n' / /usr /usr/local /usr/local/bin
sudo install -o root -g root -m 0755 skinholder-cli-linux-x86_64 /usr/local/bin/skinholder-cli
```

Every line of `stat` must show `root` and a mode without group or other write,
such as `755`. Otherwise `install` refuses the binary: tell the user and stop.

Windows:

```powershell
$dir = Join-Path $env:ProgramFiles 'SkinHolderCLI'
New-Item -ItemType Directory -Force $dir | Out-Null
Copy-Item skinholder-cli-windows-x86_64.exe (Join-Path $dir 'skinholder-cli.exe')
```

## 4. Log in and choose the hours

Ask the user to open an interactive terminal and start the interface. On Linux
use the service account, without `sudo`, and run `skinholder-cli`. On Windows
use an elevated PowerShell and run `& "$env:ProgramFiles\SkinHolderCLI\skinholder-cli.exe"`.

Give the user these instructions:

1. Press `l`. Enter the API URL from step 1, the username and the password,
   moving with Tab. Press Enter on the password field. The header shows
   `Sesión guardada` when the login succeeds.
2. Press `m`. Move with the arrows and toggle hours with Space. Each change
   is saved immediately. Press `m` again to close the list.
3. Press `q` to exit.

Wait until the user confirms. Then run `skinholder-cli status` (Linux, as the
service account) or `& "$env:ProgramFiles\SkinHolderCLI\skinholder-cli.exe" status`
(Windows, elevated). Check that the output contains `Sesión: Sesión guardada`
and that `Próxima franja` shows a date unless the user chose no hours.

## 5. Install the service

### Linux

Run from the service account so that `sudo` identifies it. Do not run it from a
root shell.

```sh
sudo /usr/local/bin/skinholder-cli install
```

If the account sets XDG variables, pass them through:

```sh
sudo --preserve-env=XDG_CONFIG_HOME,XDG_STATE_HOME /usr/local/bin/skinholder-cli install
```

This writes `/etc/systemd/system/skinholder-cli.service`, which runs as that
account. It then enables and starts the service.

### Windows

In the elevated PowerShell:

```powershell
& "$env:ProgramFiles\SkinHolderCLI\skinholder-cli.exe" install
```

This registers the `SkinHolderCLI` service with automatic start as LocalSystem
and starts it.

## 6. Verify

### Linux

```sh
systemctl is-enabled skinholder-cli
systemctl is-active skinholder-cli
systemctl show -p User --value skinholder-cli
skinholder-cli status
journalctl -u skinholder-cli -n 20 --no-pager
```

Expect `enabled`, `active`, the service account and `Servicio: Activo`. The
journal stays empty until the first recording attempt. Each attempt logs one
JSON line with its result.

### Windows

```powershell
Get-Service SkinHolderCLI | Format-List Name, Status, StartType
sc.exe qc SkinHolderCLI
& "$env:ProgramFiles\SkinHolderCLI\skinholder-cli.exe" status
```

Expect `Running`, `Automatic` and `Servicio: Activo`. Attempts are logged to
`%ProgramData%\SkinHolderCLI\service.log`.

Report the commands you ran and the verification output to the user, without
the session token.

## Removal and upgrades

`skinholder-cli uninstall` (with `sudo` on Linux, elevated on Windows) stops and
removes the service. The binary, settings and session remain. To upgrade,
uninstall, replace the binary in the same location, then install again.
