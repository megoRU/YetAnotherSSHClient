Unicode true
RequestExecutionLevel user
ManifestDPIAware true
!include "MUI2.nsh"
!include "FileFunc.nsh"
!include "LogicLib.nsh"
!define REMOVE "Software\Microsoft\Windows\CurrentVersion\Uninstall\YASSH Client"
!define APP "yassh-client.exe"
!define MUI_ICON "..\src-gpui\icons\icon.ico"
!define MUI_UNICON "..\src-gpui\icons\icon.ico"
Name "YASSH Client"
OutFile "..\release\YASSH-Client-windows-x64.exe"
InstallDir "$LOCALAPPDATA\YASSH Client"
InstallDirRegKey HKCU "Software\YetAnotherSSHClient Team\YASSH Client" ""
SetCompressor /SOLID lzma
!define MUI_PAGE_CUSTOMFUNCTION_PRE DirectoryPage
!insertmacro MUI_PAGE_DIRECTORY
!insertmacro MUI_PAGE_INSTFILES
!insertmacro MUI_UNPAGE_CONFIRM
!insertmacro MUI_UNPAGE_INSTFILES
!insertmacro MUI_LANGUAGE "English"
!insertmacro MUI_LANGUAGE "Russian"

Var IsUpdate
Var Existing
Var ChildHandle
Var InstallLock
Var ParentHandle
Var Ready
Var Backup
Var McpStopEvent

; Match src-gpui/src/mcp/stdio/windows.rs. Keep the manual-reset event
; signalled until the old executable is gone, including for new bridges.
!macro StopMcpBridges
  System::Call 'kernel32::CreateEventW(p 0, i 1, i 0, w "Local\com.yash.client.mcp.install") p.r0'
  StrCpy $McpStopEvent $0
  ${If} $McpStopEvent != 0
    System::Call 'kernel32::SetEvent(p $McpStopEvent)'
  ${EndIf}
!macroend

!define BACKUP_SLOTS 32
!macro CleanupBackups
  Delete "$INSTDIR\yassh.previous.exe"
  ${For} $4 1 ${BACKUP_SLOTS}
    Delete "$INSTDIR\yassh.previous.$4.exe"
  ${Next}
!macroend

Function .onInit
  SetRegView 64
  ClearErrors
  ReadRegStr $1 HKCU "${REMOVE}" "InstallLocation"
  ${If} $1 == ""
    SetRegView 32
    ReadRegStr $1 HKCU "${REMOVE}" "InstallLocation"
    ${If} $1 == ""
      SetRegView 64
    ${EndIf}
  ${EndIf}
  ${If} $1 != ""
    StrCpy $2 $1 1
    ${If} $2 == '$\"'
      StrCpy $1 $1 -1 1
    ${EndIf}
    StrCpy $INSTDIR $1
  ${EndIf}
  IfFileExists "$INSTDIR\${APP}" 0 +2
  StrCpy $Existing "1"
  ${GetParameters} $0
  ClearErrors
  ${GetOptions} $0 "/UPDATE" $1
  IfErrors lock
  StrCmp $Existing "1" +2
  Abort
  StrCpy $IsUpdate "1"
  InitPluginsDir
  StrCpy $Ready "$PLUGINSDIR\yassh-ready"
  ClearErrors
  ${GetOptions} $0 "/PARENT=" $1
  ${IfNot} ${Errors}
    System::Call 'kernel32::OpenProcess(i 0x00100000, i 0, i r1) p.r2'
    StrCmp $2 0 0 +2
    Abort
    StrCpy $ParentHandle $2
  ${EndIf}
lock:
  CreateDirectory "$LOCALAPPDATA\com.yash.client.updates"
  System::Call 'kernel32::CreateFileW(w "$LOCALAPPDATA\com.yash.client.updates\install.lock", i 0x40000000, i 0, p 0, i 4, i 128, p 0) p.r2'
  StrCmp $2 -1 0 +2
  Abort
  StrCpy $InstallLock $2
FunctionEnd

Function DirectoryPage
  StrCmp $Existing "1" 0 +2
  Abort
FunctionEnd

Section "YASSH Client"
  SetShellVarContext current
  ${If} $ParentHandle != ""
    System::Call 'kernel32::WaitForSingleObject(p $ParentHandle, i 20000) i.r0'
    System::Call 'kernel32::CloseHandle(p $ParentHandle)'
    StrCmp $0 0 +2
    Abort
  ${EndIf}
  SetOutPath "$INSTDIR"
  ClearErrors
  File /oname=yassh.new.exe "..\src-gpui\target\release\yassh-client.exe"
  IfErrors failed
  IfFileExists "$INSTDIR\${APP}" replace
  Rename "$INSTDIR\yassh.new.exe" "$INSTDIR\${APP}"
  IfErrors failed installed
replace:
  ; A bridge from an older release can still be running from the last backup.
  ; Never reuse that path for rollback while the file is in use.
  StrCpy $Backup "$INSTDIR\yassh.previous.exe"
  IfFileExists "$Backup" 0 backup_ready
  ${For} $4 1 ${BACKUP_SLOTS}
    StrCpy $Backup "$INSTDIR\yassh.previous.$4.exe"
    IfFileExists "$Backup" 0 backup_ready
  ${Next}
  Goto failed
backup_ready:
  !insertmacro StopMcpBridges
  StrCpy $3 100
retry:
  System::Call 'kernel32::ReplaceFileW(w "$INSTDIR\${APP}", w "$INSTDIR\yassh.new.exe", w "$Backup", i 0, p 0, p 0) i.r0'
  StrCmp $0 1 installed
  IfFileExists "$INSTDIR\${APP}" +2
  Goto rollback
  Sleep 200
  IntOp $3 $3 - 1
  IntCmp $3 0 failed failed retry
installed:
  ${If} $McpStopEvent != ""
  ${AndIf} $McpStopEvent != 0
    System::Call 'kernel32::CloseHandle(p $McpStopEvent)'
  ${EndIf}
  ClearErrors
  WriteUninstaller "$INSTDIR\uninstall.new.exe"
  IfErrors rollback
  ${If} $IsUpdate == "1"
    System::Call 'kernel32::SetEnvironmentVariableW(w "YASSH_UPDATE_FAILED", p 0)'
    System::Call 'kernel32::SetEnvironmentVariableW(w "YASSH_UPDATE_READY", w "$Ready")'
    ; NSIS is a 32-bit process. Keep a handle only to the client we launched.
    System::Alloc 68
    Pop $4
    System::Call '*$4(i 68)'
    System::Alloc 16
    Pop $5
    System::Call 'kernel32::CreateProcessW(w "$INSTDIR\${APP}", p 0, p 0, p 0, i 0, i 0, p 0, w "$INSTDIR", p $4, p $5) i.r0'
    System::Call 'kernel32::SetEnvironmentVariableW(w "YASSH_UPDATE_READY", p 0)'
    System::Free $4
    StrCmp $0 0 rollback
    System::Call '*$5(p .r1, p .r2)'
    System::Free $5
    StrCpy $ChildHandle $1
    System::Call 'kernel32::CloseHandle(p r2)'
    StrCpy $3 300
wait_window:
    System::Call 'kernel32::WaitForSingleObject(p $ChildHandle, i 100) i.r0'
    StrCmp $0 258 0 rollback
    IfFileExists "$Ready" accepted
    IntOp $3 $3 - 1
    IntCmp $3 0 rollback rollback wait_window
accepted:
  ${EndIf}
  ; Commit uninstall metadata only after the new client created a window.
  System::Call 'kernel32::MoveFileExW(w "$INSTDIR\uninstall.new.exe", w "$INSTDIR\uninstall.exe", i 1) i.r0'
  StrCmp $0 1 commit
  ; An existing uninstaller still works if another process has it open.
  IfFileExists "$INSTDIR\uninstall.exe" 0 rollback
  Delete "$INSTDIR\uninstall.new.exe"
commit:
  WriteRegStr HKCU "Software\YetAnotherSSHClient Team\YASSH Client" "" "$INSTDIR"
  WriteRegStr HKCU "${REMOVE}" "DisplayName" "YASSH Client"
  WriteRegStr HKCU "${REMOVE}" "DisplayVersion" "${VERSION}"
  WriteRegStr HKCU "${REMOVE}" "Publisher" "YetAnotherSSHClient Team"
  WriteRegStr HKCU "${REMOVE}" "DisplayIcon" '$\"$INSTDIR\${APP}$\"'
  WriteRegStr HKCU "${REMOVE}" "InstallLocation" '$\"$INSTDIR$\"'
  WriteRegStr HKCU "${REMOVE}" "MainBinaryName" "${APP}"
  WriteRegStr HKCU "${REMOVE}" "UninstallString" '$\"$INSTDIR\uninstall.exe$\"'
  WriteRegStr HKCU "Software\Classes\AppUserModelId\com.yash.client" "DisplayName" "YASSH Client"
  WriteRegStr HKCU "Software\Classes\AppUserModelId\com.yash.client" "IconUri" "$INSTDIR\${APP}"
  WriteRegDWORD HKCU "${REMOVE}" "NoModify" 1
  WriteRegDWORD HKCU "${REMOVE}" "NoRepair" 1
  ${If} $Existing != "1"
    CreateShortcut "$SMPROGRAMS\YASSH Client.lnk" "$INSTDIR\${APP}"
    CreateShortcut "$DESKTOP\YASSH Client.lnk" "$INSTDIR\${APP}"
  ${EndIf}
  !insertmacro CleanupBackups
  Goto done
rollback:
  ${If} $ChildHandle != ""
    System::Call 'kernel32::TerminateProcess(p $ChildHandle, i 1)'
    System::Call 'kernel32::WaitForSingleObject(p $ChildHandle, i 5000)'
  ${EndIf}
  ${If} $Existing == "1"
    IfFileExists "$Backup" 0 failed
    System::Call 'kernel32::MoveFileExW(w "$Backup", w "$INSTDIR\${APP}", i 9) i.r0'
    StrCmp $0 1 failed
    ; Keep the backup for manual recovery if another process locked the destination.
    SetErrorLevel 1
    Abort
  ${Else}
    Delete "$INSTDIR\${APP}"
  ${EndIf}
failed:
  Delete "$INSTDIR\yassh.new.exe"
  Delete "$INSTDIR\uninstall.new.exe"
  SetErrorLevel 1
  ${If} $IsUpdate == "1"
    System::Call 'kernel32::SetEnvironmentVariableW(w "YASSH_UPDATE_FAILED", w "1")'
    Exec '"$INSTDIR\${APP}"'
  ${EndIf}
  Abort
done:
  System::Call 'kernel32::CloseHandle(p $InstallLock)'
SectionEnd

Section "Uninstall"
  SetShellVarContext current
  SetRegView 64
  ReadRegStr $0 HKCU "${REMOVE}" "InstallLocation"
  ${If} $0 == ""
    SetRegView 32
  ${EndIf}
  !insertmacro StopMcpBridges
  ; A bridge may still be unwinding its runtime after the signal.
  ${For} $3 1 40
    ClearErrors
    Delete "$INSTDIR\${APP}"
    ${IfNot} ${Errors}
      ${ExitFor}
    ${EndIf}
    Sleep 100
  ${Next}
  !insertmacro CleanupBackups
  Delete "$INSTDIR\uninstall.exe"
  Delete "$SMPROGRAMS\YASSH Client.lnk"
  Delete "$DESKTOP\YASSH Client.lnk"
  DeleteRegKey HKCU "${REMOVE}"
  DeleteRegKey HKCU "Software\YetAnotherSSHClient Team\YASSH Client"
  DeleteRegKey HKCU "Software\Classes\AppUserModelId\com.yash.client"
  RMDir "$INSTDIR"
SectionEnd
