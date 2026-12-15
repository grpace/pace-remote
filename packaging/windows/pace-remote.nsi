; The Windows installer, built by `scripts/package.sh windows` with NSIS
; (zlib license). It is given:
;
;   /DVERSION=0.1.0        the version shown in Windows' list of programs
;   /DFILES=<folder>       the programs and libraries to install
;   /DOUTFILE=<file>       the installer to write
;   /DBRAND=<folder>       the repository's brand/ folder
;
; What it puts on a computer, all of which its uninstaller takes away:
;
;   C:\Program Files\Pace Remote     the programs, SDL3 and FFmpeg (LGPL build)
;   Start menu                       one shortcut, "Pace Remote"
;   Windows' list of programs        the entry that runs the uninstaller
;   Cisco's OpenH264 (optional)      downloaded from Cisco by pace-host.exe
;   Windows Firewall (optional)      the fleet's firewall rules
;   Display driver (optional)        only when turned on in the app; its files
;                                    wait beside the programs until then
;
; The folder is the one `pace share on` runs the service
; from, so installing the service later copies nothing. Sharing itself is
; not started here: a computer shares once it is in a fleet, and the app
; does that. The installer only records which of the two ways the app
; should use (the file "start-as-service" beside the programs).

Unicode true
SetCompressor /SOLID lzma
RequestExecutionLevel admin
ManifestDPIAware true

!include "MUI2.nsh"
!include "nsDialogs.nsh"
!include "LogicLib.nsh"
!include "FileFunc.nsh"
!include "x64.nsh"

!define NAME "Pace Remote"
!define PUBLISHER "Greg.Tech"
!define UNINSTALL_KEY "Software\Microsoft\Windows\CurrentVersion\Uninstall\PaceRemote"
!define SERVICE "PaceRemoteHost"
!define TASK "pace-host"

Name "${NAME}"
OutFile "${OUTFILE}"
InstallDir "$PROGRAMFILES64\${NAME}"
BrandingText "${NAME} ${VERSION}"
VIProductVersion "0.0.0.0"
VIAddVersionKey "ProductName" "${NAME}"
VIAddVersionKey "ProductVersion" "${VERSION}"
VIAddVersionKey "FileVersion" "${VERSION}"
VIAddVersionKey "FileDescription" "${NAME} Setup"
VIAddVersionKey "CompanyName" "${PUBLISHER}"
VIAddVersionKey "LegalCopyright" "Apache License 2.0"

!define MUI_ICON "${BRAND}\icon\pace-remote.ico"
!define MUI_UNICON "${BRAND}\icon\pace-remote.ico"
!define MUI_ABORTWARNING
!define MUI_COMPONENTSPAGE_SMALLDESC
; The brand's dark panel and light tile, in place of NSIS's stock picture.
!define MUI_WELCOMEFINISHPAGE_BITMAP "welcome.bmp"

Var Sharing        ; "service" or "task"
Var SharingService ; the page's two radio buttons
Var SharingTask
Var HadService     ; "1" when the service was running before an upgrade

!define MUI_WELCOMEPAGE_TEXT "This installs the Pace Remote app and the pace command.$\r$\n$\r$\nNothing is shared when it finishes. Only your own devices can open this computer, after you add it to your fleet in the app.$\r$\n$\r$\nYour devices reach it through Tailscale, built in or the app you already have, or on your local network."
!insertmacro MUI_PAGE_WELCOME
!insertmacro MUI_PAGE_LICENSE "${FILES}\LICENSE.txt"
!insertmacro MUI_PAGE_COMPONENTS
Page custom SharingPage SharingLeave
!insertmacro MUI_PAGE_INSTFILES
!define MUI_FINISHPAGE_RUN
!define MUI_FINISHPAGE_RUN_TEXT "Open Pace Remote"
!define MUI_FINISHPAGE_RUN_FUNCTION OpenApp
!insertmacro MUI_PAGE_FINISH

!insertmacro MUI_UNPAGE_CONFIRM
!insertmacro MUI_UNPAGE_INSTFILES

!insertmacro MUI_LANGUAGE "English"

; ---- The page that asks how this computer is shared -------------------------

Function SharingPage
  !insertmacro MUI_HEADER_TEXT "How This Computer Is Shared" "You can change this later in the app, under This Computer."
  nsDialogs::Create 1018
  Pop $0
  ${NSD_CreateRadioButton} 0 0 100% 12u "Start With Windows as a Service (Recommended)"
  Pop $SharingService
  ${NSD_CreateLabel} 12u 14u 96% 34u "Sharing starts before anyone signs in: after a restart your devices see the sign-in screen, and can see and answer the lock screen and Windows' permission prompts. The app asks for an administrator's approval when it turns sharing on."
  Pop $0
  ${NSD_CreateRadioButton} 0 54u 100% 12u "Start When I Sign In"
  Pop $SharingTask
  ${NSD_CreateLabel} 12u 68u 96% 26u "A task in your own account, with no administrator needed. Nothing is shared until you sign in at this computer, and the lock screen and Windows' permission prompts show only as a still picture."
  Pop $0
  ${NSD_CreateLabel} 0 104u 100% 24u "Either way, nothing is shared until this computer is in your fleet: open the app and choose Create a Fleet or Join a Fleet."
  Pop $0
  ${If} $Sharing == "task"
    ${NSD_Check} $SharingTask
  ${Else}
    ${NSD_Check} $SharingService
  ${EndIf}
  nsDialogs::Show
FunctionEnd

Function SharingLeave
  ${NSD_GetState} $SharingTask $0
  ${If} $0 == ${BST_CHECKED}
    StrCpy $Sharing "task"
  ${Else}
    StrCpy $Sharing "service"
  ${EndIf}
FunctionEnd

Function OpenApp
  ; Through Explorer, so the app runs as the person at the desk, not with
  ; the installer's administrator rights.
  Exec '"$WINDIR\explorer.exe" "$INSTDIR\pace-remote.exe"'
FunctionEnd

; ---- Stopping what runs from the folder, before its files change ------------

!macro StopPrograms
  ; The service lets go of pace-host.exe; an upgrade starts it again.
  StrCpy $HadService "0"
  nsExec::ExecToStack 'sc.exe query ${SERVICE}'
  Pop $0
  Pop $1
  ${If} $0 == 0
    StrCpy $HadService "1"
    nsExec::Exec 'sc.exe stop ${SERVICE}'
    Pop $0
    Sleep 3000
  ${EndIf}
  ; The sign-in task's host: the task starts it again within a minute.
  nsExec::Exec 'schtasks.exe /end /tn ${TASK}'
  Pop $0
  nsExec::Exec 'taskkill.exe /f /im pace-remote.exe'
  Pop $0
  nsExec::Exec 'taskkill.exe /f /im pace-viewer.exe'
  Pop $0
  nsExec::Exec 'taskkill.exe /f /im pace-tailnet.exe'
  Pop $0
  ; Every host but what holds kept shells: they outlive an install as they
  ; do an update. Its program is running, so it can only be moved aside.
  nsExec::Exec `powershell.exe -NoProfile -NonInteractive -Command "Get-CimInstance Win32_Process -Filter \"Name='pace-host.exe'\" | Where-Object { $$_.CommandLine -notmatch ' shells --at ' } | ForEach-Object { Stop-Process -Id $$_.ProcessId -Force }"`
  Pop $0
  nsExec::Exec 'taskkill.exe /f /im pace.exe'
  Pop $0
  Sleep 1000
  RMDir /r "$INSTDIR\.pace-remote-held"
  ClearErrors
  Delete "$INSTDIR\pace-host.exe"
  ${If} ${Errors}
    CreateDirectory "$INSTDIR\.pace-remote-held"
    System::Call 'kernel32::GetTickCount()i.r1'
    Rename "$INSTDIR\pace-host.exe" "$INSTDIR\.pace-remote-held\installer-$1-pace-host.exe"
  ${EndIf}
!macroend

; ---- What is installed -----------------------------------------------------

Section "Pace Remote" SecPrograms
  SectionIn RO
  SetRegView 64
  SetShellVarContext all
  !insertmacro StopPrograms
  SetOutPath "$INSTDIR"
  File "${FILES}\pace-remote.exe"
  File "${FILES}\pace.exe"
  File "${FILES}\pace-host.exe"
  File "${FILES}\pace-viewer.exe"
  ; The Tailscale built into Pace Remote, when the build had Go for it.
  File /nonfatal "${FILES}\pace-tailnet.exe"
  ; With the libraries: pace-display.dll, the optional display driver,
  ; which is not installed until a person turns it on (and is left out of
  ; a build made with scripts/package.sh windows --no-driver).
  File "${FILES}\*.dll"
  File /nonfatal "${FILES}\pace-display.inf"
  File "${FILES}\LICENSE.txt"
  File "${FILES}\THIRD_PARTY_NOTICES.md"
  WriteUninstaller "$INSTDIR\uninstall.exe"

  ; Which way the app starts sharing.
  Delete "$INSTDIR\start-as-service"
  ; The firewall section writes it again when it runs.
  Delete "$INSTDIR\firewall-by-installer"
  ${If} $Sharing == "service"
    FileOpen $0 "$INSTDIR\start-as-service" w
    FileWrite $0 "The app starts sharing as the Windows service (chosen in the installer).$\r$\n"
    FileClose $0
  ${EndIf}

  CreateShortcut "$SMPROGRAMS\${NAME}.lnk" "$INSTDIR\pace-remote.exe"

  ; paceremote:// links open the app: an invite to be someone's guest.
  WriteRegStr HKLM "Software\Classes\paceremote" "" "URL:Pace Remote"
  WriteRegStr HKLM "Software\Classes\paceremote" "URL Protocol" ""
  WriteRegStr HKLM "Software\Classes\paceremote\DefaultIcon" "" "$INSTDIR\pace-remote.exe,0"
  WriteRegStr HKLM "Software\Classes\paceremote\shell\open\command" "" '"$INSTDIR\pace-remote.exe" -- "%1"'

  ; Windows' list of installed programs.
  WriteRegStr HKLM "${UNINSTALL_KEY}" "DisplayName" "${NAME}"
  WriteRegStr HKLM "${UNINSTALL_KEY}" "DisplayVersion" "${VERSION}"
  WriteRegStr HKLM "${UNINSTALL_KEY}" "Publisher" "${PUBLISHER}"
  WriteRegStr HKLM "${UNINSTALL_KEY}" "DisplayIcon" "$INSTDIR\pace-remote.exe"
  WriteRegStr HKLM "${UNINSTALL_KEY}" "InstallLocation" "$INSTDIR"
  WriteRegStr HKLM "${UNINSTALL_KEY}" "UninstallString" '"$INSTDIR\uninstall.exe"'
  WriteRegStr HKLM "${UNINSTALL_KEY}" "QuietUninstallString" '"$INSTDIR\uninstall.exe" /S'
  WriteRegStr HKLM "${UNINSTALL_KEY}" "URLInfoAbout" "https://github.com/grpace/pace-remote"
  WriteRegDWORD HKLM "${UNINSTALL_KEY}" "NoModify" 1
  WriteRegDWORD HKLM "${UNINSTALL_KEY}" "NoRepair" 1
  ${GetSize} "$INSTDIR" "/S=0K" $0 $1 $2
  IntFmt $0 "0x%08X" $0
  WriteRegDWORD HKLM "${UNINSTALL_KEY}" "EstimatedSize" "$0"

  ; An upgrade of a computer that shares as the service: start it again.
  ${If} $HadService == "1"
    nsExec::Exec 'sc.exe start ${SERVICE}'
    Pop $0
  ${EndIf}
SectionEnd

Section "OpenH264 Video Codec provided by Cisco Systems, Inc." SecCodec
  ; Never inside this installer: Cisco's binary carries Cisco's H.264 patent
  ; license only when this computer downloads it from Cisco.
  DetailPrint "Downloading Cisco's OpenH264 from ciscobinary.openh264.org..."
  nsExec::ExecToLog '"$INSTDIR\pace-host.exe" openh264 install'
  Pop $0
  ${If} $0 != 0
    DetailPrint "OpenH264 was not downloaded. Later, as administrator: pace share openh264 install"
  ${EndIf}
SectionEnd

Section "Windows Firewall Rules" SecFirewall
  nsExec::ExecToLog '"$INSTDIR\pace-host.exe" firewall --add --ssh'
  Pop $0
  ${If} $0 != 0
    DetailPrint "The firewall rules were not added. Later, as administrator: pace share firewall --add"
  ${Else}
    ; They are the installer's: `pace share off` leaves them.
    FileOpen $1 "$INSTDIR\firewall-by-installer" w
    FileClose $1
  ${EndIf}
SectionEnd

!insertmacro MUI_FUNCTION_DESCRIPTION_BEGIN
  !insertmacro MUI_DESCRIPTION_TEXT ${SecPrograms} "The app and the pace command, with SDL3 and FFmpeg (LGPL)."
  !insertmacro MUI_DESCRIPTION_TEXT ${SecCodec} "Encodes the screen on a computer whose GPU can't. Downloaded from Cisco during the install."
  !insertmacro MUI_DESCRIPTION_TEXT ${SecFirewall} "Lets your devices reach this computer over your tailnet, and ask it for your fleet's list."
!insertmacro MUI_FUNCTION_DESCRIPTION_END

; ---- Options from the command line, for an install nobody watches ----------
;
;   setup.exe /S                 install without questions
;   /SHARING=service|task        which way the app starts sharing (service)
;   /NOCODEC  /NOFIREWALL        leave out an optional piece

Function .onInit
  ${IfNot} ${RunningX64}
    MessageBox MB_ICONSTOP "Pace Remote needs 64-bit Windows."
    Abort
  ${EndIf}
  SetRegView 64
  StrCpy $Sharing "service"
  ${GetParameters} $0
  ClearErrors
  ${GetOptions} $0 "/SHARING=" $1
  ${IfNot} ${Errors}
    ${If} $1 == "task"
      StrCpy $Sharing "task"
    ${EndIf}
  ${EndIf}
  ClearErrors
  ${GetOptions} $0 "/NOCODEC" $1
  ${IfNot} ${Errors}
    SectionSetFlags ${SecCodec} 0
  ${EndIf}
  ClearErrors
  ${GetOptions} $0 "/NOFIREWALL" $1
  ${IfNot} ${Errors}
    SectionSetFlags ${SecFirewall} 0
  ${EndIf}
FunctionEnd

; ---- Taking it all away ----------------------------------------------------

Function un.onInit
  SetRegView 64
FunctionEnd

Section "Uninstall"
  SetRegView 64
  SetShellVarContext all

  ; Sharing first, while pace-host.exe is still here to undo it: the
  ; service (its firewall rules, the Ctrl+Alt+Del policy it changed, and
  ; this computer's key and fleet moved back to their owner's folder), then
  ; the sign-in task of whoever has one.
  DetailPrint "Stopping sharing..."
  nsExec::ExecToLog '"$INSTDIR\pace-host.exe" service uninstall'
  Pop $0
  ; The optional display driver and anything it left, if it was added.
  nsExec::ExecToLog '"$INSTDIR\pace-host.exe" screens --remove'
  Pop $0
  nsExec::Exec 'schtasks.exe /end /tn ${TASK}'
  Pop $0
  nsExec::Exec 'schtasks.exe /delete /tn ${TASK} /f'
  Pop $0
  nsExec::Exec 'taskkill.exe /f /im pace-remote.exe'
  Pop $0
  nsExec::Exec 'taskkill.exe /f /im pace-viewer.exe'
  Pop $0
  nsExec::Exec 'taskkill.exe /f /im pace-tailnet.exe'
  Pop $0
  nsExec::Exec 'taskkill.exe /f /im pace-host.exe'
  Pop $0
  nsExec::Exec 'taskkill.exe /f /im pace.exe'
  Pop $0
  Sleep 1000
  nsExec::ExecToLog '"$INSTDIR\pace-host.exe" firewall --remove'
  Pop $0
  ; The fleet's lines in this account's ~/.ssh/config and ~/.gitconfig.
  nsExec::ExecToLog '"$INSTDIR\pace.exe" ssh --forget'
  Pop $0

  Delete "$SMPROGRAMS\${NAME}.lnk"
  DeleteRegKey HKLM "${UNINSTALL_KEY}"
  DeleteRegKey HKLM "Software\Classes\paceremote"

  ; Everything in the folder is Pace Remote's: the programs, the
  ; libraries, Cisco's OpenH264, and what an update kept for a rollback.
  RMDir /r "$INSTDIR\.pace-remote-staging"
  RMDir /r "$INSTDIR\.pace-remote-previous"
  RMDir /r "$INSTDIR\.pace-remote-held"
  Delete "$INSTDIR\*.exe"
  Delete "$INSTDIR\*.dll"
  Delete "$INSTDIR\*.dll.part"
  Delete "$INSTDIR\pace-display.inf"
  Delete "$INSTDIR\LICENSE.txt"
  Delete "$INSTDIR\THIRD_PARTY_NOTICES.md"
  Delete "$INSTDIR\start-as-service"
  Delete "$INSTDIR\firewall-by-installer"
  RMDir "$INSTDIR"

  ; This computer's key and its place in your fleet stay unless asked
  ; for: they are what makes it the same computer if you install again.
  ${IfNot} ${Silent}
    SetShellVarContext current
    ${If} ${FileExists} "$LOCALAPPDATA\pace-remote\*.*"
      MessageBox MB_YESNO|MB_ICONQUESTION|MB_DEFBUTTON2 "Also delete this computer's keys, settings and its place in your fleet?$\r$\n$\r$\n$LOCALAPPDATA\pace-remote$\r$\n$\r$\nKeep them if you plan to install Pace Remote again. If you delete them, remove this computer from your fleet on another device too." IDNO kept
      RMDir /r "$LOCALAPPDATA\pace-remote"
      kept:
    ${EndIf}
  ${EndIf}
SectionEnd
