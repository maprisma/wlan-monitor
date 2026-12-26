#ifndef AppVersion
  #error "AppVersion must be defined (pass /DAppVersion=x.y.z)"
#endif
#ifndef SourceDir
  #define SourceDir "..\..\windows_stage"
#endif
#ifndef OutputDir
  #define OutputDir "..\.."
#endif

#define MyAppName "Maprisma WLAN Monitor"
#define MyAppId "wlan-monitor"
#define MyAppExeName "Maprisma-WLAN-Monitor.exe"
#define MyAppPublisher "Maprisma"
#define MyAppURL "https://maprisma.com"
#define MyAppSetupBaseName "Maprisma-WLAN-Monitor-Setup-Windows-x64"

[Setup]
AppId={{8E7B4F3A-2C6D-4A91-9E5F-3B2D1A7C8E0C}
AppName={#MyAppName}
AppVersion={#AppVersion}
AppVerName={#MyAppName} {#AppVersion}
AppPublisher={#MyAppPublisher}
AppPublisherURL={#MyAppURL}
AppSupportURL={#MyAppURL}
AppUpdatesURL=https://github.com/maprisma/wlan-monitor/releases
DefaultDirName={autopf}\{#MyAppName}
DefaultGroupName={#MyAppName}
DisableProgramGroupPage=yes
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
PrivilegesRequired=lowest
PrivilegesRequiredOverridesAllowed=dialog
LicenseFile=..\..\LICENSE
OutputDir={#OutputDir}
OutputBaseFilename={#MyAppSetupBaseName}
SetupIconFile=..\..\windows_app\assets\app_icon.ico
UninstallDisplayIcon={app}\{#MyAppExeName}
UninstallDisplayName={#MyAppName}
Compression=lzma2/ultra64
SolidCompression=yes
WizardStyle=modern
ShowLanguageDialog=no
AppMutex=Local\Maprisma.WinApp.{#MyAppId}
CloseApplications=yes
CloseApplicationsFilter=*.exe,*.dll
RestartApplications=yes
VersionInfoVersion={#AppVersion}.0
VersionInfoCompany={#MyAppPublisher}
VersionInfoProductName={#MyAppName}
VersionInfoProductVersion={#AppVersion}
VersionInfoDescription={#MyAppName} Setup

[Languages]
Name: "english"; MessagesFile: "compiler:Default.isl"
Name: "german"; MessagesFile: "compiler:Languages\German.isl"
Name: "french"; MessagesFile: "compiler:Languages\French.isl"
Name: "spanish"; MessagesFile: "compiler:Languages\Spanish.isl"
Name: "italian"; MessagesFile: "compiler:Languages\Italian.isl"
Name: "dutch"; MessagesFile: "compiler:Languages\Dutch.isl"
Name: "polish"; MessagesFile: "compiler:Languages\Polish.isl"
Name: "portuguese"; MessagesFile: "compiler:Languages\Portuguese.isl"
Name: "brazilianportuguese"; MessagesFile: "compiler:Languages\BrazilianPortuguese.isl"
Name: "japanese"; MessagesFile: "compiler:Languages\Japanese.isl"

[Tasks]
Name: "desktopicon"; Description: "{cm:CreateDesktopIcon}"; GroupDescription: "{cm:AdditionalIcons}"; Flags: unchecked

[Files]
Source: "{#SourceDir}\*"; DestDir: "{app}"; Flags: ignoreversion recursesubdirs createallsubdirs

[Icons]
Name: "{autoprograms}\{#MyAppName}"; Filename: "{app}\{#MyAppExeName}"
Name: "{autodesktop}\{#MyAppName}"; Filename: "{app}\{#MyAppExeName}"; Tasks: desktopicon

[Run]
Filename: "{app}\{#MyAppExeName}"; Description: "{cm:LaunchProgram,{#StringChange(MyAppName, '&', '&&')}}"; Flags: nowait postinstall skipifsilent

[Code]
function RunValueTargetsExe(const RunVal, ExePath: String): Boolean;
var
  CmdLower, ExeLower, QuotedExe: String;
begin
  CmdLower := Trim(Lowercase(RunVal));
  ExeLower := Lowercase(ExePath);
  QuotedExe := '"' + ExeLower + '"';
  Result :=
    (CmdLower = ExeLower) or
    (Pos(ExeLower + ' ', CmdLower) = 1) or
    (CmdLower = QuotedExe) or
    (Pos(QuotedExe + ' ', CmdLower) = 1);
end;

procedure CurUninstallStepChanged(CurUninstallStep: TUninstallStep);
var
  RunVal: String;

begin
  if CurUninstallStep = usUninstall then
  begin
    if RegQueryStringValue(HKEY_CURRENT_USER, 'Software\Microsoft\Windows\CurrentVersion\Run', '{#MyAppName}', RunVal) then
    begin
      if RunValueTargetsExe(RunVal, ExpandConstant('{app}\{#MyAppExeName}')) then
      begin
        RegDeleteValue(HKEY_CURRENT_USER, 'Software\Microsoft\Windows\CurrentVersion\Run', '{#MyAppName}');
      end;
    end;

  end;
end;
