; Inno Setup 6 script for Ultratone (Rust native Windows edition)

#ifndef AppVersion
  #define AppVersion "2.2.3"
#endif
#ifndef AppBuild
  #define AppBuild "0"
#endif
#ifndef StageDir
  #define StageDir "release\portable-" + AppVersion
#endif

#define AppName "Ultratone"
#define AppPublisher "Sanmeet Sharma"
#define AppURL "https://github.com/sanmeetsharma/ultratone"
#define AppExeName "Ultratone.exe"
#define AppAumid "SanmeetSharma.Ultratone"
#define AppMutexName "Local\Ultratone.Native.Mutex"

[Setup]
AppId={{7E8B63E2-4F55-4B59-9C68-8B4D2B7C4E19}
AppName={#AppName}
AppVersion={#AppVersion}
AppVerName={#AppName} {#AppVersion}
AppPublisher={#AppPublisher}
AppPublisherURL={#AppURL}
AppSupportURL={#AppURL}
AppUpdatesURL={#AppURL}/releases
VersionInfoVersion={#AppVersion}.{#AppBuild}
VersionInfoCompany={#AppPublisher}
VersionInfoProductName={#AppName}
VersionInfoProductVersion={#AppVersion}
DefaultDirName={localappdata}\Programs\{#AppName}
DefaultGroupName={#AppName}
DisableProgramGroupPage=yes
PrivilegesRequired=lowest
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
AppMutex={#AppMutexName}
CloseApplications=yes
CloseApplicationsFilter=*.exe
RestartApplications=no
SetupIconFile=assets\ultratone.ico
UninstallDisplayIcon={app}\{#AppExeName}
UninstallDisplayName={#AppName}
OutputDir=release
OutputBaseFilename=Ultratone-Setup-{#AppVersion}
Compression=lzma2/max
SolidCompression=yes
WizardStyle=modern
DisableWelcomePage=no

[Languages]
Name: "english"; MessagesFile: "compiler:Default.isl"

[Tasks]
Name: "desktopicon"; Description: "{cm:CreateDesktopIcon}"; GroupDescription: "{cm:AdditionalIcons}"; Flags: unchecked

[InstallDelete]
; Clean up legacy Electron 1.2.0 runtime files if upgrading in place
Type: filesandordirs; Name: "{app}\resources"
Type: filesandordirs; Name: "{app}\locales"
Type: files; Name: "{app}\*.dll"
Type: files; Name: "{app}\*.pak"
Type: files; Name: "{app}\*.dat"
Type: files; Name: "{app}\*.bin"
Type: files; Name: "{app}\Uninstall Ultratone.exe"
Type: files; Name: "{app}\LICENSE.electron.txt"
Type: files; Name: "{app}\LICENSES.chromium.html"

[Registry]
; Remove legacy Electron 1.2.0 Uninstall entry so Installed Apps lists only the official native app
Root: HKCU; Subkey: "Software\Microsoft\Windows\CurrentVersion\Uninstall\f26364c5-7910-57f6-a154-762863330ac3"; Flags: deletekey

[Files]
Source: "{#StageDir}\{#AppExeName}"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#StageDir}\README.md"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#StageDir}\ultratone-spicetify.js"; DestDir: "{app}"; Flags: ignoreversion

[Icons]
Name: "{autoprograms}\{#AppName}"; Filename: "{app}\{#AppExeName}"; AppUserModelID: "{#AppAumid}"; Comment: "Full-screen synchronized lyrics for Spotify"
Name: "{autodesktop}\{#AppName}"; Filename: "{app}\{#AppExeName}"; AppUserModelID: "{#AppAumid}"; Tasks: desktopicon; Comment: "Full-screen synchronized lyrics for Spotify"

[Run]
Filename: "{app}\{#AppExeName}"; Description: "{cm:LaunchProgram,{#StringChange(AppName, '&', '&&')}}"; Flags: nowait postinstall skipifsilent
Filename: "{app}\{#AppExeName}"; Flags: nowait; Check: RelaunchAfterSilentUpdate

[Code]
function RelaunchAfterSilentUpdate: Boolean;
begin
  Result := WizardSilent and (ExpandConstant('{param:relaunch|0}') = '1');
end;
