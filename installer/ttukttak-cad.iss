; 뚝딱캐드 설치 프로그램 (Inno Setup 7)
; scripts\package.ps1 이 배포 폴더를 만든 뒤 이 스크립트로 설치 파일을 만듭니다.
; 직접 만들 때:  ISCC.exe /DAppVersion=0.1.0 /DSrcDir=..\dist\ttukttak-cad-0.1.0-windows-x64 installer\ttukttak-cad.iss

#ifndef AppVersion
  #define AppVersion "0.1.0"
#endif
#ifndef SrcDir
  #define SrcDir "..\dist\ttukttak-cad-" + AppVersion + "-windows-x64"
#endif
#define AppName "뚝딱캐드"
#define AppExe "ttukttak-cad.exe"
#define ProgDxf "TtukttakCAD.dxf"
#define ProgDwg "TtukttakCAD.dwg"

[Setup]
; 같은 프로그램으로 알아보는 값: 바꾸면 업데이트가 따로 설치됩니다.
AppId={{6F2B7C1E-4D8A-4B5E-9C3F-2A71D0E5B9C4}
AppName={#AppName}
AppVersion={#AppVersion}
AppVerName={#AppName} {#AppVersion}
AppPublisher=뚝딱캐드
AppComments=무료 2D/3D CAD
AppCopyright=GPL-3.0-or-later
DefaultDirName={autopf}\{#AppName}
DefaultGroupName={#AppName}
DisableProgramGroupPage=yes
; 기본은 "나만 설치": 관리자 권한 없이 설치됩니다. 모든 사용자용도 고를 수 있습니다.
PrivilegesRequired=lowest
PrivilegesRequiredOverridesAllowed=dialog
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
LicenseFile=..\LICENSE
SetupIconFile=..\assets\icon.ico
UninstallDisplayIcon={app}\{#AppExe}
UninstallDisplayName={#AppName}
OutputDir=..\dist
OutputBaseFilename=ttukttak-cad-{#AppVersion}-setup
Compression=lzma2/max
SolidCompression=yes
WizardStyle=modern
ChangesAssociations=yes
CloseApplications=yes

[Languages]
Name: "korean"; MessagesFile: "compiler:Languages\Korean.isl"

[Tasks]
Name: "desktopicon"; Description: "바탕화면에 바로가기 만들기"; GroupDescription: "바로가기:"
Name: "assocdxf"; Description: "DXF 파일을 더블클릭하면 뚝딱캐드로 열기"; GroupDescription: "파일 연결:"; Flags: unchecked
Name: "assocdwg"; Description: "DWG 파일을 더블클릭하면 뚝딱캐드로 열기"; GroupDescription: "파일 연결:"; Flags: unchecked

[Files]
Source: "{#SrcDir}\{#AppExe}"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#SrcDir}\LICENSE"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#SrcDir}\README.md"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#SrcDir}\libredwg\*"; DestDir: "{app}\libredwg"; Flags: ignoreversion
Source: "{#SrcDir}\samples\*"; DestDir: "{app}\samples"; Flags: ignoreversion

[Icons]
Name: "{autoprograms}\{#AppName}"; Filename: "{app}\{#AppExe}"
Name: "{autodesktop}\{#AppName}"; Filename: "{app}\{#AppExe}"; Tasks: desktopicon

[Registry]
; 파일 종류 등록. "연결 프로그램" 목록에는 언제나 들어가고,
; 기본 프로그램으로 바꾸는 것은 고른 경우에만 합니다.
Root: HKA; Subkey: "Software\Classes\{#ProgDxf}"; ValueType: string; ValueData: "DXF 도면"; Flags: uninsdeletekey
Root: HKA; Subkey: "Software\Classes\{#ProgDxf}\DefaultIcon"; ValueType: string; ValueData: "{app}\{#AppExe},0"
Root: HKA; Subkey: "Software\Classes\{#ProgDxf}\shell\open\command"; ValueType: string; ValueData: """{app}\{#AppExe}"" ""%1"""
Root: HKA; Subkey: "Software\Classes\{#ProgDwg}"; ValueType: string; ValueData: "DWG 도면"; Flags: uninsdeletekey
Root: HKA; Subkey: "Software\Classes\{#ProgDwg}\DefaultIcon"; ValueType: string; ValueData: "{app}\{#AppExe},0"
Root: HKA; Subkey: "Software\Classes\{#ProgDwg}\shell\open\command"; ValueType: string; ValueData: """{app}\{#AppExe}"" ""%1"""
Root: HKA; Subkey: "Software\Classes\.dxf\OpenWithProgids"; ValueType: string; ValueName: "{#ProgDxf}"; ValueData: ""; Flags: uninsdeletevalue
Root: HKA; Subkey: "Software\Classes\.dwg\OpenWithProgids"; ValueType: string; ValueName: "{#ProgDwg}"; ValueData: ""; Flags: uninsdeletevalue
Root: HKA; Subkey: "Software\Classes\.dxf"; ValueType: string; ValueData: "{#ProgDxf}"; Tasks: assocdxf
Root: HKA; Subkey: "Software\Classes\.dwg"; ValueType: string; ValueData: "{#ProgDwg}"; Tasks: assocdwg
Root: HKA; Subkey: "Software\Classes\Applications\{#AppExe}"; ValueType: string; ValueName: "FriendlyAppName"; ValueData: "{#AppName}"; Flags: uninsdeletekey
Root: HKA; Subkey: "Software\Classes\Applications\{#AppExe}\SupportedTypes"; ValueType: string; ValueName: ".dxf"; ValueData: ""
Root: HKA; Subkey: "Software\Classes\Applications\{#AppExe}\SupportedTypes"; ValueType: string; ValueName: ".dwg"; ValueData: ""

[Run]
Filename: "{app}\{#AppExe}"; Description: "뚝딱캐드 실행"; Flags: nowait postinstall skipifsilent
