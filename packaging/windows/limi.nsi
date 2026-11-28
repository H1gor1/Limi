!include "MUI2.nsh"
!include "FileFunc.nsh"

Unicode True

!ifndef VERSION
  !define VERSION "0.1.0"
!endif
!ifndef REPO_ROOT
  !define REPO_ROOT "..\.."
!endif
!ifndef BINARY
  !define BINARY "${REPO_ROOT}\target\release\limi.exe"
!endif
!ifndef OUTFILE
  !define OUTFILE "${REPO_ROOT}\dist\Limi-${VERSION}-windows-x86_64-setup.exe"
!endif

Name "Limi"
OutFile "${OUTFILE}"
InstallDir "$LOCALAPPDATA\Programs\Limi"
InstallDirRegKey HKCU "Software\Limi" "InstallDir"
RequestExecutionLevel user

SetCompressor /SOLID lzma
ShowInstDetails show
ShowUnInstDetails show

!define MUI_ABORTWARNING
!define MUI_ICON "${REPO_ROOT}\packaging\windows\limi.ico"
!define MUI_UNICON "${REPO_ROOT}\packaging\windows\limi.ico"
!define MUI_FINISHPAGE_RUN "$INSTDIR\limi.exe"
!define MUI_FINISHPAGE_RUN_TEXT "Launch Limi"

!insertmacro MUI_PAGE_WELCOME
!insertmacro MUI_PAGE_LICENSE "${REPO_ROOT}\LICENSE"
!insertmacro MUI_PAGE_COMPONENTS
!insertmacro MUI_PAGE_DIRECTORY
!insertmacro MUI_PAGE_INSTFILES
!insertmacro MUI_PAGE_FINISH

!insertmacro MUI_UNPAGE_CONFIRM
!insertmacro MUI_UNPAGE_INSTFILES

!insertmacro MUI_LANGUAGE "English"

!define UNINSTALL_KEY "Software\Microsoft\Windows\CurrentVersion\Uninstall\Limi"

Section "Limi (required)" SecCore
  SectionIn RO
  SetOutPath "$INSTDIR"
  Delete "$INSTDIR\limi.exe.old"

  File "/oname=limi.exe" "${BINARY}"
  File "${REPO_ROOT}\LICENSE"
  File "${REPO_ROOT}\assets\SourceSans3-OFL.txt"

  WriteUninstaller "$INSTDIR\Uninstall.exe"

  CreateDirectory "$SMPROGRAMS\Limi"
  CreateShortcut "$SMPROGRAMS\Limi\Limi.lnk" "$INSTDIR\limi.exe" "" "$INSTDIR\limi.exe" 0
  CreateShortcut "$SMPROGRAMS\Limi\Uninstall Limi.lnk" "$INSTDIR\Uninstall.exe" "" "$INSTDIR\Uninstall.exe" 0

  WriteRegStr HKCU "Software\Limi" "InstallDir" "$INSTDIR"
  WriteRegStr HKCU "${UNINSTALL_KEY}" "DisplayName" "Limi"
  WriteRegStr HKCU "${UNINSTALL_KEY}" "DisplayVersion" "${VERSION}"
  WriteRegStr HKCU "${UNINSTALL_KEY}" "Publisher" "H1gor1"
  WriteRegStr HKCU "${UNINSTALL_KEY}" "URLInfoAbout" "https://github.com/H1gor1/Limi"
  WriteRegStr HKCU "${UNINSTALL_KEY}" "DisplayIcon" "$INSTDIR\limi.exe,0"
  WriteRegStr HKCU "${UNINSTALL_KEY}" "UninstallString" '"$INSTDIR\Uninstall.exe"'
  WriteRegStr HKCU "${UNINSTALL_KEY}" "QuietUninstallString" '"$INSTDIR\Uninstall.exe" /S'
  WriteRegDWORD HKCU "${UNINSTALL_KEY}" "NoModify" 1
  WriteRegDWORD HKCU "${UNINSTALL_KEY}" "NoRepair" 1

  ${GetSize} "$INSTDIR" "/S=0K" $0 $1 $2
  IntFmt $0 "0x%08X" $0
  WriteRegDWORD HKCU "${UNINSTALL_KEY}" "EstimatedSize" "$0"
SectionEnd

Section "Desktop shortcut" SecDesktop
  CreateShortcut "$DESKTOP\Limi.lnk" "$INSTDIR\limi.exe" "" "$INSTDIR\limi.exe" 0
SectionEnd

!insertmacro MUI_FUNCTION_DESCRIPTION_BEGIN
  !insertmacro MUI_DESCRIPTION_TEXT ${SecCore} "Install the Limi desktop application and Start Menu shortcuts."
  !insertmacro MUI_DESCRIPTION_TEXT ${SecDesktop} "Create a Limi shortcut on your Desktop."
!insertmacro MUI_FUNCTION_DESCRIPTION_END

Section "Uninstall"
  Delete "$INSTDIR\limi.exe"
  Delete "$INSTDIR\limi.exe.old"
  Delete "$INSTDIR\LICENSE"
  Delete "$INSTDIR\SourceSans3-OFL.txt"
  Delete "$INSTDIR\Uninstall.exe"
  RMDir "$INSTDIR"

  Delete "$SMPROGRAMS\Limi\Limi.lnk"
  Delete "$SMPROGRAMS\Limi\Uninstall Limi.lnk"
  RMDir "$SMPROGRAMS\Limi"
  Delete "$DESKTOP\Limi.lnk"

  DeleteRegKey HKCU "${UNINSTALL_KEY}"
  DeleteRegKey HKCU "Software\Limi"
SectionEnd
