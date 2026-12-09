; SPDX-License-Identifier: GPL-3.0-only
; The Windows installer: a per-user install (no administrator rights) of the bundle that tools/package-windows.sh
; zips and CI expands into build\yap-windows-x64. Build it with
;   iscc /DVersion=0.1.0 /DSource=build\yap-windows-x64 /DOutput=build packaging\windows\yap.iss
; Paths given on the command line are relative to this script's folder unless absolute.

#ifndef Version
  #define Version "0.0.0"
#endif
#ifndef Source
  #define Source "..\..\build\yap-windows-x64"
#endif
#ifndef Output
  #define Output "..\..\build"
#endif

[Setup]
; Never change the AppId: upgrades and the uninstaller find earlier installs by it.
AppId={{B6D3F1A2-5C47-4E8B-9A1D-3F2E7C9B0D45}
AppName=yap
AppVersion={#Version}
AppPublisher=yap
AppPublisherURL=https://github.com/binpas/yap
AppSupportURL=https://github.com/binpas/yap/issues
DefaultDirName={autopf}\yap
DisableProgramGroupPage=yes
PrivilegesRequired=lowest
; Inno's dialog override also permits explicit /CURRENTUSER and /ALLUSERS.
PrivilegesRequiredOverridesAllowed=dialog
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
LicenseFile={#Source}\licenses\yap-GPL-3.0.txt
SetupIconFile=..\yap.ico
UninstallDisplayIcon={app}\yap.exe
OutputDir={#Output}
OutputBaseFilename=yap-{#Version}-windows-x64-setup
Compression=lzma2/max
SolidCompression=yes
WizardStyle=modern

[Tasks]
Name: desktopicon; Description: "{cm:CreateDesktopIcon}"; GroupDescription: "{cm:AdditionalIcons}"; Flags: unchecked

[Files]
Source: "{#Source}\*"; DestDir: "{app}"; Flags: recursesubdirs createallsubdirs ignoreversion

[Icons]
Name: "{autoprograms}\yap"; Filename: "{app}\yap.exe"
Name: "{autodesktop}\yap"; Filename: "{app}\yap.exe"; Tasks: desktopicon

[Run]
Filename: "{app}\yap.exe"; Description: "{cm:LaunchProgram,yap}"; Flags: nowait postinstall skipifsilent
; A silent update requests /RELAUNCH=1. Ordinary installs keep the checkbox above.
Filename: "{app}\yap.exe"; WorkingDir: "{app}"; Flags: nowait runasoriginaluser; Check: Relaunching

[Code]
function Relaunching: Boolean;
begin
  Result := WizardSilent and (ExpandConstant('{param:relaunch|0}') = '1');
end;
