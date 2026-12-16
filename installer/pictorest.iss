; Inno Setup 6 script for PicToRest.
; Build: ISCC.exe installer\pictorest.iss
; Optional: ISCC.exe /DMyAppVersion=1.2.3 installer\pictorest.iss

#ifndef MyAppVersion
  #define MyAppVersion "0.1.0"
#endif

#define MyAppName "PicToRest"
#define MyAppPublisher "PicToRest"
#define MyAppExeName "pictorest.exe"
#define MyAppDescription "Visor de fotos minimalista para Windows"

[Setup]
AppId={{7C3E2B54-9A1D-4F6E-8B2C-5D4A1E9F0C31}
AppName={#MyAppName}
AppVersion={#MyAppVersion}
AppVerName={#MyAppName} {#MyAppVersion}
AppPublisher={#MyAppPublisher}
AppPublisherURL=https://github.com/pictorest/pictorest
AppSupportURL=https://github.com/pictorest/pictorest/issues
AppUpdatesURL=https://github.com/pictorest/pictorest/releases
AppComments={#MyAppDescription}
DefaultDirName={autopf}\{#MyAppName}
DefaultGroupName={#MyAppName}
DisableProgramGroupPage=yes
DisableWelcomePage=no
OutputDir=..\dist
OutputBaseFilename=PicToRest-{#MyAppVersion}-setup
SetupIconFile=..\assets\icon.ico
UninstallDisplayIcon={app}\{#MyAppExeName}
UninstallDisplayName={#MyAppName} {#MyAppVersion}
LicenseFile=..\LICENSE
ChangesAssociations=yes
CloseApplications=yes
CloseApplicationsFilter={#MyAppExeName}
RestartApplications=no
Compression=lzma2/ultra64
SolidCompression=yes
WizardStyle=modern
WizardResizable=no
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
PrivilegesRequired=lowest
PrivilegesRequiredOverridesAllowed=dialog
UsePreviousAppDir=yes
ShowLanguageDialog=auto
SetupLogging=yes
MinVersion=10.0

[Languages]
Name: "spanish"; MessagesFile: "compiler:Languages\Spanish.isl"
Name: "english"; MessagesFile: "compiler:Default.isl"

[Tasks]
Name: "desktopicon"; Description: "{cm:CreateDesktopIcon}"; GroupDescription: "{cm:AdditionalIcons}"; Flags: unchecked
Name: "associate"; Description: "Abrir fotos con PicToRest"; GroupDescription: "Integracion con Windows"; Flags: unchecked

[Files]
Source: "..\target\release\{#MyAppExeName}"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\LICENSE"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\README.md"; DestDir: "{app}"; Flags: ignoreversion isreadme

[Icons]
Name: "{autoprograms}\{#MyAppName}"; Filename: "{app}\{#MyAppExeName}"
Name: "{autoprograms}\Desinstalar {#MyAppName}"; Filename: "{uninstallexe}"
Name: "{autodesktop}\{#MyAppName}"; Filename: "{app}\{#MyAppExeName}"; Tasks: desktopicon

[Run]
Filename: "{app}\{#MyAppExeName}"; Description: "{cm:LaunchProgram,{#StringChange(MyAppName, '&', '&&')}}"; Flags: nowait postinstall skipifsilent

[Code]
function AssocExtensionCount: Integer;
begin
  Result := 32;
end;

function AssocExtension(Index: Integer): String;
begin
  Result := '';
  case Index of
    0: Result := '.jpg';
    1: Result := '.jpeg';
    2: Result := '.jpe';
    3: Result := '.jfif';
    4: Result := '.png';
    5: Result := '.apng';
    6: Result := '.webp';
    7: Result := '.gif';
    8: Result := '.tif';
    9: Result := '.tiff';
    10: Result := '.bmp';
    11: Result := '.avif';
    12: Result := '.heif';
    13: Result := '.heic';
    14: Result := '.dng';
    15: Result := '.cr2';
    16: Result := '.cr3';
    17: Result := '.nef';
    18: Result := '.arw';
    19: Result := '.orf';
    20: Result := '.rw2';
    21: Result := '.raf';
    22: Result := '.pef';
    23: Result := '.srw';
    24: Result := '.ico';
    25: Result := '.tga';
    26: Result := '.qoi';
    27: Result := '.pnm';
    28: Result := '.pbm';
    29: Result := '.pgm';
    30: Result := '.ppm';
    31: Result := '.hdr';
  end;
end;

procedure RegisterAssociations();
var
  Index: Integer;
  Extension: String;
  ProgId: String;
  Executable: String;
begin
  Executable := ExpandConstant('{app}\{#MyAppExeName}');
  RegWriteStringValue(HKCU, 'Software\PicToRest\Capabilities', 'ApplicationName', '{#MyAppName}');
  RegWriteStringValue(HKCU, 'Software\PicToRest\Capabilities', 'ApplicationDescription',
    '{#MyAppDescription}');
  for Index := 0 to AssocExtensionCount - 1 do
  begin
    Extension := AssocExtension(Index);
    ProgId := 'PicToRest' + Extension;
    RegWriteStringValue(HKCU, 'Software\Classes\' + ProgId, '', 'Foto ' + Extension);
    RegWriteStringValue(HKCU, 'Software\Classes\' + ProgId + '\DefaultIcon', '',
      '"' + Executable + '",0');
    RegWriteStringValue(HKCU, 'Software\Classes\' + ProgId + '\shell\open\command', '',
      '"' + Executable + '" "%1"');
    RegWriteStringValue(HKCU, 'Software\PicToRest\Capabilities\FileAssociations',
      Extension, ProgId);
  end;
  RegWriteStringValue(HKCU, 'Software\RegisteredApplications', '{#MyAppName}',
    'Software\PicToRest\Capabilities');
end;

procedure UnregisterAssociations();
var
  Index: Integer;
  Extension: String;
begin
  for Index := 0 to AssocExtensionCount - 1 do
  begin
    Extension := AssocExtension(Index);
    RegDeleteKeyIncludingSubkeys(HKCU, 'Software\Classes\PicToRest' + Extension);
    RegDeleteValue(HKCU, 'Software\PicToRest\Capabilities\FileAssociations',
      Extension);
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
