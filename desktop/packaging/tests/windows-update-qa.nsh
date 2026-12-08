; Substituted for installerHooks only in the disposable QA candidate.
!include "FileFunc.nsh"

!macro NSIS_HOOK_PREINSTALL
  Push "/TETITUTS_QA_PRECOPY="
  Call TetitutsQaPause
!macroend

!macro TETITUTS_QA_BEFORE_RECEIPT
  Push "/TETITUTS_QA_PAUSE="
  Call TetitutsQaPause
!macroend

Function TetitutsQaPause
  Exch $4
  Push $0
  Push $1
  Push $2
  Push $3
  ${GetParameters} $0
  ClearErrors
  ${GetOptions} $0 $4 $3
  IfErrors qa_continue
  ${GetOptions} $0 "/TETITUTS_RECEIPT=" $1
  IfErrors qa_fail
  ${GetParent} $3 $2
  StrCmp $3 "$2\nsis-paused" 0 qa_fail
  StrCmp $1 "$2\nsis-receipt" 0 qa_fail
  ${GetParent} $2 $1
  ${GetFileName} $1 $0
  StrLen $1 $0
  StrCmp $1 64 0 qa_fail
  System::Call 'shlwapi::StrSpnW(w r0, w "0123456789abcdef") i.r1'
  IntCmp $1 64 0 qa_fail qa_fail
  StrCmp $2 "$APPDATA\local.tetituts.desktop\package-locks\$0\windows-update" 0 qa_fail
  StrCpy $1 $2
  qa_check_dir:
    System::Call 'kernel32::GetFileAttributesW(w r1) i.r0'
    IntOp $0 $0 & 0x410
    IntCmp $0 0x10 0 qa_fail qa_fail
    ${GetParent} $1 $1
    StrCmp $1 "$APPDATA" 0 qa_check_dir
  ReadEnvStr $0 "GITHUB_ACTIONS"
  StrCmp $0 "true" 0 qa_fail
  ReadEnvStr $0 "RUNNER_ENVIRONMENT"
  StrCmp $0 "github-hosted" 0 qa_fail
  System::Call 'kernel32::CreateFileW(w r3, i 0x40000000, i 0, p 0, i 1, i 0x80, p 0) p.r0'
  StrCmp $0 -1 qa_fail
  FileClose $0
  StrCpy $3 900
  qa_wait:
    IfFileExists "$2\nsis-resume" qa_continue
    Sleep 100
    IntOp $3 $3 - 1
    IntCmp $3 0 qa_fail qa_fail qa_wait
  qa_fail:
    SetErrorLevel 2
    Abort "Invalid or expired Tetituts QA checkpoint."
  qa_continue:
    ClearErrors
    Pop $3
    Pop $2
    Pop $1
    Pop $0
    Pop $4
FunctionEnd

!include "${TAURIDIR}\packaging\windows-update.nsh"
