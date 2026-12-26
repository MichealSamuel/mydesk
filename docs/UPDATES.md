# In-app updates + Windows installer (contract)

Why: every update today means GitHub Actions -> download artifact zip -> unzip
-> install over the top (phone) / replace the exe (PC). The user wants it to
feel like a real product. Step 1 of the roadmap (then: auto-discovery, phone
photos on the PC, Gesture mode, clipboard + notifications, Wi-Fi Direct).

## Release pipeline (GitHub Actions)

- New workflow `.github/workflows/release.yml` (the user pastes it via "Create
  new file"; the web uploader skips .github). It replaces android.yml,
  windows.yml and desktop.yml for normal use (the user deletes those on
  GitHub; the repo copies are removed too). Triggers: push to main,
  workflow_dispatch.
- Build number: `MYDESK_BUILD = 1000 + github.run_number`, set in a first
  step into $GITHUB_ENV and used by both jobs. 1000+ keeps Android's
  versionCode above every build from the old android.yml (it used the run
  number, < 100), so installs update in place.
- Jobs: `android` (as android.yml today: JDK 17, SDK/NDK, cargo-ndk, host test
  of mydesk-android, assembleDebug signed with the shared debug keystore,
  lint advisory) and `windows` (windows-latest, MSVC release build of
  mydesk-desktop and mydesk-fakehost, then an Inno Setup installer), then
  `release` (needs both, `permissions: contents: write`) creating a GitHub
  Release with tag `build-<MYDESK_BUILD>`, name `MyDesk build <N>`, body =
  the head commit message, and these assets with EXACTLY these names:
  - `MyDesk.apk`
  - `MyDesk-Setup.exe` (installer)
  - `MyDesk-Windows.zip` (portable: mydesk.exe, mydesk-fakehost.exe, the .bat, READ ME)
  Also keep the APK and the Windows zip as workflow artifacts (fallback).
- Both builds get, at compile time: `MYDESK_BUILD` (number) and
  `GITHUB_REPOSITORY` (`owner/repo`, set by Actions). Local/dev builds
  without them report build 0 and never offer updates.

## Update check (both apps)

- GET `https://api.github.com/repos/<GITHUB_REPOSITORY>/releases/latest`
  with `Accept: application/vnd.github+json` and a User-Agent. Parse
  `tag_name` (`build-<N>`), `body`, `html_url`, `published_at`,
  `assets[].name/.size/.browser_download_url`.
- Newer = N > own build. Check on launch at most once every 12 h, plus a
  "Check for updates" button in Settings. No network at all = silent (this
  app is mostly used offline on a phone hotspot without data); show errors
  only for the manual check. HTTP 404 on releases/latest means either no
  release yet or a private repo: say "No release found. If the GitHub repo
  is private, make it public or updates can't be downloaded."
- UI: a calm banner/card "MyDesk build N is ready" with "What's new" (the
  release body, first ~6 lines) and Update / Later. Settings shows the
  current build number and "Up to date" / the available build.
- Never interrupt a live session: if a session is connected, the banner waits
  (or says "Finish the session first").
- The apps go online ONLY for this. Pairing, sessions and files stay offline.

## Phone (Kotlin)

- versionCode = MYDESK_BUILD, falling back to GITHUB_RUN_NUMBER, then 1;
  versionName "1.0.<N>". BuildConfig fields for the build number and the repo.
- Download `MyDesk.apk` to the app cache with progress (HttpURLConnection,
  follow redirects to objects.githubusercontent.com; verify the size), then
  install with PackageInstaller (session API, shows the system confirm
  dialog). Needs REQUEST_INSTALL_PACKAGES; if the user hasn't allowed
  "Install unknown apps" for MyDesk, open that settings page with a clear
  explanation, and continue when they come back.
- After an update (versionCode changed since last launch): if
  ControlService.isStuck, show the "Turn remote control back on" dialog
  straight away, because Android often stops the accessibility service on
  update (seen twice on the user's Redmi).

## PC (Rust, Windows)

- No console window: `#![cfg_attr(windows, windows_subsystem = "windows")]`.
  Logs go to `%LOCALAPPDATA%\MyDesk\logs\mydesk.log` (keep the last few MB;
  roll over), and still to stderr when there is one. When started with CLI
  args (--headless, --print-uri, --help...), attach to the parent console
  (AttachConsole(ATTACH_PARENT_PROCESS)) so output still shows in a
  terminal; the "Try with a test phone.bat" flow must keep working.
- Settings gets: build number, Check for updates, "Open logs folder",
  "Copy log" (last ~500 lines to clipboard, for pasting to the developer),
  and "Start MyDesk when Windows starts" (HKCU\Software\Microsoft\Windows\
  CurrentVersion\Run, value "MyDesk", `"<exe>" --minimized`; --minimized
  starts with the window minimized). Use `reg.exe` or the windows API the
  crate already links; avoid new native deps.
- Update: download `MyDesk-Setup.exe` to %TEMP% with progress (HTTPS from
  Rust: a small pure-Rust client such as `ureq` with rustls, no OpenSSL,
  because the Windows build is also cross-compiled with mingw), then run it
  with `/SILENT /SUPPRESSMSGBOXES /NORESTART` and exit; the installer
  restarts MyDesk when done. A portable (non-installed) mydesk.exe instead
  opens the release page in the browser.
- Inno Setup script `installer/mydesk.iss`: per-user install by default
  ({localappdata}\Programs\MyDesk, no admin) with Start menu + optional
  desktop shortcut, optional "Start with Windows" task, an inbound Windows
  Firewall rule for mydesk.exe on Private networks when run elevated
  (otherwise Windows asks on first run as today), uninstaller removes the
  rule, closes a running MyDesk before replacing files, relaunches after a
  silent update. App icon if one exists in the repo (else Inno's default).
