; Pixora Windows installer (unsigned) built with NSIS.
; Defines supplied by scripts/package.ps1:
;   BUNDLE_DIR  - directory with the portable bundle contents
;   APP_VERSION - product version (e.g. 1.1.0)
;   OUTFILE     - output installer path
Unicode true

!ifndef BUNDLE_DIR
  !error "BUNDLE_DIR define is required"
!endif
!ifndef APP_VERSION
  !define APP_VERSION "0.0.0"
!endif
!ifndef OUTFILE
  !define OUTFILE "Pixora-Setup.exe"
!endif

Name "Pixora ${APP_VERSION}"
OutFile "${OUTFILE}"
InstallDir "$LOCALAPPDATA\Programs\Pixora"
InstallDirRegKey HKCU "Software\Pixora" "InstallDir"
RequestExecutionLevel user
SetCompressor /SOLID lzma

!include "MUI2.nsh"
!define MUI_ABORTWARNING
!define MUI_FINISHPAGE_RUN "$INSTDIR\pixora-desktop-native.exe"
!define MUI_FINISHPAGE_RUN_TEXT "Launch Pixora"
!define MUI_FINISHPAGE_SHOWREADME "$INSTDIR\README.md"
!define MUI_FINISHPAGE_SHOWREADME_TEXT "Show README"
!define MUI_FINISHPAGE_SHOWREADME_NOTCHECKED

!insertmacro MUI_PAGE_WELCOME
!insertmacro MUI_PAGE_DIRECTORY
!insertmacro MUI_PAGE_INSTFILES
!insertmacro MUI_PAGE_FINISH
!insertmacro MUI_UNPAGE_CONFIRM
!insertmacro MUI_UNPAGE_INSTFILES
!insertmacro MUI_LANGUAGE "English"
!insertmacro MUI_LANGUAGE "Russian"

Section "Pixora" SecMain
  SetOutPath "$INSTDIR"
  File /r "${BUNDLE_DIR}\*.*"
  WriteUninstaller "$INSTDIR\uninstall.exe"

  CreateDirectory "$SMPROGRAMS\Pixora"
  CreateShortcut "$SMPROGRAMS\Pixora\Pixora.lnk" "$INSTDIR\pixora-desktop-native.exe"
  CreateShortcut "$SMPROGRAMS\Pixora\Pixora (App Window).lnk" "$INSTDIR\pixora-desktop.exe" "--app-window"
  CreateShortcut "$SMPROGRAMS\Pixora\Uninstall Pixora.lnk" "$INSTDIR\uninstall.exe"
  CreateShortcut "$DESKTOP\Pixora.lnk" "$INSTDIR\pixora-desktop-native.exe"

  WriteRegStr HKCU "Software\Pixora" "InstallDir" "$INSTDIR"
  WriteRegStr HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\Pixora" "DisplayName" "Pixora"
  WriteRegStr HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\Pixora" "DisplayVersion" "${APP_VERSION}"
  WriteRegStr HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\Pixora" "Publisher" "Pixora"
  WriteRegStr HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\Pixora" "DisplayIcon" "$INSTDIR\pixora-desktop-native.exe"
  WriteRegStr HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\Pixora" "InstallLocation" "$INSTDIR"
  WriteRegStr HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\Pixora" "UninstallString" '"$INSTDIR\uninstall.exe"'
  WriteRegDWORD HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\Pixora" "NoModify" 1
  WriteRegDWORD HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\Pixora" "NoRepair" 1
SectionEnd

Section "Uninstall"
  Delete "$DESKTOP\Pixora.lnk"
  Delete "$SMPROGRAMS\Pixora\Pixora.lnk"
  Delete "$SMPROGRAMS\Pixora\Pixora (App Window).lnk"
  Delete "$SMPROGRAMS\Pixora\Uninstall Pixora.lnk"
  RMDir "$SMPROGRAMS\Pixora"
  RMDir /r "$INSTDIR"
  DeleteRegKey HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\Pixora"
  DeleteRegKey HKCU "Software\Pixora"
SectionEnd
