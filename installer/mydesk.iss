; MyDesk installer (Inno Setup 6). Built by .github/workflows/release.yml:
;   ISCC /DMyAppBuild=1012 /DSourceDir=C:\path\to\target\release installer\mydesk.iss
; Output: installer\Output\MyDesk-Setup.exe
;
; Per-user by default (no admin): %LOCALAPPDATA%\Programs\MyDesk. Choosing
; "all users" in the first dialog installs to Program Files and also adds
; the Windows Firewall rule (that needs admin; otherwise Windows asks on
; MyDesk's first run). MyDesk updates itself by running this installer with
; /SILENT; it closes MyDesk, replaces the files and starts it again.

#ifndef MyAppBuild
  #define MyAppBuild "0"
#endif
#ifndef SourceDir
  #define SourceDir "..\target\release"
#endif

#define MyAppName "MyDesk"
#define MyAppExe "mydesk.exe"

[Setup]
; Never change AppId: updates find the existing install by it.
AppId={{6F1C2B8E-4D3A-4F7B-9E21-5A8C0D4B7E13}
AppName={#MyAppName}
AppVersion=1.0.{#MyAppBuild}
AppVerName={#MyAppName} build {#MyAppBuild}
AppPublisher=MyDesk
VersionInfoVersion=1.0.{#MyAppBuild}.0
DefaultDirName={autopf}\{#MyAppName}
DefaultGroupName={#MyAppName}
DisableProgramGroupPage=yes
DisableDirPage=auto
DisableReadyPage=yes
PrivilegesRequired=lowest
PrivilegesRequiredOverridesAllowed=dialog
; "x64compatible" is Inno 6.3+; older runner images may have 6.2.
#if Ver >= EncodeVer(6,3,0)
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
#else
ArchitecturesAllowed=x64
ArchitecturesInstallIn64BitMode=x64
#endif
OutputDir=Output
OutputBaseFilename=MyDesk-Setup
Compression=lzma2
SolidCompression=yes
WizardStyle=modern
UninstallDisplayIcon={app}\{#MyAppExe}
UninstallDisplayName={#MyAppName}
; Close a running MyDesk before replacing its files (Restart Manager);
; MyDesk is started again by the [Run] entry below, also after /SILENT.
CloseApplications=force
RestartApplications=no
; The Run value is per user on purpose, also in an all-users install.
UsedUserAreasWarning=no
#ifexist "mydesk.ico"
SetupIconFile=mydesk.ico
#endif

[Languages]
Name: "english"; MessagesFile: "compiler:Default.isl"

[Tasks]
Name: "desktopicon"; Description: "Create a desktop shortcut"; GroupDescription: "Shortcuts:"
Name: "autostart"; Description: "Start MyDesk when Windows starts (minimized)"; GroupDescription: "Startup:"; Flags: unchecked

[Files]
Source: "{#SourceDir}\{#MyAppExe}"; DestDir: "{app}"; Flags: ignoreversion

[Icons]
Name: "{autoprograms}\{#MyAppName}"; Filename: "{app}\{#MyAppExe}"
Name: "{autodesktop}\{#MyAppName}"; Filename: "{app}\{#MyAppExe}"; Tasks: desktopicon

[Registry]
; Same value as Settings > Start MyDesk when Windows starts (per user).
Root: HKCU; Subkey: "Software\Microsoft\Windows\CurrentVersion\Run"; ValueType: string; ValueName: "MyDesk"; ValueData: """{app}\{#MyAppExe}"" --minimized"; Tasks: autostart; Flags: uninsdeletevalue
; Turned on later from Settings: still removed on uninstall.
Root: HKCU; Subkey: "Software\Microsoft\Windows\CurrentVersion\Run"; ValueName: "MyDesk"; Flags: dontcreatekey uninsdeletevalue

[Run]
; Inbound rule on Private networks, only when installing as admin.
Filename: "{sys}\netsh.exe"; Parameters: "advfirewall firewall delete rule name=""MyDesk"" program=""{app}\{#MyAppExe}"""; Flags: runhidden waituntilterminated; Check: IsAdminInstallMode
Filename: "{sys}\netsh.exe"; Parameters: "advfirewall firewall add rule name=""MyDesk"" dir=in action=allow program=""{app}\{#MyAppExe}"" enable=yes profile=private"; Flags: runhidden waituntilterminated; Check: IsAdminInstallMode
; Also runs after a silent update: that is how MyDesk restarts itself.
Filename: "{app}\{#MyAppExe}"; Description: "Open MyDesk"; Flags: nowait postinstall runasoriginaluser

[UninstallRun]
Filename: "{sys}\netsh.exe"; Parameters: "advfirewall firewall delete rule name=""MyDesk"" program=""{app}\{#MyAppExe}"""; Flags: runhidden waituntilterminated; Check: IsAdminInstallMode; RunOnceId: "DelFirewallRule"

[UninstallDelete]
; Update downloads land in %TEMP%; settings and paired devices in
; %APPDATA%\MyDesk are kept (reinstalling keeps the pairing).
Type: filesandordirs; Name: "{localappdata}\MyDesk\logs"
