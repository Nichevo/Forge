; Forge for Windows: Inno Setup script.
; Built by CI and the release workflow:
;   iscc /DMyVersion=0.3.0 /DBinDir=..\target\release installer\forge.iss
; Installs for the current user only (no admin), so `forge update` can
; replace the programs later. The folder can be anywhere, e.g. D:\Forge.

#ifndef MyVersion
  #define MyVersion "0.0.0"
#endif
#ifndef BinDir
  #define BinDir "..\target\release"
#endif

[Setup]
AppId={{6B0F3E0A-5C1E-4C55-9F3A-F0A6E2B1C7D4}
AppName=Forge
AppVersion={#MyVersion}
AppVerName=Forge {#MyVersion}
AppPublisher=Forge contributors
VersionInfoVersion={#MyVersion}
VersionInfoCompany=Forge contributors
VersionInfoDescription=Forge setup
VersionInfoProductName=Forge
DefaultDirName={autopf}\Forge
DefaultGroupName=Forge
DisableProgramGroupPage=yes
DisableDirPage=no
UsePreviousAppDir=yes
PrivilegesRequired=lowest
ChangesEnvironment=yes
OutputDir=..\dist
OutputBaseFilename=Forge-Setup-{#MyVersion}
SetupIconFile=forge.ico
UninstallDisplayIcon={app}\forge.ico
; No compression: a packed, high-entropy overlay on an unsigned setup
; program is what antivirus heuristics call "obfuscated". It is larger
; but scans clean more often.
Compression=none
WizardStyle=modern
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible

[Tasks]
Name: "desktopicon"; Description: "Put a Forge icon on the desktop"
Name: "startup"; Description: "Start Forge's background service when I sign in"
Name: "path"; Description: "Let me type forge in PowerShell (adds the folder to PATH)"

[Files]
Source: "{#BinDir}\forge.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#BinDir}\forged.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#BinDir}\forge-desktop.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "forge.ico"; DestDir: "{app}"; Flags: ignoreversion

[Icons]
Name: "{group}\Forge"; Filename: "{app}\forge-desktop.exe"; IconFilename: "{app}\forge.ico"
Name: "{autodesktop}\Forge"; Filename: "{app}\forge-desktop.exe"; IconFilename: "{app}\forge.ico"; Tasks: desktopicon
Name: "{userstartup}\Forge service"; Filename: "{app}\forge-desktop.exe"; Parameters: "--background"; IconFilename: "{app}\forge.ico"; Tasks: startup

[Registry]
Root: HKCU; Subkey: "Environment"; ValueType: expandsz; ValueName: "Path"; ValueData: "{olddata};{app}"; Tasks: path; Check: NeedsAddPath(ExpandConstant('{app}'))

[Run]
Filename: "{app}\forge-desktop.exe"; Description: "Open Forge now"; Flags: postinstall nowait skipifsilent

[UninstallRun]
Filename: "{app}\forge-desktop.exe"; Parameters: "--stop"; RunOnceId: "StopForge"; Flags: runhidden waituntilterminated

[UninstallDelete]
Type: files; Name: "{app}\*.old"

[Code]
function NeedsAddPath(Dir: string): Boolean;
var
  Path: string;
begin
  if not RegQueryStringValue(HKEY_CURRENT_USER, 'Environment', 'Path', Path) then
  begin
    Result := True;
    exit;
  end;
  Result := Pos(';' + Uppercase(Dir) + ';', ';' + Uppercase(Path) + ';') = 0;
end;

// Stop a running Forge before its programs are replaced.
function PrepareToInstall(var NeedsRestart: Boolean): String;
var
  Exe: string;
  Code: Integer;
begin
  Result := '';
  Exe := AddBackslash(WizardDirValue) + 'forge-desktop.exe';
  if FileExists(Exe) then
    Exec(Exe, '--stop', '', SW_HIDE, ewWaitUntilTerminated, Code);
end;
