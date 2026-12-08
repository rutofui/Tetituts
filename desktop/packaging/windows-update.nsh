!include "FileFunc.nsh"

!macro NSIS_HOOK_POSTINSTALL
  Push $0
  Push $1
  Push $2
  Push $3
  ${GetParameters} $0
  ClearErrors
  ${GetOptions} $0 "/TETITUTS_RECEIPT=" $1
  IfErrors receipt_done

  ; Accept just the transaction directory for a single package lock.
  ${GetParent} $1 $2
  ${GetParent} $2 $3
  ${GetFileName} $3 $0
  StrLen $3 $0
  StrCmp $3 64 0 receipt_error
  System::Call 'shlwapi::StrSpnW(w r0, w "0123456789abcdef") i.r3'
  IntCmp $3 64 0 receipt_error receipt_error
  StrCmp $1 "$APPDATA\local.tetituts.desktop\package-locks\$0\windows-update\nsis-receipt" 0 receipt_error

  ; Reject reparse points between the trusted profile root and our file.
  StrCpy $3 $2
  receipt_check_dir:
    System::Call 'kernel32::GetFileAttributesW(w r3) i.r0'
    IntOp $0 $0 & 0x410
    IntCmp $0 0x10 0 receipt_error receipt_error
    ${GetParent} $3 $3
    StrCmp $3 "$APPDATA" 0 receipt_check_dir

  ReadRegStr $0 SHCTX "${UNINSTKEY}" "DisplayVersion"
  StrCmp $0 "${VERSION}" 0 receipt_error
  ReadRegStr $0 SHCTX "${UNINSTKEY}" "MainBinaryName"
  StrCmp $0 "${MAINBINARYNAME}.exe" 0 receipt_error
  ReadRegStr $0 SHCTX "${UNINSTKEY}" "InstallLocation"
  StrCmp $0 "$\"$INSTDIR$\"" 0 receipt_error
  ReadRegStr $0 SHCTX "${UNINSTKEY}" "UninstallString"
  StrCmp $0 "$\"$INSTDIR\uninstall.exe$\"" 0 receipt_error

  !ifmacrodef TETITUTS_QA_BEFORE_RECEIPT
    !insertmacro TETITUTS_QA_BEFORE_RECEIPT
  !endif

  ; CREATE_NEW prevents following or overwriting an existing receipt.
  System::Call 'kernel32::CreateFileW(w r1, i 0x40000000, i 0, p 0, i 1, i 0x80, p 0) p.r0'
  StrCmp $0 -1 receipt_error
  ClearErrors
  FileWrite $0 "${VERSION}"
  IfErrors receipt_close_error
  System::Call 'kernel32::FlushFileBuffers(p r0) i.r3'
  FileClose $0
  StrCmp $3 0 receipt_error receipt_done
  receipt_close_error:
    FileClose $0
  receipt_error:
    SetErrorLevel 2
    Abort "Could not write the Tetituts update receipt."
  receipt_done:
    ClearErrors
    Pop $3
    Pop $2
    Pop $1
    Pop $0
!macroend
