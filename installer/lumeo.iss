; Installer for one user, no administrator rights needed.
; ISCC /DVersion=1.2.3 /DSource=folder /DIcon=file.ico installer\lumeo.iss

[Setup]
; the updater writes the new version under the same key, see platform/windows.rs
AppId={{6B0C6E5B-6E0A-4E0B-9C57-1F6E5D0B7A41}
AppName=Lumeo
AppVersion={#Version}
AppPublisher=LeoThe1st
AppPublisherURL=https://github.com/LeoThe1st/lumeo
UninstallDisplayName=Lumeo {#Version}
UninstallDisplayIcon={app}\lumeo.exe
VersionInfoVersion={#Version}
DefaultDirName={localappdata}\Programs\Lumeo
DisableProgramGroupPage=yes
DisableDirPage=auto
PrivilegesRequired=lowest
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
MinVersion=10.0
; created by the program: asks to close it first
AppMutex=LumeoRunning
Compression=lzma2/max
SolidCompression=yes
WizardStyle=modern
SetupIconFile={#Icon}
OutputDir=.
OutputBaseFilename=lumeo-windows-x64-setup

[Languages]
Name: "en"; MessagesFile: "compiler:Default.isl"
Name: "ru"; MessagesFile: "compiler:Languages\Russian.isl"

[CustomMessages]
en.Associate=Offer Lumeo in "Open with" for photos, videos and music
ru.Associate=Предлагать Lumeo в меню «Открыть с помощью» для фото, видео и музыки

[Tasks]
Name: "desktopicon"; Description: "{cm:CreateDesktopIcon}"; Flags: unchecked
Name: "associate"; Description: "{cm:Associate}"

[Files]
Source: "{#Source}\*"; DestDir: "{app}"; Flags: ignoreversion recursesubdirs

[Icons]
Name: "{autoprograms}\Lumeo"; Filename: "{app}\lumeo.exe"
Name: "{autodesktop}\Lumeo"; Filename: "{app}\lumeo.exe"; Tasks: desktopicon

[Run]
Filename: "{app}\lumeo.exe"; Parameters: "--register"; Flags: runhidden; Tasks: associate
Filename: "{app}\lumeo.exe"; Description: "{cm:LaunchProgram,Lumeo}"; Flags: nowait postinstall skipifsilent

[UninstallRun]
Filename: "{app}\lumeo.exe"; Parameters: "--unregister"; Flags: runhidden; RunOnceId: "unregister"

[UninstallDelete]
; left behind if an update was interrupted
Type: filesandordirs; Name: "{app}\.lumeo-update"
Type: dirifempty; Name: "{app}"
