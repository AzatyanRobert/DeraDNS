; DeraDNS 2.1.0 — native Rust build.
; Build with Inno Setup 6.7.4 (ISCC.exe installer\DeraDNS.iss) after `cargo build --release`.

#define AppName "DeraDNS"
#define AppVersion "2.1.0"
#define AppId "{{8A7802EE-0842-4112-806E-E94C80B411D5}"

[Setup]
AppName={#AppName}
AppVerName={#AppName} {#AppVersion}
AppId={#AppId}
AppVersion={#AppVersion}
AppPublisher=DeraDNS
DefaultDirName={autopf}\DeraDNS
OutputDir=..\dist
OutputBaseFilename=DeraDNS_Setup_{#AppVersion}_Rust
UninstallDisplayIcon={app}\DeraDNS.exe
UninstallDisplayName={#AppName}
Compression=lzma2/max
SolidCompression=yes
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
DisableDirPage=auto
DisableProgramGroupPage=yes
ShowLanguageDialog=no
WizardStyle=modern
SetupIconFile=..\assets\app.ico
VersionInfoVersion=2.1.0.0
VersionInfoProductName=DeraDNS
VersionInfoDescription=DeraDNS 2.1.0 — нативная версия на Rust
VersionInfoCompany=DeraDNS
CloseApplications=yes
RestartApplications=no

[Languages]
Name: "russian"; MessagesFile: "compiler:Languages\Russian.isl"

[Files]
Source: "..\dist\app\DeraDNS.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\assets\app.ico"; DestDir: "{app}\Assets"; Flags: ignoreversion
Source: "..\assets\app.png"; DestDir: "{app}\Assets"; Flags: ignoreversion

[Run]
Filename: "{app}\DeraDNS.exe"; Description: "Запустить DeraDNS"; Flags: shellexec postinstall skipifsilent runasoriginaluser nowait

[UninstallRun]
Filename: "{app}\DeraDNS.exe"; Parameters: "--uninstall"; RunOnceId: "Cleanup"; Flags: waituntilterminated runhidden

[Icons]
Name: "{autoprograms}\DeraDNS"; Filename: "{app}\DeraDNS.exe"
Name: "{autodesktop}\DeraDNS"; Filename: "{app}\DeraDNS.exe"; Tasks: desktopicon

[Tasks]
Name: "desktopicon"; Description: "Создать ярлык DeraDNS на рабочем столе"; Flags: unchecked

[Code]
function OpenEvent(Access: Cardinal; Inherit: Boolean; Name: String): THandle;
  external 'OpenEventW@kernel32.dll stdcall';
function SetEvent(Event: THandle): Boolean;
  external 'SetEvent@kernel32.dll stdcall';
function CloseHandle(Handle: THandle): Boolean;
  external 'CloseHandle@kernel32.dll stdcall';

function StopApp(): Boolean;
var
  Event: THandle;
  Attempt: Integer;
begin
  Result := not CheckForMutexes('Local\DeraDNS.Single');
  if Result then Exit;
  Event := OpenEvent(2, False, 'Local\DeraDNS.Exit');
  if Event = 0 then Exit;
  SetEvent(Event);
  CloseHandle(Event);
  for Attempt := 1 to 600 do begin
    Sleep(200);
    Result := not CheckForMutexes('Local\DeraDNS.Single');
    if Result then Exit;
  end;
end;

function PrepareToInstall(var NeedsRestart: Boolean): String;
begin
  Result := '';
  if not StopApp() then
    Result := 'Закройте DeraDNS через меню в трее и повторите установку.';
end;

function InitializeUninstall(): Boolean;
begin
  Result := StopApp();
  if not Result then
    MsgBox('Закройте DeraDNS через меню в трее и повторите удаление.', mbError, MB_OK);
end;
