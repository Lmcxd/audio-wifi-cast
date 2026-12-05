; Instalador de Audio WiFi Cast (NSIS 3). Compilar con build-installer.ps1.
; Instala para todos los usuarios (pide permisos de administrador), crea accesos directos,
; la regla de entrada del Firewall de Windows (UDP 5003 desde la subred local, redes privadas y de
; dominio, solo para este programa) y un desinstalador que la borra.
Unicode true
!define NOMBRE "Audio WiFi Cast"
!define EXE "awc-panel.exe"
!define REGUN "Software\Microsoft\Windows\CurrentVersion\Uninstall\AudioWiFiCast"
!ifndef VERSION
  !define VERSION "0.2.0"
!endif
!ifndef EXE_ORIGEN
  !define EXE_ORIGEN "..\target\release\awc-panel.exe"
!endif

!include "MUI2.nsh"
!include "x64.nsh"

Name "${NOMBRE}"
OutFile "..\dist\AudioWiFiCast-Setup-${VERSION}.exe"
InstallDir "$PROGRAMFILES64\${NOMBRE}"
InstallDirRegKey HKLM "Software\AudioWiFiCast" "InstallDir"
RequestExecutionLevel admin
SetCompressor /SOLID lzma
BrandingText "${NOMBRE} ${VERSION}"

VIProductVersion "${VERSION}.0"
VIAddVersionKey /LANG=3082 "ProductName" "${NOMBRE}"
VIAddVersionKey /LANG=3082 "FileDescription" "Instalador de ${NOMBRE}"
VIAddVersionKey /LANG=3082 "FileVersion" "${VERSION}"
VIAddVersionKey /LANG=3082 "LegalCopyright" "audio-wifi-cast contributors"

!define MUI_ICON "..\awc-panel\src-tauri\icons\icon.ico"
!define MUI_UNICON "..\awc-panel\src-tauri\icons\icon.ico"
!define MUI_ABORTWARNING
; el panel se abre a traves del Explorador para que NO herede los permisos de administrador
!define MUI_FINISHPAGE_RUN
!define MUI_FINISHPAGE_RUN_FUNCTION AbrirSinElevacion
!define MUI_FINISHPAGE_RUN_TEXT "Abrir ${NOMBRE} ahora"

!insertmacro MUI_PAGE_WELCOME
!insertmacro MUI_PAGE_DIRECTORY
!insertmacro MUI_PAGE_INSTFILES
!insertmacro MUI_PAGE_FINISH
!insertmacro MUI_UNPAGE_CONFIRM
!insertmacro MUI_UNPAGE_INSTFILES
!insertmacro MUI_LANGUAGE "Spanish"

Function .onInit
  ${IfNot} ${RunningX64}
    MessageBox MB_OK|MB_ICONSTOP "${NOMBRE} necesita Windows de 64 bits."
    Abort
  ${EndIf}
  SetRegView 64
FunctionEnd

; el Explorador ya corre como el usuario normal: lo que abre no queda elevado
Function AbrirSinElevacion
  Exec '"$WINDIR\explorer.exe" "$INSTDIR\${EXE}"'
FunctionEnd

Section "Instalar"
  SetRegView 64
  SetShellVarContext all
  SetOutPath "$INSTDIR"

  ; si el programa esta abierto (reinstalacion o actualizacion), se cierra
  nsExec::Exec '"$SYSDIR\taskkill.exe" /IM ${EXE} /F'
  Pop $0
  Sleep 400

  File "${EXE_ORIGEN}"
  File "..\..\LICENSE"
  File "..\..\THIRD-PARTY-NOTICES.md"
  WriteUninstaller "$INSTDIR\Uninstall.exe"

  CreateDirectory "$SMPROGRAMS\${NOMBRE}"
  CreateShortcut "$SMPROGRAMS\${NOMBRE}\${NOMBRE}.lnk" "$INSTDIR\${EXE}"
  CreateShortcut "$SMPROGRAMS\${NOMBRE}\Desinstalar ${NOMBRE}.lnk" "$INSTDIR\Uninstall.exe"
  CreateShortcut "$DESKTOP\${NOMBRE}.lnk" "$INSTDIR\${EXE}"

  ; Firewall: que los celulares (anuncios UDP 5003) se vean sin avisos. Solo se abre ese puerto y
  ; solo desde la subred local. Las respuestas de control (emparejar, olvidar, info) llegan a un
  ; puerto efimero, pero contestan a un envio unicast de la PC y el Firewall (con estado) las admite.
  nsExec::Exec '"$SYSDIR\netsh.exe" advfirewall firewall delete rule name="${NOMBRE} (celulares)"'
  Pop $0
  nsExec::Exec '"$SYSDIR\netsh.exe" advfirewall firewall add rule name="${NOMBRE} (celulares)" dir=in action=allow program="$INSTDIR\${EXE}" enable=yes profile=private,domain protocol=UDP localport=5003 remoteip=localsubnet'
  Pop $0

  WriteRegStr HKLM "Software\AudioWiFiCast" "InstallDir" "$INSTDIR"
  WriteRegStr HKLM "${REGUN}" "DisplayName" "${NOMBRE}"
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
  nsExec::Exec '"$SYSDIR\netsh.exe" advfirewall firewall delete rule name="${NOMBRE} (celulares)"'
  Pop $0
  Delete "$INSTDIR\${EXE}"
  Delete "$INSTDIR\LICENSE"
  Delete "$INSTDIR\THIRD-PARTY-NOTICES.md"
  Delete "$INSTDIR\Uninstall.exe"
  RMDir "$INSTDIR"
  Delete "$DESKTOP\${NOMBRE}.lnk"
  Delete "$SMPROGRAMS\${NOMBRE}\${NOMBRE}.lnk"
  Delete "$SMPROGRAMS\${NOMBRE}\Desinstalar ${NOMBRE}.lnk"
  RMDir "$SMPROGRAMS\${NOMBRE}"
  DeleteRegKey HKLM "${REGUN}"
  DeleteRegKey HKLM "Software\AudioWiFiCast"
  ; Los datos del usuario (celulares emparejados y rutas) quedan en %APPDATA%\audio-wifi-cast
  ; a proposito: si se reinstala, no hay que volver a emparejar.
SectionEnd
