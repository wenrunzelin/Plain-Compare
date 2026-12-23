; Plain Compare installer (Inno Setup 6.7+)
; Per-user install, no elevation; optional Explorer context menu (registered by the app,
; per-user HKCU) and cleanup on uninstall.
; 按架构出两个安装包（Win10/Win11 共用同一个架构包，安装器内部按系统版本选菜单策略）：
;   ISCC.exe /DArch=x64   plaincompare.iss  -> PlainCompare-Setup-<版本>-Windows-x64.exe
;   ISCC.exe /DArch=arm64 plaincompare.iss  -> PlainCompare-Setup-<版本>-Windows-arm64.exe

#ifndef Arch
  #define Arch "x64"
#endif

#define MyAppName "Plain Compare"
#define MyAppVersion "0.1.1"
#define MyAppPublisher "Plain Compare"
#define MyAppExeName "plaincompare.exe"
#define MyShellDll "plaincompare_shellext.dll"

[Setup]
AppId={{A7B4E9C2-3D6F-4B18-8E2A-5C9D1F6E7A20}
AppName={#MyAppName}
AppVersion={#MyAppVersion}
AppVerName={#MyAppName} {#MyAppVersion}
AppPublisher={#MyAppPublisher}
DefaultDirName={localappdata}\Programs\PlainCompare
DefaultGroupName={#MyAppName}
DisableProgramGroupPage=yes
PrivilegesRequired=lowest
; 每个安装包只装本架构：x64 包只含 x64 右键菜单 DLL；arm64 包只含原生 ARM64 DLL
; （ARM64 上 Explorer 是原生进程，不能加载 x64 的右键菜单扩展）。
#if Arch == "arm64"
ArchitecturesAllowed=arm64
ArchitecturesInstallIn64BitMode=arm64
#else
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
#endif
MinVersion=10.0.17763
OutputDir=..\dist
OutputBaseFilename=PlainCompare-Setup-{#MyAppVersion}-Windows-{#Arch}
SetupIconFile=..\assets\plaincompare.ico
UninstallDisplayIcon={app}\plaincompare.ico
UninstallDisplayName={#MyAppName}
Compression=lzma2
SolidCompression=yes
WizardStyle=modern
CloseApplications=yes
RestartApplications=no
AllowNoIcons=yes
SetupLogging=yes
VersionInfoVersion=0.1.1.0
VersionInfoDescription={#MyAppName} installer
VersionInfoProductName={#MyAppName}

[Languages]
Name: "chinesesimplified"; MessagesFile: "ChineseSimplified.isl"
Name: "english"; MessagesFile: "compiler:Default.isl"

[CustomMessages]
chinesesimplified.ShellMenuTask=把 Plain Compare 加入资源管理器右键菜单（当前用户，无需管理员）
chinesesimplified.ShellMenuGroup=系统集成
chinesesimplified.DesktopIcon=创建桌面快捷方式
chinesesimplified.LaunchApp=启动 Plain Compare
chinesesimplified.ShellRegisterFailed=右键菜单注册失败（退出码 %1）。程序仍可使用，稍后可在命令提示符运行 plaincompare.exe --register-shell 重试。
chinesesimplified.ShellDllBusy=右键菜单扩展正在被资源管理器使用，无法替换。请关闭所有资源管理器窗口（或重启资源管理器）后再运行安装程序。
english.ShellMenuTask=Add Plain Compare to the Explorer context menu (current user, no admin rights)
english.ShellMenuGroup=System integration
english.DesktopIcon=Create a desktop shortcut
english.LaunchApp=Launch Plain Compare
english.ShellRegisterFailed=Could not register the Explorer context menu (exit code %1). The app still works; run plaincompare.exe --register-shell from a command prompt to retry.
english.ShellDllBusy=The shell extension is in use by Explorer and could not be replaced. Close all Explorer windows (or restart Explorer) and run Setup again.

[Tasks]
Name: "shellmenu"; Description: "{cm:ShellMenuTask}"; GroupDescription: "{cm:ShellMenuGroup}"
Name: "desktopicon"; Description: "{cm:DesktopIcon}"; GroupDescription: "{cm:AdditionalIcons}"

[Files]
Source: "..\target\release\plaincompare.exe"; DestDir: "{app}"; Flags: ignoreversion
#if Arch == "arm64"
Source: "..\shell-ext\target\aarch64-pc-windows-gnullvm\release\plaincompare_shellext.dll"; DestDir: "{app}"; Flags: ignoreversion
#else
Source: "..\shell-ext\target\release\plaincompare_shellext.dll"; DestDir: "{app}"; Flags: ignoreversion
#endif
Source: "..\assets\plaincompare.ico"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\LICENSE"; DestDir: "{app}"; DestName: "LICENSE.txt"; Flags: ignoreversion
; 关于页材料（帮助/技术手册/许可/第三方 PDF 与微信/支付宝收款码）；缺失时关于页报「文件缺失」。
Source: "..\resources\about\*"; DestDir: "{app}\resources\about"; Flags: ignoreversion

[Icons]
Name: "{group}\{#MyAppName}"; Filename: "{app}\{#MyAppExeName}"; IconFilename: "{app}\plaincompare.ico"; WorkingDir: "{app}"
Name: "{autodesktop}\{#MyAppName}"; Filename: "{app}\{#MyAppExeName}"; IconFilename: "{app}\plaincompare.ico"; WorkingDir: "{app}"; Tasks: desktopicon

[Run]
Filename: "{app}\{#MyAppExeName}"; Description: "{cm:LaunchApp}"; Flags: nowait postinstall skipifsilent

[UninstallDelete]
Type: files; Name: "{app}\plaincompare_shellext.dll.old"
Type: filesandordirs; Name: "{app}\resources\about"
Type: dirifempty; Name: "{app}\resources"
Type: dirifempty; Name: "{app}"

[UninstallRun]
Filename: "{app}\{#MyAppExeName}"; Parameters: "--unregister-shell"; Flags: runhidden waituntilterminated skipifdoesntexist; RunOnceId: "UnregisterShellMenu"

[Registry]
Root: HKCU; Subkey: "Software\PlainCompare"; Flags: dontcreatekey uninsdeletekey
; 两套策略可能写下的键全列在这里，卸载时兜底清理（注册流程本身也会先删后写）。
; CLSID：E01 = Win10 IContextMenu；E11/E12/E13 = Win11 IExplorerCommand；E02/E03 是早期版本残留。
Root: HKCU; Subkey: "Software\Classes\CLSID\{{4F0C7A10-3B6E-4C1A-9D2E-8A7B6C5D4E01}"; Flags: dontcreatekey uninsdeletekey
Root: HKCU; Subkey: "Software\Classes\CLSID\{{4F0C7A10-3B6E-4C1A-9D2E-8A7B6C5D4E02}"; Flags: dontcreatekey uninsdeletekey
Root: HKCU; Subkey: "Software\Classes\CLSID\{{4F0C7A10-3B6E-4C1A-9D2E-8A7B6C5D4E03}"; Flags: dontcreatekey uninsdeletekey
Root: HKCU; Subkey: "Software\Classes\CLSID\{{4F0C7A10-3B6E-4C1A-9D2E-8A7B6C5D4E11}"; Flags: dontcreatekey uninsdeletekey
Root: HKCU; Subkey: "Software\Classes\CLSID\{{4F0C7A10-3B6E-4C1A-9D2E-8A7B6C5D4E12}"; Flags: dontcreatekey uninsdeletekey
Root: HKCU; Subkey: "Software\Classes\CLSID\{{4F0C7A10-3B6E-4C1A-9D2E-8A7B6C5D4E13}"; Flags: dontcreatekey uninsdeletekey
Root: HKCU; Subkey: "Software\Classes\*\shell\PlainCompare.10Compare"; Flags: dontcreatekey uninsdeletekey
Root: HKCU; Subkey: "Software\Classes\*\shell\PlainCompare.20SetLeft"; Flags: dontcreatekey uninsdeletekey
Root: HKCU; Subkey: "Software\Classes\*\shell\PlainCompare.30WithLeft"; Flags: dontcreatekey uninsdeletekey
Root: HKCU; Subkey: "Software\Classes\Directory\shell\PlainCompare.10Compare"; Flags: dontcreatekey uninsdeletekey
Root: HKCU; Subkey: "Software\Classes\Directory\shell\PlainCompare.20SetLeft"; Flags: dontcreatekey uninsdeletekey
Root: HKCU; Subkey: "Software\Classes\Directory\shell\PlainCompare.30WithLeft"; Flags: dontcreatekey uninsdeletekey
Root: HKCU; Subkey: "Software\Classes\*\shellex\ContextMenuHandlers\PlainCompare"; Flags: dontcreatekey uninsdeletekey
Root: HKCU; Subkey: "Software\Classes\Directory\shellex\ContextMenuHandlers\PlainCompare"; Flags: dontcreatekey uninsdeletekey
Root: HKCU; Subkey: "Software\Classes\lnkfile\shellex\ContextMenuHandlers\PlainCompare"; Flags: dontcreatekey uninsdeletekey

[Code]
{ 系统版本决定右键菜单注册策略：build 22000 起是 Windows 11。
  用 GetWindowsVersionEx 拿真实 build，不受 manifest 兼容性声明影响。 }
function IsWin11OrGreater: Boolean;
var
  V: TWindowsVersion;
begin
  GetWindowsVersionEx(V);
  Result := (V.Major > 10) or ((V.Major = 10) and (V.Build >= 22000));
end;

function PrepareToInstall(var NeedsRestart: Boolean): String;
var
  DllPath, OldPath: String;
begin
  Result := '';
  DllPath := ExpandConstant('{app}\{#MyShellDll}');
  OldPath := DllPath + '.old';
  if FileExists(OldPath) then
    DeleteFile(OldPath);
  if FileExists(DllPath) then
  begin
    if not RenameFile(DllPath, OldPath) then
    begin
      Result := CustomMessage('ShellDllBusy');
      Log('Failed to rename in-use shell DLL: ' + DllPath);
    end;
  end;
end;

procedure CurStepChanged(CurStep: TSetupStep);
var
  ExePath: String;
  Params: String;
  ResultCode: Integer;
  ErrMsg: String;
begin
  if CurStep <> ssPostInstall then
    Exit;
  DeleteFile(ExpandConstant('{app}\{#MyShellDll}.old'));
  ExePath := ExpandConstant('{app}\{#MyAppExeName}');
  if not FileExists(ExePath) then
    Exit;
  ResultCode := -1;
  if WizardIsTaskSelected('shellmenu') then
  begin
    if IsWin11OrGreater then
      Params := '--register-shell --shell-strategy win11'
    else
      Params := '--register-shell --shell-strategy win10';
    Log('Shell menu strategy: ' + Params);
    if (not Exec(ExePath, Params, ExpandConstant('{app}'), SW_HIDE, ewWaitUntilTerminated, ResultCode)) or (ResultCode <> 0) then
    begin
      Log('Shell menu registration failed, exit code: ' + IntToStr(ResultCode));
      ErrMsg := FmtMessage(CustomMessage('ShellRegisterFailed'), [IntToStr(ResultCode)]);
      MsgBox(ErrMsg, mbError, MB_OK);
    end
    else
      Log('Shell menu registered');
  end
  else
  begin
    Exec(ExePath, '--unregister-shell', ExpandConstant('{app}'), SW_HIDE, ewWaitUntilTerminated, ResultCode);
    Log('Shell menu not selected; unregister exit code: ' + IntToStr(ResultCode));
  end;
end;

