; Inno Setup script for PicToRest.
; Build: ISCC.exe installer\pictorest.iss
; Optional: ISCC.exe /DMyAppVersion=1.2.3 installer\pictorest.iss

#ifndef MyAppVersion
  #define MyAppVersion "0.1.0"
#endif

#define MyAppName "PicToRest"
#define MyAppPublisher "PicToRest"
#define MyAppExeName "pictorest.exe"

[Setup]
AppId={{7C3E2B54-9A1D-4F6E-8B2C-5D4A1E9F0C31}
AppName={#MyAppName}
AppVersion={#MyAppVersion}
AppPublisher={#MyAppPublisher}
AppVerName={#MyAppName} {#MyAppVersion}
DefaultDirName={autopf}\{#MyAppName}
DefaultGroupName={#MyAppName}
DisableProgramGroupPage=yes
OutputDir=..\dist
OutputBaseFilename=PicToRest-{#MyAppVersion}-setup
SetupIconFile=..\assets\icon.ico
UninstallDisplayIcon={app}\{#MyAppExeName}
Compression=lzma2
SolidCompression=yes
WizardStyle=modern
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
PrivilegesRequired=lowest
PrivilegesRequiredOverridesAllowed=dialog
MinVersion=10.0
LicenseFile=..\LICENSE

[Languages]
Name: "spanish"; MessagesFile: "compiler:Languages\Spanish.isl"
Name: "english"; MessagesFile: "compiler:Default.isl"

[Tasks]
Name: "desktopicon"; Description: "{cm:CreateDesktopIcon}"; GroupDescription: "{cm:AdditionalIcons}"; Flags: unchecked
Name: "associate"; Description: "Abrir fotos con PicToRest"; GroupDescription: "Integracion con Windows"; Flags: unchecked

[Files]
Source: "..\target\release\{#MyAppExeName}"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\LICENSE"; DestDir: "{app}"; Flags: ignoreversion

[Icons]
Name: "{autoprograms}\{#MyAppName}"; Filename: "{app}\{#MyAppExeName}"
Name: "{autodesktop}\{#MyAppName}"; Filename: "{app}\{#MyAppExeName}"; Tasks: desktopicon

[Registry]
; Windows "Default apps" entry.
Root: HKCU; Subkey: "Software\PicToRest\Capabilities"; ValueType: string; ValueName: "ApplicationName"; ValueData: "{#MyAppName}"; Flags: uninsdeletekey
Root: HKCU; Subkey: "Software\PicToRest\Capabilities"; ValueType: string; ValueName: "ApplicationDescription"; ValueData: "Visor de fotos minimalista"
Root: HKCU; Subkey: "Software\RegisteredApplications"; ValueType: string; ValueName: "{#MyAppName}"; ValueData: "Software\PicToRest\Capabilities"; Tasks: associate; Flags: uninsdeletevalue

; ProgIDs and file associations, only when the user asks for them.
Root: HKCU; Subkey: "Software\Classes\PicToRest.jpg"; ValueType: string; ValueName: ""; ValueData: "Foto JPEG"; Tasks: associate; Flags: uninsdeletekey
Root: HKCU; Subkey: "Software\Classes\PicToRest.jpg\DefaultIcon"; ValueType: string; ValueName: ""; ValueData: "{app}\{#MyAppExeName},0"; Tasks: associate
Root: HKCU; Subkey: "Software\Classes\PicToRest.jpg\shell\open\command"; ValueType: string; ValueName: ""; ValueData: """{app}\{#MyAppExeName}"" ""%1"""; Tasks: associate
Root: HKCU; Subkey: "Software\PicToRest\Capabilities\FileAssociations"; ValueType: string; ValueName: ".jpg"; ValueData: "PicToRest.jpg"; Tasks: associate

Root: HKCU; Subkey: "Software\Classes\PicToRest.jpeg"; ValueType: string; ValueName: ""; ValueData: "Foto JPEG"; Tasks: associate; Flags: uninsdeletekey
Root: HKCU; Subkey: "Software\Classes\PicToRest.jpeg\DefaultIcon"; ValueType: string; ValueName: ""; ValueData: "{app}\{#MyAppExeName},0"; Tasks: associate
Root: HKCU; Subkey: "Software\Classes\PicToRest.jpeg\shell\open\command"; ValueType: string; ValueName: ""; ValueData: """{app}\{#MyAppExeName}"" ""%1"""; Tasks: associate
Root: HKCU; Subkey: "Software\PicToRest\Capabilities\FileAssociations"; ValueType: string; ValueName: ".jpeg"; ValueData: "PicToRest.jpeg"; Tasks: associate

Root: HKCU; Subkey: "Software\Classes\PicToRest.png"; ValueType: string; ValueName: ""; ValueData: "Imagen PNG"; Tasks: associate; Flags: uninsdeletekey
Root: HKCU; Subkey: "Software\Classes\PicToRest.png\DefaultIcon"; ValueType: string; ValueName: ""; ValueData: "{app}\{#MyAppExeName},0"; Tasks: associate
Root: HKCU; Subkey: "Software\Classes\PicToRest.png\shell\open\command"; ValueType: string; ValueName: ""; ValueData: """{app}\{#MyAppExeName}"" ""%1"""; Tasks: associate
Root: HKCU; Subkey: "Software\PicToRest\Capabilities\FileAssociations"; ValueType: string; ValueName: ".png"; ValueData: "PicToRest.png"; Tasks: associate

Root: HKCU; Subkey: "Software\Classes\PicToRest.webp"; ValueType: string; ValueName: ""; ValueData: "Imagen WebP"; Tasks: associate; Flags: uninsdeletekey
Root: HKCU; Subkey: "Software\Classes\PicToRest.webp\DefaultIcon"; ValueType: string; ValueName: ""; ValueData: "{app}\{#MyAppExeName},0"; Tasks: associate
Root: HKCU; Subkey: "Software\Classes\PicToRest.webp\shell\open\command"; ValueType: string; ValueName: ""; ValueData: """{app}\{#MyAppExeName}"" ""%1"""; Tasks: associate
Root: HKCU; Subkey: "Software\PicToRest\Capabilities\FileAssociations"; ValueType: string; ValueName: ".webp"; ValueData: "PicToRest.webp"; Tasks: associate

Root: HKCU; Subkey: "Software\Classes\PicToRest.gif"; ValueType: string; ValueName: ""; ValueData: "Imagen GIF"; Tasks: associate; Flags: uninsdeletekey
Root: HKCU; Subkey: "Software\Classes\PicToRest.gif\DefaultIcon"; ValueType: string; ValueName: ""; ValueData: "{app}\{#MyAppExeName},0"; Tasks: associate
Root: HKCU; Subkey: "Software\Classes\PicToRest.gif\shell\open\command"; ValueType: string; ValueName: ""; ValueData: """{app}\{#MyAppExeName}"" ""%1"""; Tasks: associate
Root: HKCU; Subkey: "Software\PicToRest\Capabilities\FileAssociations"; ValueType: string; ValueName: ".gif"; ValueData: "PicToRest.gif"; Tasks: associate

Root: HKCU; Subkey: "Software\Classes\PicToRest.bmp"; ValueType: string; ValueName: ""; ValueData: "Imagen BMP"; Tasks: associate; Flags: uninsdeletekey
Root: HKCU; Subkey: "Software\Classes\PicToRest.bmp\DefaultIcon"; ValueType: string; ValueName: ""; ValueData: "{app}\{#MyAppExeName},0"; Tasks: associate
Root: HKCU; Subkey: "Software\Classes\PicToRest.bmp\shell\open\command"; ValueType: string; ValueName: ""; ValueData: """{app}\{#MyAppExeName}"" ""%1"""; Tasks: associate
Root: HKCU; Subkey: "Software\PicToRest\Capabilities\FileAssociations"; ValueType: string; ValueName: ".bmp"; ValueData: "PicToRest.bmp"; Tasks: associate

Root: HKCU; Subkey: "Software\Classes\PicToRest.tif"; ValueType: string; ValueName: ""; ValueData: "Imagen TIFF"; Tasks: associate; Flags: uninsdeletekey
Root: HKCU; Subkey: "Software\Classes\PicToRest.tif\DefaultIcon"; ValueType: string; ValueName: ""; ValueData: "{app}\{#MyAppExeName},0"; Tasks: associate
Root: HKCU; Subkey: "Software\Classes\PicToRest.tif\shell\open\command"; ValueType: string; ValueName: ""; ValueData: """{app}\{#MyAppExeName}"" ""%1"""; Tasks: associate
Root: HKCU; Subkey: "Software\PicToRest\Capabilities\FileAssociations"; ValueType: string; ValueName: ".tif"; ValueData: "PicToRest.tif"; Tasks: associate

Root: HKCU; Subkey: "Software\Classes\PicToRest.tiff"; ValueType: string; ValueName: ""; ValueData: "Imagen TIFF"; Tasks: associate; Flags: uninsdeletekey
Root: HKCU; Subkey: "Software\Classes\PicToRest.tiff\DefaultIcon"; ValueType: string; ValueName: ""; ValueData: "{app}\{#MyAppExeName},0"; Tasks: associate
Root: HKCU; Subkey: "Software\Classes\PicToRest.tiff\shell\open\command"; ValueType: string; ValueName: ""; ValueData: """{app}\{#MyAppExeName}"" ""%1"""; Tasks: associate
Root: HKCU; Subkey: "Software\PicToRest\Capabilities\FileAssociations"; ValueType: string; ValueName: ".tiff"; ValueData: "PicToRest.tiff"; Tasks: associate

[Run]
Filename: "{app}\{#MyAppExeName}"; Description: "{cm:LaunchProgram,{#StringChange(MyAppName, '&', '&&')}}"; Flags: nowait postinstall skipifsilent
