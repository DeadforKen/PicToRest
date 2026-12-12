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
UninstallDisplayName={#MyAppName} {#MyAppVersion}
ChangesAssociations=yes
CloseApplications=yes
RestartApplications=no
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

[Run]
Filename: "{app}\{#MyAppExeName}"; Description: "{cm:LaunchProgram,{#StringChange(MyAppName, '&', '&&')}}"; Flags: nowait postinstall skipifsilent

[Code]
const
  AssocExtensions: array[0..23] of String = (
    '.jpg', '.jpeg', '.jpe', '.jfif', '.png', '.apng', '.webp', '.gif',
    '.tif', '.tiff', '.bmp', '.avif', '.heif', '.heic', '.dng', '.cr2',
    '.cr3', '.nef', '.arw', '.orf', '.rw2', '.raf', '.pef', '.srw');

procedure RegisterAssociations();
var
  Index: Integer;
  ProgId: String;
  Executable: String;
begin
  Executable := ExpandConstant('{app}\{#MyAppExeName}');
  RegWriteStringValue(HKCU, 'Software\PicToRest\Capabilities', 'ApplicationName', '{#MyAppName}');
  RegWriteStringValue(HKCU, 'Software\PicToRest\Capabilities', 'ApplicationDescription',
    'Visor de fotos minimalista');
  for Index := Low(AssocExtensions) to High(AssocExtensions) do
  begin
    ProgId := 'PicToRest' + AssocExtensions[Index];
    RegWriteStringValue(HKCU, 'Software\Classes\' + ProgId, '', 'Foto ' + AssocExtensions[Index]);
    RegWriteStringValue(HKCU, 'Software\Classes\' + ProgId + '\DefaultIcon', '',
      '"' + Executable + '",0');
    RegWriteStringValue(HKCU, 'Software\Classes\' + ProgId + '\shell\open\command', '',
      '"' + Executable + '" "%1"');
    RegWriteStringValue(HKCU, 'Software\PicToRest\Capabilities\FileAssociations',
      AssocExtensions[Index], ProgId);
  end;
  RegWriteStringValue(HKCU, 'Software\RegisteredApplications', '{#MyAppName}',
    'Software\PicToRest\Capabilities');
end;

procedure UnregisterAssociations();
var
  Index: Integer;
begin
  for Index := Low(AssocExtensions) to High(AssocExtensions) do
  begin
    RegDeleteKeyIncludingSubkeys(HKCU, 'Software\Classes\PicToRest' + AssocExtensions[Index]);
    RegDeleteValue(HKCU, 'Software\PicToRest\Capabilities\FileAssociations',
      AssocExtensions[Index]);
  end;
  RegDeleteValue(HKCU, 'Software\RegisteredApplications', '{#MyAppName}');
  RegDeleteKeyIncludingSubkeys(HKCU, 'Software\PicToRest');
end;

procedure CurStepChanged(CurStep: TSetupStep);
begin
  if (CurStep = ssPostInstall) and WizardIsTaskSelected('associate') then
    RegisterAssociations();
end;

procedure CurUninstallStepChanged(CurUninstallStep: TUninstallStep);
begin
  if CurUninstallStep = usPostUninstall then
    UnregisterAssociations();
end;
