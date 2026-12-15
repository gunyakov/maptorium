; Maptorium's Windows installer, built by packaging/build-windows.sh with
; Inno Setup 6. It gets: Version, Source (the folder with the exe and the
; installed files: maps, styles, fonts, public_html), OutputName, OutputDir.
; The server finds those files next to its exe. Settings, the user's own
; maps and the tile cache stay in %APPDATA%\Maptorium when it is uninstalled.

#define Exe "maptorium.exe"

[Setup]
AppId={{4B7D6016-1177-4A3E-9C98-AD3ECB5248EC}
AppName=Maptorium
AppVersion={#Version}
AppVerName=Maptorium {#Version}
AppPublisher=Gunyakov
AppPublisherURL=https://github.com/gunyakov/maptorium
AppSupportURL=https://github.com/gunyakov/maptorium/issues
AppUpdatesURL=https://github.com/gunyakov/maptorium/releases
DefaultDirName={autopf}\Maptorium
DisableProgramGroupPage=yes
LicenseFile={#Source}\LICENSE
; For this user without asking for administrator rights, or for all users.
PrivilegesRequired=lowest
PrivilegesRequiredOverridesAllowed=dialog
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
MinVersion=10.0
; The server runs in the tray: close it before files are replaced or removed.
CloseApplications=force
RestartApplications=no
SetupIconFile=..\..\assets\icon.ico
UninstallDisplayIcon={app}\{#Exe}
UninstallDisplayName=Maptorium
WizardStyle=modern
Compression=lzma2/max
SolidCompression=yes
OutputDir={#OutputDir}
OutputBaseFilename={#OutputName}

[Languages]
Name: "en"; MessagesFile: "compiler:Default.isl"
Name: "ru"; MessagesFile: "compiler:Languages\Russian.isl"
Name: "uk"; MessagesFile: "compiler:Languages\Ukrainian.isl"

[Tasks]
Name: "autostart"; Description: "Start with Windows"
Name: "desktopicon"; Description: "{cm:CreateDesktopIcon}"; GroupDescription: "{cm:AdditionalIcons}"; Flags: unchecked

[InstallDelete]
; An update brings the whole set again: scripts, styles or UI files that
; were dropped must not linger from the old version.
Type: filesandordirs; Name: "{app}\maps"
Type: filesandordirs; Name: "{app}\styles"
Type: filesandordirs; Name: "{app}\fonts"
Type: filesandordirs; Name: "{app}\public_html"

[Files]
Source: "{#Source}\*"; DestDir: "{app}"; Flags: ignoreversion recursesubdirs

[Icons]
Name: "{autoprograms}\Maptorium"; Filename: "{app}\{#Exe}"
Name: "{autodesktop}\Maptorium"; Filename: "{app}\{#Exe}"; Tasks: desktopicon

[Registry]
Root: HKCU; Subkey: "Software\Microsoft\Windows\CurrentVersion\Run"; ValueType: string; ValueName: "Maptorium"; ValueData: """{app}\{#Exe}"""; Flags: uninsdeletevalue; Tasks: autostart

[Run]
Filename: "{app}\{#Exe}"; Description: "{cm:LaunchProgram,Maptorium}"; Flags: nowait postinstall skipifsilent

[UninstallRun]
; The tray process holds the exe open; stop it so the folder can go.
Filename: "{sys}\taskkill.exe"; Parameters: "/F /IM {#Exe}"; Flags: runhidden; RunOnceId: "StopMaptorium"
