; The installer of macime, for Inno Setup 7. tools\release.ps1 runs it and defines:
;   Version, Data    of the programs, and which dictionaries and models go with them
;   Stage, Out       the folder with the files, and the one for the installers
;   Small            programs only: updates a copy that has this Data already
;   Test             into a folder of the user, with nothing registered with Windows
;
; Always in Program Files: Windows loads the DLL into every program, also those that run as
; administrator, so nobody else may be able to change it.

[Setup]
#ifdef Test
AppId=macime-test
PrivilegesRequired=lowest
DefaultDirName={localappdata}\macime-test
#else
AppId={{5F0C2B7A-9D43-4E0B-8C55-2A1D7E9B6340}
PrivilegesRequired=admin
DefaultDirName={autopf}\macime
#endif
AppName=macime
AppVersion={#Version}
AppVerName=macime {#Version}
AppPublisher=macime
AppPublisherURL=https://github.com/WENGENG-boop/macime
VersionInfoVersion={#Version}
UninstallDisplayName=macime 拼音
UninstallDisplayIcon={app}\macime-settings.exe
SetupIconFile=..\assets\app.ico
WizardStyle=modern dynamic
DisableDirPage=yes
DisableProgramGroupPage=yes
ShowLanguageDialog=auto
ArchitecturesAllowed=x64os
ArchitecturesInstallIn64BitMode=x64os
MinVersion=10.0.17763
; Our DLL is in every program that takes text: none of them has to close for this.
CloseApplications=no
RestartIfNeededByRun=no
; 433 MB in half a minute; max takes many times as long and saves only a few percent.
Compression=lzma2/fast
LZMAUseSeparateProcess=yes
LZMANumBlockThreads=8
OutputDir={#Out}
#ifdef Small
OutputBaseFilename=macime-update-{#Version}-{#Data}
#else
OutputBaseFilename=macime-setup-{#Version}
#endif

[Languages]
Name: "zh"; MessagesFile: "compiler:Languages\ChineseSimplified.isl"
Name: "en"; MessagesFile: "compiler:Default.isl"

[CustomMessages]
zh.Guide=打开上手引导（一分钟）
en.Guide=Show me how to use it (one minute)
zh.NeedsWhole=这个包只能更新已经装好的 macime。请从 GitHub 下载完整的安装包 macime-setup。
en.NeedsWhole=This package only updates a macime that is already installed. Please download the whole installer, macime-setup, from GitHub.
zh.Forget=要不要同时删除你的用户词典、设置和接口密钥？%n%n选“否”会留着，以后重新安装还能用。
en.Forget=Also delete your personal dictionary, settings and service keys?%n%nChoose No to keep them for the next time you install macime.

[Messages]
zh.FinishedLabel=macime 已经装好。按 Win + 空格，选“macime 拼音”就能用。
en.FinishedLabel=macime is installed. Press Win + Space and pick “macime 拼音”.
zh.FinishedLabelNoIcons=macime 已经装好。按 Win + 空格，选“macime 拼音”就能用。
en.FinishedLabelNoIcons=macime is installed. Press Win + Space and pick “macime 拼音”.

#ifndef Small
[InstallDelete]
; Models have other names from time to time; the ones before would stay for good.
Type: files; Name: "{app}\data\lm\*"
Type: files; Name: "{app}\data\en\*"
#endif

[Files]
#ifndef Small
Source: "{#Stage}\data\*"; DestDir: "{app}\data"; Flags: ignoreversion recursesubdirs; BeforeInstall: MakeRoom
#endif
Source: "{#Stage}\rime.dll"; DestDir: "{app}"; Flags: ignoreversion; BeforeInstall: MakeRoom
; Single characters by reading (rime-ice, GPL-3.0), for the model's own search.
Source: "{#Stage}\8105.dict.yaml"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#Stage}\licenses\*"; DestDir: "{app}\licenses"; Flags: ignoreversion
Source: "{#Stage}\macime-settings.exe"; DestDir: "{app}"; Flags: ignoreversion; BeforeInstall: MakeRoom
Source: "{#Stage}\macime_tsf.dll"; DestDir: "{app}"; Flags: ignoreversion; BeforeInstall: MakeRoom; AfterInstall: Register
; Last: programs with our DLL start it as soon as it is there.
Source: "{#Stage}\macime-server.exe"; DestDir: "{app}"; Flags: ignoreversion; BeforeInstall: MakeRoom

#ifndef Test
[Icons]
Name: "{autoprograms}\macime 设置"; Filename: "{app}\macime-settings.exe"
#endif

[Run]
; As the user who started this, not the administrator who allowed it.
#ifndef Test
Filename: "{app}\macime-server.exe"; Parameters: "--enable"; Flags: runasoriginaluser; Check: IsNew
#endif
Filename: "{app}\macime-server.exe"; Flags: runasoriginaluser nowait
Filename: "{app}\macime-settings.exe"; Parameters: "updated"; Flags: runasoriginaluser nowait; Check: IsUpdate
Filename: "{app}\macime-settings.exe"; Parameters: "start"; Description: "{cm:Guide}"; Flags: runasoriginaluser postinstall nowait skipifsilent

[UninstallDelete]
Type: files; Name: "{app}\old-*"

[Code]
var
  Before: Boolean;
  Count: Integer;

function IsNew: Boolean;
begin
  Result := not Before;
end;

{ Started from the settings window, which wants to be opened again. }
function IsUpdate: Boolean;
begin
  Result := Before and WizardSilent;
end;

{ Programs hold on to our DLL for as long as they run. A file in use cannot be deleted, but it can
  get another name; it is deleted the next time. }
procedure PutAside(const Name: String);
begin
  if FileExists(Name) and not DeleteFile(Name) then
  begin
    Count := Count + 1;
    RenameFile(Name, ExpandConstant('{app}\old-') + GetDateTimeString('yyyymmddhhnnss', #0, #0) + '-' + IntToStr(Count) + '-' + ExtractFileName(Name));
  end;
end;

procedure MakeRoom;
begin
  PutAside(ExpandConstant(CurrentFileName));
end;

{ Delete what was put aside: now, or else (AtRestart) when Windows starts again. }
procedure DropOld(const AtRestart: Boolean);
var
  R: TFindRec;
  Name: String;
begin
  if FindFirst(ExpandConstant('{app}\old-*'), R) then
  try
    repeat
      Name := ExpandConstant('{app}\') + R.Name;
      if not DeleteFile(Name) and AtRestart then
        RestartReplace(Name, '');
    until not FindNext(R);
  finally
    FindClose(R);
  end;
end;

function PrepareToInstall(var NeedsRestart: Boolean): String;
var
  Code: Integer;
#ifdef Small
  Data: AnsiString;
#endif
begin
  Before := FileExists(ExpandConstant('{app}\macime-settings.exe'));
#ifdef Small
  if not Before or not LoadStringFromFile(ExpandConstant('{app}\data\version.txt'), Data) or (Trim(String(Data)) <> '{#Data}') then
  begin
    Result := CustomMessage('NeedsWhole');
    Exit;
  end;
#endif
  { First out of the way, so that no program can start it again, and then closed. }
  PutAside(ExpandConstant('{app}\macime-server.exe'));
  ExtractTemporaryFile('macime-server.exe');
  Exec(ExpandConstant('{tmp}\macime-server.exe'), '--quit', '', SW_HIDE, ewWaitUntilTerminated, Code);
  DropOld(False);
end;

const
  Tip = '{BAEA65C5-5A50-4064-A2A6-8092DF0B7086}';

procedure Register;
#ifndef Test
var
  Dll, At: String;
#endif
begin
#ifndef Test
  Dll := ExpandConstant('{app}\macime_tsf.dll');
  if not RegQueryStringValue(HKLM64, 'SOFTWARE\Classes\CLSID\' + Tip + '\InprocServer32', '', At) or not SameText(At, Dll)
    or not RegKeyExists(HKLM64, 'SOFTWARE\Microsoft\CTF\TIP\' + Tip + '\LanguageProfile') then
    RegisterServer(True, Dll, False);
#endif
end;

procedure CurUninstallStepChanged(Step: TUninstallStep);
var
  Code: Integer;
  Server: String;
begin
  Server := ExpandConstant('{app}\macime-server.exe');
  if Step = usUninstall then
  begin
#ifndef Test
    Exec(Server, '--disable', '', SW_HIDE, ewWaitUntilTerminated, Code);
    try
      UnregisterServer(True, ExpandConstant('{app}\macime_tsf.dll'), False);
    except
    end;
#endif
    Exec(Server, '--quit', '', SW_HIDE, ewWaitUntilTerminated, Code);
    PutAside(Server);
    PutAside(ExpandConstant('{app}\macime_tsf.dll'));
#ifndef Test
    if SuppressibleMsgBox(CustomMessage('Forget'), mbConfirmation, MB_YESNO or MB_DEFBUTTON2, IDNO) = IDYES then
      DelTree(ExpandConstant('{userappdata}\macime'), True, True, True);
#endif
  end;
  if Step = usPostUninstall then
  begin
    DropOld(True);
    if not RemoveDir(ExpandConstant('{app}')) and DirExists(ExpandConstant('{app}')) then
      RestartReplace(ExpandConstant('{app}'), '');
  end;
end;
