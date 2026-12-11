; SwarmPlay's Windows installer (Inno Setup 6): SwarmPlay-Setup-x86_64.exe, built by
; .github/workflows/release.yml next to the portable zip, from the same staged folder.
;
;   iscc /DAppVersion=1.53.3 [/DDistDir=<folder with swarmplay.exe>] [/DOutDir=<output folder>] swarmplay.iss
;
; Per user, no administrator: self-update (src/update.rs) replaces swarmplay.exe in its own folder,
; so that folder must stay writable by the person, as %LOCALAPPDATA%\Programs is.

#ifndef AppVersion
  #error Pass the version from Cargo.toml: iscc /DAppVersion=x.y.z swarmplay.iss
#endif
; The staged release folder, the same files the zip holds (relative paths are from this file).
#ifndef DistDir
  #define DistDir "..\..\dist\swarmplay-windows-x86_64"
#endif
#ifndef OutDir
  #define OutDir "..\..\dist"
#endif

[Setup]
; Never change it: upgrades and the uninstall entry find the earlier install (and its folder) by it.
AppId={{86C58DF8-7F13-468E-87FA-B81A310A6E5D}
AppName=SwarmPlay
AppVersion={#AppVersion}
AppVerName=SwarmPlay {#AppVersion}
AppPublisher=SwarmPlay
AppPublisherURL=https://github.com/swarmplayhq/swarmplay
AppSupportURL=https://github.com/swarmplayhq/swarmplay/issues
AppUpdatesURL=https://github.com/swarmplayhq/swarmplay/releases
VersionInfoVersion={#AppVersion}
; Per user: {autopf} is %LOCALAPPDATA%\Programs, and no UAC prompt.
PrivilegesRequired=lowest
DefaultDirName={autopf}\SwarmPlay
; Always shown, upgrades too: the system drive may be full, so the person picks the drive.
DisableDirPage=no
DisableProgramGroupPage=yes
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
MinVersion=10.0
; A running SwarmPlay holds swarmplay.exe: Restart Manager closes it on upgrade and uninstall.
CloseApplications=yes
RestartApplications=no
SetupIconFile=..\..\assets\swarmplay.ico
UninstallDisplayIcon={app}\swarmplay.exe
UninstallDisplayName=SwarmPlay
ShowLanguageDialog=auto
WizardStyle=modern
Compression=lzma2/max
SolidCompression=yes
OutputDir={#OutDir}
OutputBaseFilename=SwarmPlay-Setup-x86_64

[Languages]
Name: "en"; MessagesFile: "compiler:Default.isl"
Name: "pt_BR"; MessagesFile: "compiler:Languages\BrazilianPortuguese.isl"

[Tasks]
; CreateDesktopIcon, AdditionalIcons and LaunchProgram are Inno's own messages, in both languages.
Name: "desktopicon"; Description: "{cm:CreateDesktopIcon}"; GroupDescription: "{cm:AdditionalIcons}"; Flags: unchecked

[Files]
; swarmplay.exe, README.md, LICENSE, THIRD-PARTY-NOTICES.md and licenses\, as in the zip.
Source: "{#DistDir}\*"; DestDir: "{app}"; Flags: ignoreversion recursesubdirs createallsubdirs

[Icons]
Name: "{autoprograms}\SwarmPlay"; Filename: "{app}\swarmplay.exe"; WorkingDir: "{app}"
Name: "{autodesktop}\SwarmPlay"; Filename: "{app}\swarmplay.exe"; WorkingDir: "{app}"; Tasks: desktopicon

[Run]
Filename: "{app}\swarmplay.exe"; Description: "{cm:LaunchProgram,SwarmPlay}"; Flags: nowait postinstall skipifsilent

[UninstallDelete]
; What self-update leaves next to the exe (src/update.rs). Settings (%APPDATA%\swarmplay), emulators
; and cache (%LOCALAPPDATA%\swarmplay) and games are the person's, and stay.
Type: files; Name: "{app}\swarmplay.old.exe"
Type: files; Name: "{app}\swarmplay.old-*.exe"
Type: files; Name: "{app}\swarmplay.previous.exe"
Type: files; Name: "{app}\.swarmplay.new.exe"
Type: files; Name: "{app}\.swarmplay-write-test"
Type: filesandordirs; Name: "{app}\.swarmplay-update"
Type: dirifempty; Name: "{app}"

[Code]
const
  RunKey = 'Software\Microsoft\Windows\CurrentVersion\Run';
  RunValue = 'SwarmPlay';

// Autostart (src/background.rs) is HKCU Run "SwarmPlay" = "<exe>" --background. Removed only when
// it starts this install's exe: another copy of SwarmPlay (a portable zip) keeps its own.
procedure CurUninstallStepChanged(CurUninstallStep: TUninstallStep);
var
  Command: String;
begin
  if (CurUninstallStep = usUninstall) and RegQueryStringValue(HKCU, RunKey, RunValue, Command) then
    if Pos(Lowercase(ExpandConstant('{app}\swarmplay.exe')), Lowercase(Command)) > 0 then
      RegDeleteValue(HKCU, RunKey, RunValue);
end;
