; Audio WiFi Cast installer (NSIS 3). Build it with build-installer.ps1.
; Installs for all users (asks for administrator rights), creates shortcuts,
; the Windows Firewall inbound rule (UDP 5003 from the local subnet, private and domain
; networks, for this program only) and an uninstaller that removes it.
Unicode true
!define APPNAME "Audio WiFi Cast"
!define EXE "awc-panel.exe"
!define REGUN "Software\Microsoft\Windows\CurrentVersion\Uninstall\AudioWiFiCast"
!ifndef VERSION
  !define VERSION "0.2.0"
!endif
!ifndef EXE_SRC
  !define EXE_SRC "..\target\release\awc-panel.exe"
!endif

!include "MUI2.nsh"
!include "x64.nsh"

Name "${APPNAME}"
OutFile "..\dist\AudioWiFiCast-Setup-${VERSION}.exe"
InstallDir "$PROGRAMFILES64\${APPNAME}"
InstallDirRegKey HKLM "Software\AudioWiFiCast" "InstallDir"
RequestExecutionLevel admin
SetCompressor /SOLID lzma
BrandingText "${APPNAME} ${VERSION}"

VIProductVersion "${VERSION}.0"
VIAddVersionKey /LANG=1033 "ProductName" "${APPNAME}"
VIAddVersionKey /LANG=1033 "FileDescription" "Installer for ${APPNAME}"
VIAddVersionKey /LANG=1033 "FileVersion" "${VERSION}"
VIAddVersionKey /LANG=1033 "LegalCopyright" "audio-wifi-cast contributors"

!define MUI_ICON "..\awc-panel\src-tauri\icons\icon.ico"
!define MUI_UNICON "..\awc-panel\src-tauri\icons\icon.ico"
!define MUI_ABORTWARNING
; the panel is launched through Explorer so that it does NOT inherit administrator rights
!define MUI_FINISHPAGE_RUN
!define MUI_FINISHPAGE_RUN_FUNCTION OpenNonElevated
!define MUI_FINISHPAGE_RUN_TEXT "Open ${APPNAME} now"

!insertmacro MUI_PAGE_WELCOME
!insertmacro MUI_PAGE_DIRECTORY
!insertmacro MUI_PAGE_INSTFILES
!insertmacro MUI_PAGE_FINISH
!insertmacro MUI_UNPAGE_CONFIRM
!insertmacro MUI_UNPAGE_INSTFILES
!insertmacro MUI_LANGUAGE "English"

Function .onInit
  ${IfNot} ${RunningX64}
    MessageBox MB_OK|MB_ICONSTOP "${APPNAME} requires 64-bit Windows."
    Abort
  ${EndIf}
  SetRegView 64
FunctionEnd

; Explorer already runs as the normal user: whatever it launches is not elevated
Function OpenNonElevated
  Exec '"$WINDIR\explorer.exe" "$INSTDIR\${EXE}"'
FunctionEnd

Section "Install"
  SetRegView 64
  SetShellVarContext all
  SetOutPath "$INSTDIR"

  ; if the program is running (reinstall or upgrade), close it
  nsExec::Exec '"$SYSDIR\taskkill.exe" /IM ${EXE} /F'
  Pop $0
  Sleep 400

  File "${EXE_SRC}"
  File "..\..\LICENSE"
  File "..\..\THIRD-PARTY-NOTICES.md"
  WriteUninstaller "$INSTDIR\Uninstall.exe"

  CreateDirectory "$SMPROGRAMS\${APPNAME}"
  CreateShortcut "$SMPROGRAMS\${APPNAME}\${APPNAME}.lnk" "$INSTDIR\${EXE}"
  CreateShortcut "$SMPROGRAMS\${APPNAME}\Uninstall ${APPNAME}.lnk" "$INSTDIR\Uninstall.exe"
  CreateShortcut "$DESKTOP\${APPNAME}.lnk" "$INSTDIR\${EXE}"

  ; Firewall: so the phones (UDP 5003 announcements) are seen without prompts. Only that port is opened and
  ; only from the local subnet. Control replies (pair, forget, info) arrive at an
  ; ephemeral port, but they answer a unicast send from the PC and the (stateful) Firewall allows them.
  nsExec::Exec '"$SYSDIR\netsh.exe" advfirewall firewall delete rule name="${APPNAME} (phones)"'
  Pop $0
  nsExec::Exec '"$SYSDIR\netsh.exe" advfirewall firewall add rule name="${APPNAME} (phones)" dir=in action=allow program="$INSTDIR\${EXE}" enable=yes profile=private,domain protocol=UDP localport=5003 remoteip=localsubnet'
  Pop $0

  WriteRegStr HKLM "Software\AudioWiFiCast" "InstallDir" "$INSTDIR"
  WriteRegStr HKLM "${REGUN}" "DisplayName" "${APPNAME}"
  WriteRegStr HKLM "${REGUN}" "DisplayVersion" "${VERSION}"
  WriteRegStr HKLM "${REGUN}" "Publisher" "audio-wifi-cast"
  WriteRegStr HKLM "${REGUN}" "InstallLocation" "$INSTDIR"
  WriteRegStr HKLM "${REGUN}" "DisplayIcon" "$INSTDIR\${EXE}"
  WriteRegStr HKLM "${REGUN}" "UninstallString" '"$INSTDIR\Uninstall.exe"'
  WriteRegDWORD HKLM "${REGUN}" "NoModify" 1
  WriteRegDWORD HKLM "${REGUN}" "NoRepair" 1
SectionEnd

Section "Uninstall"
  SetRegView 64
  SetShellVarContext all
  nsExec::Exec '"$SYSDIR\taskkill.exe" /IM ${EXE} /F'
  Pop $0
  Sleep 400
  nsExec::Exec '"$SYSDIR\netsh.exe" advfirewall firewall delete rule name="${APPNAME} (phones)"'
  Pop $0
  Delete "$INSTDIR\${EXE}"
  Delete "$INSTDIR\LICENSE"
  Delete "$INSTDIR\THIRD-PARTY-NOTICES.md"
  Delete "$INSTDIR\Uninstall.exe"
  RMDir "$INSTDIR"
  Delete "$DESKTOP\${APPNAME}.lnk"
  Delete "$SMPROGRAMS\${APPNAME}\${APPNAME}.lnk"
  Delete "$SMPROGRAMS\${APPNAME}\Uninstall ${APPNAME}.lnk"
  RMDir "$SMPROGRAMS\${APPNAME}"
  DeleteRegKey HKLM "${REGUN}"
  DeleteRegKey HKLM "Software\AudioWiFiCast"
  ; The user data (paired phones and routes) stays in %APPDATA%\audio-wifi-cast
  ; on purpose: if reinstalled, there is no need to pair again.
SectionEnd
