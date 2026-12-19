#ifndef AppVersion
  #error AppVersion must be defined (/DAppVersion=x.y.z)
#endif
#ifndef Arch
  #error Arch must be defined (/DArch=x86_64 or /DArch=aarch64)
#endif
#ifndef PackageDir
  #error PackageDir must be defined (/DPackageDir=<staged package directory>)
#endif
#ifndef OutputDir
  #define OutputDir "."
#endif
#ifndef FileVersion
  #define FileVersion AppVersion
#endif

#if Arch == "aarch64"
  #define ArchAllowed "arm64"
#else
  #define ArchAllowed "x64compatible"
#endif

#ifdef OmpEdition
  #define EditionName "Zeron OMP"
  #define EditionBasename "zeron-omp"
#else
  #define EditionName "Zeron"
  #define EditionBasename "zeron"
#endif

[Setup]
#ifdef OmpEdition
AppId={{44EF269E-2B76-4769-955D-C088C67206A6}
AppPublisherURL=https://github.com/suryavamsi6/zeron
AppSupportURL=https://github.com/suryavamsi6/zeron/issues
#else
AppId={{AD5DEC34-E254-467B-8F24-8127EBAF4DA6}
AppPublisherURL=https://zeron.sh
AppSupportURL=https://github.com/zeronsh/zeron/issues
AppUpdatesURL=https://github.com/zeronsh/zeron/releases
#endif
AppName={#EditionName}
AppVersion={#AppVersion}
AppVerName={#EditionName} {#AppVersion}
AppPublisher=Zeron
VersionInfoVersion={#FileVersion}
PrivilegesRequired=lowest
DefaultDirName={autopf}\{#EditionName}
DisableProgramGroupPage=yes
DisableDirPage=auto
DisableReadyPage=yes
ArchitecturesAllowed={#ArchAllowed}
ArchitecturesInstallIn64BitMode={#ArchAllowed}
MinVersion=10.0
OutputDir={#OutputDir}
OutputBaseFilename={#EditionBasename}-{#AppVersion}-windows-{#Arch}-setup
SetupIconFile=zeron.ico
UninstallDisplayIcon={app}\zeron.exe
UninstallDisplayName={#EditionName}
WizardStyle=modern
Compression=lzma2/max
SolidCompression=yes
CloseApplications=yes
RestartApplications=no
; Inno Setup 6.7+ turns on Windows' RedirectionGuard for Setup, and a
; per-user Setup passes it to the zeron.exe it opens from the finish page,
; then to the engine and every agent. None of them can then follow a junction
; or symlink the user made, such as skills linked into ~/.claude/skills
; (error 448, "untrusted mount point"), and in-app updates keep it.
RedirectionGuard=no

[Tasks]
Name: "desktopicon"; Description: "{cm:CreateDesktopIcon}"; GroupDescription: "{cm:AdditionalIcons}"; Flags: unchecked

[Files]
Source: "{#PackageDir}\zeron.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#PackageDir}\zeron-update.json"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#PackageDir}\LICENSE"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#PackageDir}\THIRD_PARTY_NOTICES.md"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#PackageDir}\licenses\*"; DestDir: "{app}\licenses"; Flags: ignoreversion recursesubdirs createallsubdirs
#ifdef Zgx
Source: "{#PackageDir}\beta\*"; DestDir: "{app}\beta"; Flags: ignoreversion recursesubdirs createallsubdirs
#endif

[Icons]
Name: "{autoprograms}\{#EditionName}"; Filename: "{app}\zeron.exe"
Name: "{autodesktop}\{#EditionName}"; Filename: "{app}\zeron.exe"; Tasks: desktopicon

#ifndef OmpEdition
[Registry]
Root: HKCU; Subkey: "Software\Classes\zeron"; ValueType: string; ValueName: ""; ValueData: "URL:Zeron"; Flags: uninsdeletekey
Root: HKCU; Subkey: "Software\Classes\zeron"; ValueType: string; ValueName: "URL Protocol"; ValueData: ""
Root: HKCU; Subkey: "Software\Classes\zeron\DefaultIcon"; ValueType: string; ValueName: ""; ValueData: """{app}\zeron.exe"",0"
Root: HKCU; Subkey: "Software\Classes\zeron\shell\open\command"; ValueType: string; ValueName: ""; ValueData: """{app}\zeron.exe"" ""%1"""

#endif

[Run]
Filename: "{app}\zeron.exe"; Description: "{cm:LaunchProgram,{#EditionName}}"; Flags: nowait postinstall skipifsilent

[UninstallDelete]
Type: files; Name: "{app}\zeron.exe.old"
Type: files; Name: "{app}\.zeron-update-incoming.exe"
Type: filesandordirs; Name: "{app}\.zeron-update-*"
Type: files; Name: "{app}\.zeron-completing.lock"
Type: files; Name: "{app}\zeron-version"
Type: filesandordirs; Name: "{app}\beta"
