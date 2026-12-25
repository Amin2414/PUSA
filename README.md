# PickUsSomeApp (PUSA)

It offers six workflows, with **Capture & Back up** first and **UnpackPMA** last
in the default tab order. **Autoruns**, **Protection** and **UnpackPMA** are
hidden until enabled under **Settings > Tabs**:

1. **Capture & Back up** — capture one installed application as a
   standalone setup, or package all installed applications (or a selection)
   into one `.psbu` file with optional AppData, registry data and related Task
   Scheduler tasks (tasks are off by default; PUSA asks before including a task
   it cannot confidently link to the app). Microsoft Store packages are listed
   too: their setup reinstalls the package from Microsoft Store and restores
   the captured user data and registry settings.
2. **Restore from a backup** — open a `.psbu` file, choose the applications it
   contains and install them on another PC, offline.
3. **Registry, AppData & services** — audit registry keys, AppData folders
   and Windows services for installed applications, see what was left behind
   after uninstalled apps, clean those leftovers after confirming, and open any
   entry's folder in File Explorer or key in Registry Editor.
4. **Autoruns** — a read-only list of Windows autostart entries: Run/RunOnce
   keys, Startup folders, scheduled tasks and automatic services/drivers.
   Click any entry to see what it does and why it was labelled; local
   heuristics mark entries as **Windows component**, **Likely safe**,
   **Possibly malicious** or **Malicious indicators** (these labels are
   explainable indicators, not an antivirus verdict).
5. **Protection** — offline malware protection: a heuristic file scanner, a
   real-time behavioural monitor, quarantine and step-by-step remediation
   guidance (see [Protection](#protection)).
6. **UnpackPMA** — unpack a PickMeApp-packed `*_packed_*.exe`,
   reverse its `.tap` payload and rebuild the contents as a standalone setup.

The interface defaults to English and can be switched to Azerbaijani in
**Settings > Appearance > Language**. The language setting covers the whole
interface, dialogs, log and status messages, and the guided hints; switching it
also refreshes the log so old-language lines are not left behind. The log is
labelled **Hesabat** in Azerbaijani. On Windows the interface uses the Segoe UI
font, with only the small caption/table-header text raised for readability and
egui's bundled fonts as fallback for symbols, emoji or when Segoe UI is
unavailable.

The generated setups are fully Rust-native: the GUI embeds a small
`pusa-installer` stub at build time and appends a JSON manifest plus a ZIP
payload. Installing and uninstalling call only Win32 APIs — no NSIS, no
`reg.exe`, `sc.exe`, `robocopy`, PowerShell or `msiexec` helper processes.

## Requirements

- Windows 10/11 (x64). The released `pusa.exe` is self-contained: it has the
  C runtime statically linked, so it runs without Rust, the Visual C++
  redistributable, 7-Zip, Python or any other helper.
- Rust toolchain (stable, 1.88 or newer) only if you want to build it yourself.
- **7-Zip is optional.** PickMeApp `*_packed_*.exe` files are NSIS installers
  and are decoded by a built-in pure-Rust parser. Other self-extracting
  archives (RAR/ZIP/7z SFX) use the `tar.exe` that ships with Windows. If
  neither can handle a file, an installed 7-Zip is tried as a last resort.
- Admin rights when a setup is built with `All users` scope, when the captured
  app needs services/drivers/tasks/firewall/machine env vars, or when the user
  accepts the default `C:\Program Files` location. The installer re-launches
  itself elevated through `ShellExecuteW("runas")`.

## Portable use

The release build is a single executable. Copy `pusa.exe` anywhere writable
(for example a USB stick or `%USERPROFILE%\PUSA`) and run it. Its `work`
folder and log live next to the executable, so the whole folder can be moved or
deleted as a unit. When the executable sits in a read-only system folder such
as `Program Files`, PUSA keeps those files in
`%LOCALAPPDATA%\PickUsSomeApp` instead. The chosen theme is remembered in
`%APPDATA%\PickUsSomeApp\ui-state.json`. `dist\PUSA-portable-win64.zip`
contains such a ready-to-run folder.

To build the portable package yourself:

```powershell
cargo build --release
# optional: package target\release\pusa.exe into a zip
```

## Build the PUSA installer

`examples\make_pusa_setup.rs` packages the release executable, the legacy PUSA
icon and a short README into `dist\PUSA_Setup.exe`:

```powershell
cargo build --release
cargo run --release --example make_pusa_setup
```

The resulting setup installs per user by default
(`%LOCALAPPDATA%\Programs\PUSA`) when run silently, adds a **PUSA** entry to
Apps & features with **Amen** as the publisher, and creates Desktop and Start
Menu shortcuts that use the old Python PUSA icon. Running it interactively still
offers `C:\Program Files\PUSA` and requests elevation only when that location is
chosen. Pass an explicit directory with `/D=<dir>` for unattended installs.

Every generated setup, including `PUSA_Setup.exe`, shows the grayscale PUSA icon
instead of the captured application's icon; the uninstaller is built from the
same stub and shows it too. The uninstaller removes the files, shortcuts and
registry entry; use it from Apps & features or run `Uninstall.exe` in the
install folder.

## Security metadata and code signing

Both executables are described Windows programs rather than anonymous blobs:

- an embedded application manifest declares `requireAdministrator` for the PUSA
  GUI (so every launch starts elevated and can read or write machine-wide
  registry keys and install/update its own folder), while the setup stub keeps
  `asInvoker` and asks for elevation only when needed; both declare Windows
  7-11 compatibility, per-monitor DPI awareness and long-path support;
- a `VERSIONINFO` resource gives Explorer the publisher `Amen`, the product
  name, a file description and the real version, on `pusa.exe`, on the setup
  stub and therefore on every captured setup and uninstaller;
- Control Flow Guard, DEP, ASLR, high-entropy VA and terminal-server awareness
  are enabled by the linker.

That metadata removes the "unknown, undescribed executable" heuristics but it
cannot by itself create reputation. Windows 11 **SmartScreen** and **Smart App
Control** only trust downloads whose Authenticode signature chains to a
certificate Microsoft recognises, so a public release should be signed.
`scripts\build-release.ps1` does the whole release in the right order (sign the
GUI executable first, build the setup around the signed payload, sign the setup
afterwards, then package):

```powershell
$env:PUSA_SIGN_PFX = 'C:\cert\pusa.pfx'
$env:PUSA_SIGN_PASSWORD = '***'
powershell -ExecutionPolicy Bypass -File scripts\build-release.ps1
```

Set `PUSA_SIGN_THUMBPRINT` instead of the PFX pair to use a certificate that is
already installed for the current user. Without any of these variables the
script still builds and packages, and simply leaves the files unsigned.
Free or cheap options for an open-source project are SignPath (free for public
repositories), Certum's open-source code-signing certificate and Azure Trusted
Signing; a self-signed certificate does **not** help, because Windows does not
trust it on other machines.

If Defender reports a detection rather than a reputation warning, submit the
file to <https://www.microsoft.com/en-us/wdsi/filesubmission> as a false
positive; if a download is silently blocked, the setup log described above tells
whether the executable ever started.

## Build & run

```powershell
cd pusa-rs
cargo build --release
.\target\release\pusa.exe
```

`build.rs` compiles the `installer` crate in release mode (separate target
directory) and embeds it into the GUI executable, so a plain `cargo build`
produces a working setup builder.

A debug build works too:

```powershell
cargo run
```

Headless sanity check (prints resolved paths, installer stub size, native
extractor availability, installed app count and a sample icon extraction):

```powershell
cargo run -- --selftest
```

### Graphics on Windows 10 and Windows 11

PUSA uses wgpu/egui and starts on both Windows 10 and Windows 11, including
machines without DirectX 12 hardware, VMs/RDP sessions, and laptops with both
an integrated and a discrete GPU. It tries these backends in order:

1. DirectX 12 hardware (discrete GPU preferred over integrated).
2. Vulkan hardware (discrete GPU preferred over integrated).
3. DirectX 12 WARP software rendering (pure CPU, no GPU driver involved).
4. OpenGL, only as a last resort.

Each step is a separate startup attempt, so on the common Windows 10/11
machines with DirectX 12 neither Vulkan nor the OpenGL driver is loaded.
OpenGL is deliberately last because old Intel OpenGL drivers (for example the
2019 UHD 630 driver, `ig9icd64.dll`) can crash with an access violation during
startup; picking DirectX 12/Vulkan first, and falling back to WARP instead of
OpenGL, avoids that driver on Windows 10 and Windows 11 alike.

To force a backend, set `PUSA_GPU_BACKEND` to `dx12`, `vulkan`, `gl`, `warp` or
`auto` before starting PUSA (`WGPU_BACKEND` works as well and is passed
straight to wgpu). If every attempt fails, the error is shown in a message box
and written to `%LOCALAPPDATA%\PickUsSomeApp\startup-error.txt`.

## Layout

```
pusa-rs/
  assets/PUSA.png          window icon
  assets/PUSA.ico          legacy PUSA icon used by setup and shortcuts
  assets/psbu.png          icon Explorer uses for .psbu backup files
  examples/make_pusa_setup.rs  builds dist\PUSA_Setup.exe from the release app
  shared/                  pusa-shared: manifest types + package container format
  installer/               pusa-installer: setup/uninstall runtime (Rust stub)
    src/store.rs           Microsoft Store install (winget / Store page) + data cleanup
  build.rs                 builds the installer stub with cargo and embeds it
  src/
    core.rs                pma_core.py  — paths, logging, process helpers
    extract.rs             native NSIS / Windows-tar extraction for packed setups
    tap.rs                 .tap payload parsers (legacy + new format)
    icon.rs                Win32 icon extraction to PNG cache
    icon_embed.rs          embeds the grayscale PUSA icon on the setup/uninstaller stub
    update.rs              GitHub release check + setup download via WinHTTP
    file_assoc.rs          .psbu file association + backup file icon
    maintenance.rs         refreshes uninstallers written by older PUSA builds
    progress.rs            per-job progress reporting for the log panel bars
    theme.rs               Light/Midnight/Ocean GUI palettes
    settings.rs            theme, animation + last-folder preferences in ui-state.json
    capture.rs             skill_capture.py — app/registry/OS-integration capture
    store.rs               Microsoft Store package discovery, winget product lookup
    leftovers.rs           registry/AppData audit and leftover cleanup
    autoruns.rs            read-only autostart scan (Run keys, Startup, tasks, services)
    protection.rs          offline heuristic scanner, quarantine and behavioural monitor
    shell_open.rs          open folders/files in File Explorer and keys in Registry Editor
    backup.rs              one-file .psbu bundles: create, inspect, restore
    setup.rs               build_nsi.py — Rust setup builder (replaces NSIS)
    unpack.rs              skill_unpack.py — unpack + repack flow
    app.rs                 tkinter UI ported to egui/eframe
    main.rs                entry point, window icon, --selftest
  tests/build_setup.rs     end-to-end setup build + .tap round-trip tests
  tests/backup.rs          end-to-end .psbu create + restore test
```

## Setup container format

`[stub][manifest JSON][zip payload][48-byte footer]`

The footer stores the stub length, manifest length, payload length, format
version, flags and the magic bytes `PUSAINST`. The uninstaller written to
`<install dir>\Uninstall.exe` is the same stub followed by an uninstall-mode
manifest with the install directory recorded.

Installer switches: `/S` or `--silent`, `/D=<dir>` or `--dir=<dir>` (exact
install directory). Without a switch the setup first shows a confirmation
dialog with the default location `C:\Program Files\<App>`. **OK** (the default
button, also triggered by Enter) installs there; **Choose different location...**
opens the folder picker (`SHBrowseForFolderW`) starting in `C:\Program Files`.
The chosen location always gets its own subfolder named after the application
(for example `C:\Program Files\FileZilla 3.71.1`), followed by a native progress
dialog (COM `IProgressDialog`). Choosing a location under Program Files
re-launches the setup elevated so the default works for per-user packages too.
Silent installs without `/D` use the recorded default directory, so unattended
restores keep the original path.

Before changing any files, the setup checks Windows' Uninstall entries and App
Paths registrations for an existing installation:

- If the application is installed in the same folder, the setup closes its
  running processes and updates the files in place.
- If it is installed in a different folder, the setup refuses to create a
  second copy that would compete for the same updater/uninstall identity. The
  error names both folders; uninstall or move the existing installation, or
  restore to its current folder. Silent mode fails with that message and a
  non-zero exit code.
- If the existing installation is newer than the captured version, restoring
  the older files is refused as a downgrade. Silent installs need
  `--allow-downgrade` (or `/AllowDowngrade`) to proceed; interactive installs
  show a warning whose default button is **No**.

Classic captures also record the application's original Uninstall key and App
Paths values in the manifest. The setup reuses that key and executable identity
and merges compatible official metadata (for example help/update URLs) with
PUSA's own uninstaller, so the application's installer and updater still
recognise the restored copy. A `PUSAUninstaller` marker lets maintenance refresh
these identity-named entries, and the generated uninstaller removes them again.

**Data-only restore** is available with `--data-only` or `/DataOnly` for a
classic setup whose application is already installed (for example after an
official update). It never requests administrator rights and never modifies
program files, shortcuts, services, drivers, scheduled tasks, firewall rules,
environment variables or the Uninstall/App Paths registration. It restores only
captured `_pusa/appdata` files into the current user's profile and per-user HKCU
settings that are actual application data (skipping `Software\Classes`,
`App Paths`, Explorer integration, Uninstall entries and machine-wide HKLM
keys). It writes no PUSA uninstaller or Apps & features entry. MSI and Microsoft
Store setups keep their normal exact-install/Store flows; Store setups already
restore only captured user data and registry settings.

Every run appends its steps to `%TEMP%\PUSA_Setup.log` (setup header, payload
sizes, chosen folder and one line per install stage) and any failure is both
logged and shown in a message box; an unexpected crash also writes the panic
text there. That log is the quickest way to diagnose a setup that does nothing:
**no log file at all means Windows never let the executable start**, which
happens when Smart App Control, Microsoft Defender or an AppLocker/WDAC policy
blocks an unsigned download, or when the file was not downloaded completely.
Right-click the downloaded `PUSA_Setup.exe`, choose **Properties**, tick
**Unblock** and confirm the size matches the release page; the portable ZIP is
the fallback on locked-down machines, since it needs no installer at all.

The generated `setup.exe` carries the grayscale PUSA icon: the setup builder
replaces the stub's icon resources with PNG images in seven sizes (16 to 256
px) rendered from the GUI's `assets/PUSA.png` and converted to grayscale. The
uninstaller is built from the same patched stub, so it shows the same icon.
An optional `icon_rel` still points at an icon inside the payload; the installer
uses it for the Desktop/Start Menu shortcuts and the Apps & features entry.

The GUI opens with the **Light** palette by default and also offers **Midnight**
(indigo/violet) and **Ocean** (deep green-teal with aqua accents). Light uses
dark text and stronger borders so labels stay readable on a bright screen, and
every palette keeps its own accent colour. Section headlines use a larger bold
face, the palette's accent colour and a short accent bar.
The tabs sit in a framed strip at the top of the window in every theme, with bold
labels, and related controls are grouped in bordered section panels. On narrow
windows the tab strip switches to shorter or abbreviated labels so the buttons
stay compact; hovering a button shows the full name, and hovering does not move
neighbouring tabs. The bottom
panel is split into a log on the left (with a **Clear log** button) and a narrow
action strip on the right holding the current workflow's primary button and a
**Refresh** button, so actions stay clickable even when the window is short; the
capture details pane scrolls on its own. **Refresh** rescans the current tab
(installed applications, Registry/AppData/services leftovers or Autoruns), drops
the current selection and clears that tab's log before the fresh results arrive:
the old list rows squeeze upward one by one before the fresh rows grow back
from the top, while the log erases like a held Backspace key and then types the
new content in.
**Clear log** uses the same backspace animation. Content fades and slides in
when the app opens, and switching tabs slides the new panel into place. The
Capture/Backup mode, Capture app filter, Backup scope and Leftovers filter also
fade and slide their changing content, and the Settings panel opens and closes
with a smooth eased fade and slide. Turning
**Enable animations** off in **Settings > Performance** removes every one of
these transitions: the Settings panel opens and closes instantly, the log
updates and clears without erasing or typing, list refreshes and programmatic
scrolling jump straight to their targets, and buttons highlight without fading.
Turning **Enable animations** back on restores every transition immediately.
The log panel is per-tab and each tab keeps its own log buffer, so returning to a
tab rebuilds its saved output instead of showing an empty panel or another
tab's lines. The installed-app list
keeps a fixed width while scrolling and can be widened or narrowed by dragging
its edge.
Application icons keep their transparency instead of being drawn on a white
square. The capture tab can show **Installed applications** (ordinary apps only)
or **All applications** (including runtimes, SDKs and other system components),
and it hides system dependencies by default. The log reports the total number of
applications, how many are ordinary installed apps, and how many system
components are hidden; error and warning lines are tinted so they stand out.
Startup, theme changes and successful `.psbu` registration stay out of the log,
which keeps it focused on scans and jobs. The theme, the interface language, the
animation preference, the last folder used in a picker or output field, the tab
order, protection, update-check and guided-hint settings are stored in
`%APPDATA%\PickUsSomeApp\ui-state.json` and restored on the next launch, so the
output fields and **Browse** dialogs start where the last file was saved or
opened instead of always at the Desktop. Capture output fields default to the
Desktop each time another application is selected, unless you manually edit the
field or choose a folder with **Browse...**; that manual choice is kept in the
current session. When PUSA starts on Protection, Registry, AppData & services
or Autoruns (for example after adaptive tab ordering), that tab's scan starts
immediately so its list is populated without switching tabs. **Refresh**
rescans the data and clears the log on every tab.

### Guided hints

The first time PUSA opens on a PC, a short guided tour of speech bubbles
explains the workspace: the tab strip and every tab, the workspace, **Clear
log**, **Refresh**, the tab's main action button and the per-tab log panel, the
**Settings** button and each Settings section (Appearance, Performance, Tabs,
Protection, Updates and Guided hints), and the Protection widgets (real-time
monitor, Quick scan, Scan folder, scan results, real-time alerts, quarantine
and remediation guidance). Each bubble highlights the control it describes and
the window switches to the matching tab or scrolls the Settings panel to the
matching section. Use **Next** / **Back** (or the Right / Left arrow keys) to
move through the tour, **Skip tour** (Esc) to end it, or **Finish** on the last
step. The speech bubbles follow the language selected in **Settings >
Appearance**, so changing the language updates the tour as well. The tour is
recorded as completed in `ui-state.json` and does not appear on later launches.
To see it again, tick **Show guided hints** in Settings or press **Replay guided
hints**; both restart the tour from the first step.

### Protection

The **Protection** tab is a local, offline malware-protection panel styled after
a modern security suite. It never uploads files, never contacts a cloud service
and needs no signature updates; every score and alert is explained by the local
indicator behind it.

- **Quick scan** examines the usual malware hangouts for the current user:
  Downloads, Desktop, Documents, Temp, the per-user Programs folder and the
  Startup folders. **Scan folder...** runs the same analysis on any folder or
  drive you choose. A scan can be stopped at any time.
- **Heuristics** score each candidate from explainable indicators: PE structure
  (packed/encrypted or high-entropy sections, writable and executable sections,
  unusual entry points, suspicious imports such as process injection, keylogging
  or anti-analysis APIs), script content (encoded PowerShell, download
  cradles, Defender tampering, shadow-copy deletion, keylogger APIs) and
  location/name traits (double extensions such as `invoice.pdf.exe`, hidden
  executables, Temp/Downloads/Startup folders, lure words). Indicators are
  correlated so a single weak trait (compression, network APIs, a URL, a
  writable section or an administrator manifest on a normal program) is never
  enough for **High risk**: High needs several serious indicators that agree,
  while one serious indicator is rated **Suspicious**. Files in Windows-owned
  folders (the Windows directory, Microsoft's ProgramData/AppData trees and
  built-in Windows applications) and files with a valid local Authenticode
  signature but no hostile behaviour are skipped instead of being presented as
  threats. Findings are rated **Low risk**, **Suspicious** or **High risk**;
  expand or hover a row to read every reason.
- **Inspect...** on a finding asks for explicit permission first, then reads the
  file locally on a background worker and opens a detailed report: metadata and
  attributes, SHA-256 and FNV fingerprints, version information and local
  signature status, PE sections with entropy and access flags, imports,
  interesting embedded command strings, script lines matching the heuristics and
  the indicators behind the finding. Inspection never executes or modifies the
  file, sends nothing anywhere and never runs automatically for scan results.
- **Quarantine** stores a suspicious file under
  `<data dir>\quarantine` with a `.quarantine` extension (never executed) and
  keeps its original path, timestamp, fingerprint and indicators in a sidecar
  `.json` file. Quarantined items can be **Restore**d to their original path or
  **Delete permanently**. **Delete** on a finding removes it immediately after a
  confirmation; files in use are scheduled for deletion at the next Windows
  restart.
- **Real-time protection** starts with PUSA when enabled and polls running
  processes, loaded modules and autostart state. It raises an alert when a core
  Windows process (`lsass.exe`, `svchost.exe`, ...) spawns a command or script
  host, when a user-writable module is loaded into a core Windows process such
  as `explorer.exe` (code injection or keylogger hooks), when a process or
  module shows keylogger-style names or APIs, or when a new Run/RunOnce entry or
  Startup-folder file appears. With **Block & quarantine threats automatically**
  on (the default), High-risk findings outside Windows-owned paths and Program
  Files are stopped, their files are quarantined and offending startup entries
  are removed; locked files fall back to deletion at the next restart.
  Windows-owned files and Program Files are never modified.
- **Remediation guidance** lists the recommended steps after an infection:
  disconnect from the internet, quarantine or delete High-risk findings,
  restart and rescan, review Autoruns, run a full Microsoft Defender scan, use
  Safe Mode when a file cannot be deleted, change important passwords from
  another trusted device, and scan removable drives.

The monitor is heuristic polling rather than a kernel driver or Event Tracing
for Windows, so it is defence in depth that complements Microsoft Defender; it
does not replace a full antivirus engine, and the severity labels are
explainable indicators rather than a malware verdict.

### Registry, AppData & services leftovers

The **Registry, AppData & services** tab lists uninstall entries, top-level keys
under `HKCU\Software`, `HKLM\SOFTWARE` and `HKLM\SOFTWARE\WOW6432Node`,
the top-level folders under `Roaming`, `Local`, `LocalLow` and `ProgramData`,
and the Windows services registered under `HKLM\SYSTEM\CurrentControlSet\Services`.
Every item is matched against the applications Windows still lists and still
has on disk:

- **Installed** — belongs to an installed application. Matching also follows
  registry values that point into an installed application's folder, and keys
  or services named after a service or driver (for example
  `HKLM\SOFTWARE\tap0901`) are linked through the service's display name, INF
  metadata, executable path and driver version information.
- **Leftover** — no installed application matches the folder, key or service.
  Empty keys with nothing to clean are skipped. AppData folders, including
  empty ones, are matched against installed applications; a folder with no
  installed owner is cleanable and is deleted together with its contents during
  cleanup, including when the folder itself is empty.
- **Protected** — Windows components, `SystemComponent` MSI entries, hardware
  vendor keys/folders/services, values that point into Windows- or
  Microsoft-owned locations, wording such as `AppDataLow`, well-known
  toolchain caches and Windows servicing/Installer folders under `ProgramData`
  (`Microsoft`, `Package Cache`, `SoftwareDistribution`, `USOPrivate`,
  `USOShared`, `regid.*` and similar). These are never offered for cleanup.

The list can be filtered to leftovers, installed apps or everything, and
searched by name, kind or path. The **Open location** button on each row opens
an AppData folder in File Explorer or a registry key or service key in Registry
Editor (selected through Registry Editor's last-key setting, so no write-warning
prompt appears). **Clean all leftovers** selects every leftover and
opens a confirmation dialog that shows how many registry keys, AppData folders
and services will be deleted; individual rows can also be checked for a partial
cleanup. Services are removed through the Windows Service Control Manager
(`DeleteService`). Deletion runs on a worker thread and reports anything that
could not be removed (for example locked files) in the log. The scan and the
installed-app list are refreshed after a cleanup.

### Autoruns

The **Autoruns** tab is strictly read-only; PUSA never edits, disables or
deletes an autostart entry. It reads `Run`/`RunOnce` keys under `HKCU`,
`HKLM` and the 32-bit `WOW6432Node` view, the per-user and all-users Startup
folders, Task Scheduler XML files under `System32\Tasks` and automatic or
boot-start services/drivers from `HKLM\SYSTEM\CurrentControlSet\Services`.
Localized display names are resolved through Windows, and entry names show a
friendly name where one can be derived: the task description for scheduled
tasks, the service display name for services and drivers, and the executable's
FileDescription/ProductName version resource for Run entries and other
targets. The original technical name (Run value name, service key, task path or
startup file name, plus the resolved shortcut target) stays visible in the row
tooltip, the detail dialog and search results. Entries are ordered with
possible malware and malicious indicators at the top, ordinary entries next and
**Windows component** entries at the bottom. Disabled tasks are marked, and
the list can be filtered by entry name, technical name, command, type, location
or risk label. Clicking an entry opens a detail dialog that explains what that
kind of autostart does, shows the exact command, target, location and the
reasons behind its label, and recommends what to check. Entries whose
executable or file is inside the Windows folder (or another folder that ships
with Windows, including Microsoft Defender) are labelled **Windows component**;
local heuristic checks mark scripts, encoded or hidden PowerShell, download
tools, Temp/Downloads executables, user-writable targets, double extensions and
lookalike system names as **Possibly malicious** or **Malicious indicators**.
The label is based on local rules and is not a malware scan result. **Open
location** selects the executable or file in File Explorer (falling back to
the registry key or task file when no file is found).

### Settings

The **Settings** button in the top bar opens a small scrollable window with the
theme picker, the **Language** picker (English or Azerbaijani) and an
**Enable animations** switch. Turning animations off removes every
fade, slide and typing effect, so screens switch instantly — the recommended
setting for older PCs. The **Tabs** section lets you reorder tabs with ↑/↓,
hide unwanted tabs with the **Show** checkboxes (at least one tab always stays
visible), and turn on **Order tabs by most used**: PUSA counts presses of each
tab's main action button (Unpack & repack, Capture/Create backup, Install,
Clean, Rescan or Quick scan — not tab visits), persists the counters in
`ui-state.json` and puts the most-used tab first from the next launch. The tab
strip stays frozen while the app is open, so tabs never move under the pointer;
ties keep the manual order. **Reset tab order & usage** restores the default
order — **Capture & Back up**, **Restore from a backup**, **Registry &
AppData**, **Autoruns**, **Protection**, **UnpackPMA** — resets the visible tabs
so **Autoruns**, **Protection** and **UnpackPMA** are hidden again, and clears
the counters, immediately. A `ui-state.json` written by an older layout adopts
the current default once: the tab order is reset and the advanced tabs are
hidden, while hidden tabs the user chose and usage counters are kept. Files
from the previous layout keep their custom order and their **UnpackPMA**
visibility; **Autoruns** and **Protection** are added to the hidden set. The
window also opens with only the visible rows built: the installed-app list is
virtualised, icons are downscaled to 32 px, the registry scan runs on a worker
thread and the log keeps only its newest 800 lines shaped, which keeps
scrolling smooth on weak hardware. The log panel is per-tab: each workflow keeps
its own buffer and progress bars, so a Leftovers scan never displays
installed-application counts and an Autoruns scan never displays capture output.
Switching tabs rebuilds the panel from the entered tab's saved buffer, so its
output is shown immediately and the tab being left keeps its own log for when
you return. Switching to Registry, AppData & services, pressing **Refresh** and
returning to Capture & Back up no longer duplicates lines in that tab's log;
shared background scans are recorded only once.

The **Protection** section of Settings switches **Real-time protection** (start
or stop the behavioural monitor while PUSA is open) and **Block & quarantine
threats automatically** on or off; both are saved in `ui-state.json` and the
real-time monitor starts with the app when enabled. The **Updates** section
shows the installed version, has a **Check for updates automatically at startup**
checkbox (on by default) and checks GitHub for the latest release; **Check for
updates** works manually at any time and **Download & install** updates this
copy in place. When an automatic check at startup finds a newer release, PUSA
opens a prompt asking whether to update now (**Update now**, **Later**, or
**Release notes**); nothing is installed without confirmation, and the prompt
waits until the first-run guided tour is finished. A banner under the tab strip
also offers **Download & install**, **Release notes** and **Later** while an
update is available. The downloaded `PUSA_Setup.exe` runs silently with
`/S /D=<current install folder> --relaunch` after closing the running copy,
replaces the files without an uninstall step and keeps saved settings and
backups, then starts the updated PUSA again automatically. Updates
need an internet connection and the same installer permissions as a manual
upgrade; offline or failed checks are reported only in Settings. The **Guided
hints** section holds **Show guided hints** and **Replay guided hints**.

## Microsoft Store apps

PUSA also lists the Microsoft Store packages installed for the current user
(discovered with the WinRT package manager and filtered to packages with a
visible application entry). Store rows are marked **Microsoft Store** and show
their publisher, package family name and Store product ID.

Capturing a Store app does not copy `C:\Program Files\WindowsApps` — that
folder is protected and managed by Windows. Instead PUSA:

- records the package identity (`package_family_name`, `package_name`,
  `package_full_name`) and resolves the Store product ID with
  `winget search --source msstore`;
- captures the per-user package data under `%LOCALAPPDATA%\Packages\<PFN>`
  into `_pusa\appdata\Local\Packages\<PFN>` when **Also capture AppData** is
  enabled. Before reading the data PUSA closes processes running from the
  package's installed folder so its databases are not held open; locked files
  are retried after the close, and if any file is still locked the capture fails
  with a clear message instead of silently producing an incomplete setup. Only
  volatile scratch folders (`AC`, `TempState`) and regenerable WebView2 browser
  caches (`Cache`, `Code Cache`, `GPUCache`, shader and component caches) are
  skipped; `LocalCache\EBWebView` cookies, Local Storage, IndexedDB and Service
  Worker state are kept so restored apps keep their signed-in session;
- captures the package's per-user registry keys (AppContainer Storage and
  SystemAppData) when **Auto-detect & capture registry keys** is enabled, and
  never touches shared protocol-handler keys under `HKCU\Software\Classes`.

Store setups are always per-user and skip the classic install-folder picker,
file copying, services, drivers, tasks, firewall rules, environment variables
and shortcuts. The generated setup stores only the uninstaller and the
**Apps & features** entry in `%LOCALAPPDATA%\Programs\PUSA\<App>`.

When run, a Store setup first checks whether the package is already registered
for the current user. If not, it installs it with
`winget install --source msstore` (using the product ID, or the exact display
name when no ID was resolved), logs winget output to `PUSA_Setup.log`, shows
elapsed progress and continues as soon as Windows registers the package even if
winget itself lingers. If `winget` fails or times out, the interactive setup
opens the Microsoft Store page by product ID or package family name and
continues automatically once the package appears; silent mode reports a clear
error instead. After the app is available, the setup closes the running Store
app, clears stale data from any fresh install while preserving the package
folders' Windows ACLs, restores the captured package data and registry keys,
and does not leave an empty `_pusa` folder in the management directory. The
uninstaller removes the restored package data and captured HKCU registry keys,
removes the PUSA Apps & features entry and leaves the Store app itself
installed; it never touches `WindowsApps`.

Old setups and manifests without Store metadata remain readable; the `store`
field is optional and defaults to none. Restoring a Store app from a `.psbu`
backup needs the package already installed or access to Microsoft Store,
because Windows owns the app binaries.

## Backup file (`.psbu`)

The **Capture & Back up** tab has two modes. *Capture an installed app*
builds one standalone setup. *Back up apps to one file* packages installed
applications into one `.psbu` file for offline migration to another PC. It can
back up **all installed applications** or a **selection**, with optional
**AppData**, **registry** and **Task Scheduler task** data. Each application is
captured with the normal capture pipeline and embedded as its own standalone
PUSA setup, so services, drivers, scheduled tasks, firewall rules, environment
variables, shortcuts and the Apps & features entry are restored too.

**Include related Task Scheduler tasks** is available for both capture and
backup and is unchecked by default. When enabled, PUSA matches task XML that
points into the app's install folder or at its main executable automatically.
A task that only mentions the app by name or path is uncertain: PUSA asks about
it with **No** as the default answer, and dismissing the prompt leaves the task
out of the capture.

The **Restore from a backup** tab opens such a file, lists the applications it
contains (with `[admin]`, `[AppData]` and `[registry]` tags) and installs the
selected entries. A `.psbu` file can also be double-clicked in Explorer or
dragged onto the PUSA window; both actions switch to the restore tab and load
the file immediately. Backups never overwrite an earlier file: a name that is
already taken is saved next to it as `name-2.psbu`, `name-3.psbu`, and so on.
The association and the backup file icon are written when PUSA starts, so they
always point at the running executable (installed or portable), but Explorer is
only asked to refresh when an association value or the icon actually changed.

While a job runs, the log panel shows one progress bar per active process —
for example a capture and a backup at the same time. Bars report the current
stage (copying files, capturing registry data, packing the setup, installing an
application) and the estimated time remaining, and disappear when the job
finishes. While **Capture & Back up** or **Restore from a backup** is working, a
**Cancel** button appears under the main action. Cancelling ends the job's
external helper processes, removes partial output and temporary files, reports
in the log which processes were stopped, and leaves the tab ready for another
attempt.

The file is a ZIP container:

```
[ pusa-backup.json ][ apps/app-0001.exe ][ apps/app-0002.exe ] ...
```

`pusa-backup.json` lists the applications, their versions, the captured scope
and whether AppData/registry data is included. Restoring extracts the selected
setups to the work directory, runs each one silently (`/S`) and removes the
temporary copies; setups that need administrator rights request elevation
themselves. Nothing is downloaded, so the restore works on a machine with no
internet connection. Silent installs use the recorded original path, which keeps
applications where they were on the old PC.

Backups created with the previous `.pusabackup` extension are still recognised
and can be opened in the restore tab.

To create and restore from the command line during development, use
`backup::create_backup`, `backup::read_manifest` and `backup::restore_apps` in
`src/backup.rs`.

When the setup installs into a different folder, captured absolute paths in
registry string values, scheduled-task XML and environment values are rewritten
to the chosen directory, so shell extensions and App Paths keep working.

**Capture an installed app** with **Also capture AppData (settings)** enabled
stores the application's folders from `%APPDATA%`, `%LOCALAPPDATA%` and
`AppData\LocalLow` inside the setup payload. Discovery matches the folder name
against the display name, registry name, install folder and main executable, so
applications whose data folder differs from their display name (for example
`ElectronMail 5.3.11` and `%APPDATA%\electron-mail`) are captured too. The
installer restores those files into the user profile of the PC where the setup
runs — not into the program folder — and keeps them when the app is uninstalled.
When UAC elevates the setup, the profile paths of the account that launched it
are passed to the elevated process, so the data still lands in that user's
profile even if a different administrator account is entered.

Both the setup and the uninstaller refuse to touch protected locations: drive
roots, `%USERPROFILE%`, Desktop, Documents, Downloads, `%ProgramData%`,
`Program Files`, `%WINDIR%` and `%TEMP%`. Choosing one shows an error and the
picker reopens; the uninstaller also only deletes a folder that still contains
the `Uninstall.exe` it wrote.

The uninstaller requests administrator rights automatically when its install
folder is under `Program Files` or `ProgramData`, even for packages captured
from a per-user location. It also closes processes running from the install
folder (the application itself plus helpers such as crash handlers or
launchers) before deleting files, so a background helper cannot make uninstall
fail. If a file is still locked, it restores the Apps & features entry and the
uninstaller file so the uninstall can be retried.

Uninstallers written by older PUSA versions are refreshed automatically when
PUSA starts: their embedded manifest is kept and only the cleanup stub is
replaced, so Control Panel gains the new behaviour without reinstalling the
application. Uninstallers installed under `Program Files` are updated when PUSA
runs with administrator rights. Restoring from an older `.psbu` file applies the
same refresh to each embedded setup before it runs, so applications restored
into `Program Files` are fixed even when PUSA itself is not elevated.

Data and work directories resolve to the executable's folder (or the project
root in `cargo run`/`cargo test`), with `PUSA_HOME` overriding the data dir and
`PUSA_TOOLS` overriding the tools dir. Logs go to `<data dir>\pusa.log` with
2 MB rotation; intermediate files go to `<data dir>\work\{unpack,capture}`.

## Tests

```powershell
cargo test
```

- `builds_a_real_rust_installer` builds a payload with `setup::build_setup`,
  verifies the appended trailer/magic and decodes the manifest back.
- `extracts_embedded_tap_from_nsis_setup` parses a real NSIS fixture and checks
  that the embedded `.tap` is recovered without external tools.
- `legacy_tap_parser_roundtrip` writes a synthetic `.tap` record and verifies
  extraction.
- `restores_captured_appdata_into_the_user_profile` builds a setup with
  `_pusa/appdata` payload entries and verifies they land in Roaming, Local and
  LocalLow, stay out of the install folder and survive uninstall.
- `data_only_restores_appdata_and_user_settings_without_touching_install`
  verifies `/DataOnly` restores captured AppData and HKCU settings over an
  existing official installation without elevation, program-file changes, OS
  integration, machine registry writes or a new uninstall entry.
- `setup_refuses_existing_install_in_a_different_folder` and
  `downgrade_is_refused_by_default_and_allowed_with_flag` cover update-folder
  conflicts, default downgrade refusal, the explicit override, original
  uninstall/App Paths identity merging and cleanup.
- `backup_roundtrip_restores_an_application_offline` captures a throwaway app
  into a `.psbu`, deletes the source, restores it from the backup alone
  and uninstalls it again.
- `builds_a_store_setup_manifest_without_copying_program_files` builds a Store
  setup, checks its per-user manifest, product metadata and
  `_pusa/appdata/Local/Packages/<PFN>` payload layout; unit tests cover winget
  output parsing, Store logo variant resolution and PNG logos, package data
  capture with cache skipping, Store system-package filtering, Store manifest
  round-tripping/backward compatibility and uninstaller registry-key handling.
- Unit tests cover GUID packing, service `ImagePath` parsing, name sanitising
  and UTF-16 decoding.
- Protection tests cover entropy scoring, encoded PowerShell, Defender
  tampering and shadow-copy deletion heuristics, benign scripts scoring low,
  double extensions, suspicious PE import strings, scripts in Downloads, hash
  stability, manual inspection reports and a quarantine/restore/delete
  round-trip; severity tests check that single weak indicators stay Low and
  normal signed programs are not reported.
- Settings tests cover the one-time migration to the current default tab order
  (**Capture & Back up**, **Restore from a backup**,
  **Registry, AppData & services**, **Autoruns**, **Protection**,
  **UnpackPMA**), **Autoruns**, **Protection** and **UnpackPMA** hidden by
  default,
  the Azerbaijani language preference with fallback for unknown values, custom
  order persistence and round-tripping the protection, update-check and hint
  preferences.
- Localization tests verify Azerbaijani interface, tab labels and guided-hint
  translations, formatted status templates and localized log-level colouring.
- Progress tests cover estimated remaining time, per-job cancellation and child
  process cleanup.

## Notes / differences from the Python original

- The GUI is egui instead of tkinter; labels, options and all three workflows
  match.
- `--selftest` is an addition for headless diagnostics.
- Registry capture produces structured JSON (`RegKeyData`) in the manifest and
  is applied with `winreg`, skipping `…\Uninstall\` subkeys so stale Control
  Panel entries are never recreated.
- MSI self-containment probing and MSI install/uninstall use `msi.dll`
  directly; payload staging is a pure-Rust recursive copy. Re-running a setup
  when its product is already installed performs a full maintenance reinstall
  from the bundled package, using the file name recorded in the MSI
  registration, so it no longer fails with 1603 when the original source file
  has been deleted.
- Task Scheduler, Windows Firewall and environment variables are read/written
  through COM and the registry, not PowerShell.
- Shortcuts use `IShellLink`; "open in Explorer" uses
  `SHOpenFolderAndSelectItems`.
- Unpacking no longer needs 7-Zip. The outer NSIS container is read by the
  pure-Rust `nsis` crate, other self-extractors by Windows `tar.exe`, and
  7-Zip is only an optional fallback.
