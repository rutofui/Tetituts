; Substituted for installerHooks only in the disposable QA candidate.
!macro TETITUTS_QA_BEFORE_RECEIPT
  ${GetParameters} $0
  ClearErrors
  ${GetOptions} $0 "/TETITUTS_QA_PAUSE=" $3
  IfErrors qa_continue
  StrCmp $3 "$2\nsis-paused" 0 receipt_error
  ReadEnvStr $0 "GITHUB_ACTIONS"
  StrCmp $0 "true" 0 receipt_error
  ReadEnvStr $0 "RUNNER_ENVIRONMENT"
  StrCmp $0 "github-hosted" 0 receipt_error
  System::Call 'kernel32::CreateFileW(w r3, i 0x40000000, i 0, p 0, i 1, i 0x80, p 0) p.r0'
  StrCmp $0 -1 receipt_error
  FileClose $0
  StrCpy $3 900
  qa_wait:
    IfFileExists "$2\nsis-resume" qa_continue
    Sleep 100
    IntOp $3 $3 - 1
    IntCmp $3 0 receipt_error receipt_error qa_wait
  qa_continue:
!macroend

!include "${__FILEDIR__}/../windows-update.nsh"
