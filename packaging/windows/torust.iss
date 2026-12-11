; torust Windows installer (Inno Setup 6).
;
;   iscc /DAppVersion=0.3.0 /DSrc=C:\path\to\exes /O<outdir> packaging\windows\torust.iss
;
; Src holds torust-gui.exe and torust.exe. Installs per user by default
; (no admin prompt, %LOCALAPPDATA%\Programs\torust); the first page offers
; an all-users install for admins. The link registration mirrors the
; desktop app's Integration page (gui/src/links.rs), so both agree.

#ifndef AppVersion
  #error Pass /DAppVersion=x.y.z
#endif
#ifndef Src
  #error Pass /DSrc=<folder with torust-gui.exe and torust.exe>
#endif

#define Gui "torust-gui.exe"

[Setup]
AppId={{6F1D2C3A-8B7E-4F5A-9C21-7D3E0B9A4C55}
AppName=torust
AppVersion={#AppVersion}
AppVerName=torust {#AppVersion}
AppPublisher=torust
AppPublisherURL=https://github.com/mhdibrahimcn/torust
AppSupportURL=https://github.com/mhdibrahimcn/torust/issues
AppUpdatesURL=https://github.com/mhdibrahimcn/torust/releases
DefaultDirName={autopf}\torust
DisableProgramGroupPage=yes
PrivilegesRequired=lowest
PrivilegesRequiredOverridesAllowed=dialog
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
OutputBaseFilename=torust-setup-{#AppVersion}-x64
SetupIconFile=torust.ico
UninstallDisplayIcon={app}\torust.ico
UninstallDisplayName=torust
WizardStyle=modern
Compression=lzma2/ultra64
SolidCompression=yes
ChangesEnvironment=yes
ChangesAssociations=yes
CloseApplications=yes
RestartApplications=no

[Tasks]
Name: "desktopicon"; Description: "Create a &desktop shortcut"; Flags: unchecked
Name: "path"; Description: "Add &torust to PATH (use torust.exe from any terminal)"
Name: "links"; Description: "Open &magnet links and .torrent files with torust"

[Files]
Source: "{#Src}\{#Gui}"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#Src}\torust.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "torust.ico"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\..\LICENSE"; DestDir: "{app}"; DestName: "LICENSE.txt"; Flags: ignoreversion
Source: "..\..\README.md"; DestDir: "{app}"; Flags: ignoreversion

[Icons]
; AppUserModelID: notifications (toasts) show as torust and a click opens it.
Name: "{autoprograms}\torust"; Filename: "{app}\{#Gui}"; IconFilename: "{app}\torust.ico"; Comment: "Torrents and direct downloads"; AppUserModelID: "dev.mhdibrahimcn.torust"
Name: "{autodesktop}\torust"; Filename: "{app}\{#Gui}"; IconFilename: "{app}\torust.ico"; Tasks: desktopicon

[Registry]
; torust:// is torust's own scheme: always.
Root: HKA; Subkey: "Software\Classes\torust"; ValueType: string; ValueData: "URL:torust"; Flags: uninsdeletekey
Root: HKA; Subkey: "Software\Classes\torust"; ValueType: string; ValueName: "URL Protocol"; ValueData: ""
Root: HKA; Subkey: "Software\Classes\torust\DefaultIcon"; ValueType: string; ValueData: "{app}\torust.ico"
Root: HKA; Subkey: "Software\Classes\torust\shell\open\command"; ValueType: string; ValueData: """{app}\{#Gui}"" ""%1"""
; magnet: is shared with other torrent apps. Taken only with the task, and
; given back on uninstall only while it still points at torust ([Code]).
Root: HKA; Subkey: "Software\Classes\magnet"; ValueType: string; ValueData: "URL:magnet"; Tasks: links
Root: HKA; Subkey: "Software\Classes\magnet"; ValueType: string; ValueName: "URL Protocol"; ValueData: ""; Tasks: links
Root: HKA; Subkey: "Software\Classes\magnet\DefaultIcon"; ValueType: string; ValueData: "{app}\torust.ico"; Tasks: links
Root: HKA; Subkey: "Software\Classes\magnet\shell\open\command"; ValueType: string; ValueData: """{app}\{#Gui}"" ""%1"""; Tasks: links
Root: HKA; Subkey: "Software\Classes\torust.torrent"; ValueType: string; ValueData: "BitTorrent file"; Flags: uninsdeletekey; Tasks: links
Root: HKA; Subkey: "Software\Classes\torust.torrent\DefaultIcon"; ValueType: string; ValueData: "{app}\torust.ico"; Tasks: links
Root: HKA; Subkey: "Software\Classes\torust.torrent\shell\open\command"; ValueType: string; ValueData: """{app}\{#Gui}"" ""%1"""; Tasks: links
Root: HKA; Subkey: "Software\Classes\.torrent\OpenWithProgids"; ValueType: string; ValueName: "torust.torrent"; ValueData: ""; Flags: uninsdeletevalue; Tasks: links
; Default apps (Settings > Apps > Default apps lists torust).
Root: HKA; Subkey: "Software\torust"; Flags: uninsdeletekeyifempty
Root: HKA; Subkey: "Software\torust\Capabilities"; ValueType: string; ValueName: "ApplicationName"; ValueData: "torust"; Flags: uninsdeletekey; Tasks: links
Root: HKA; Subkey: "Software\torust\Capabilities"; ValueType: string; ValueName: "ApplicationDescription"; ValueData: "Torrents and direct downloads"; Tasks: links
Root: HKA; Subkey: "Software\torust\Capabilities\URLAssociations"; ValueType: string; ValueName: "magnet"; ValueData: "magnet"; Tasks: links
Root: HKA; Subkey: "Software\torust\Capabilities\URLAssociations"; ValueType: string; ValueName: "torust"; ValueData: "torust"; Tasks: links
Root: HKA; Subkey: "Software\torust\Capabilities\FileAssociations"; ValueType: string; ValueName: ".torrent"; ValueData: "torust.torrent"; Tasks: links
Root: HKA; Subkey: "Software\RegisteredApplications"; ValueType: string; ValueName: "torust"; ValueData: "Software\torust\Capabilities"; Flags: uninsdeletevalue; Tasks: links

[Run]
Filename: "{app}\{#Gui}"; Description: "Launch torust"; Flags: postinstall nowait skipifsilent

[Code]
// PATH: the user's own (HKCU\Environment) for a per-user install, the
// machine's for an all-users one. Added with the "path" task, removed on
// uninstall.

function EnvRoot: Integer;
begin
  if IsAdminInstallMode then Result := HKEY_LOCAL_MACHINE else Result := HKEY_CURRENT_USER;
end;

function EnvKey: String;
begin
  if IsAdminInstallMode then
    Result := 'SYSTEM\CurrentControlSet\Control\Session Manager\Environment'
  else
    Result := 'Environment';
end;

// Position of Dir in the ';'-separated Path (case-insensitive), 0 if absent.
function PathPos(const Path, Dir: String): Integer;
begin
  Result := Pos(';' + Uppercase(Dir) + ';', ';' + Uppercase(Path) + ';');
end;

procedure AddToPath(const Dir: String);
var
  Path: String;
begin
  if not RegQueryStringValue(EnvRoot, EnvKey, 'Path', Path) then Path := '';
  if PathPos(Path, Dir) > 0 then Exit;
  if (Path <> '') and (Copy(Path, Length(Path), 1) <> ';') then Path := Path + ';';
  RegWriteExpandStringValue(EnvRoot, EnvKey, 'Path', Path + Dir);
end;

procedure RemoveFromPath(const Dir: String);
var
  Path: String;
  P: Integer;
begin
  if not RegQueryStringValue(EnvRoot, EnvKey, 'Path', Path) then Exit;
  P := PathPos(Path, Dir);
  if P = 0 then Exit;
  // P is where ';Dir;' starts in ';' + Path + ';': drop ';Dir' there, then
  // the added separators at both ends.
  Path := ';' + Path + ';';
  Delete(Path, P, Length(Dir) + 1);
  Path := Copy(Path, 2, Length(Path) - 2);
  RegWriteExpandStringValue(EnvRoot, EnvKey, 'Path', Path);
end;

procedure CurStepChanged(CurStep: TSetupStep);
begin
  if (CurStep = ssPostInstall) and WizardIsTaskSelected('path') then
    AddToPath(ExpandConstant('{app}'));
end;

procedure CurUninstallStepChanged(CurUninstallStep: TUninstallStep);
var
  Cmd: String;
begin
  if CurUninstallStep <> usUninstall then Exit;
  RemoveFromPath(ExpandConstant('{app}'));
  // Give magnet: back only if torust still owns it.
  if RegQueryStringValue(HKA, 'Software\Classes\magnet\shell\open\command', '', Cmd) and
     (Pos(Uppercase(ExpandConstant('{app}\{#Gui}')), Uppercase(Cmd)) > 0) then
    RegDeleteKeyIncludingSubkeys(HKA, 'Software\Classes\magnet');
end;
