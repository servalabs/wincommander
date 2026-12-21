; Machine-wide WinCommander service lifecycle.
; The encrypted-volume driver is deliberately NOT installed or removed here.
; Its signed payload arrives with the entitled Pro sidecar and is started by
; WinCommanderSvc only when a Vault operation needs it.  This prevents an
; ordinary app update or uninstall from leaving a kernel driver unloading.

!ifdef WC_EXPERIMENTAL_SEARCH_FENCE
!ifndef WC_EXPERIMENTAL_USER_STAGE_ONLY
!error "Search maintenance fencing requires the gated current-user staging installer"
!endif
!endif
!ifdef WC_PAIRED_SETTINGS_LAB
!ifndef WC_PAIRED_SEARCH_RELEASE
!error "Settings migration lab requires paired search maintenance"
!endif
!ifdef WC_EXPERIMENTAL_USER_STAGE_ONLY
!error "Machine settings migration lab cannot use the original-user staging installer"
!endif
!define WC_SETTINGS_LAB_MAINTENANCE "${__FILEDIR__}\install-settings-generation.ps1"
Var WCSettingsIdentityConsent
Var WCSettingsSourceProof
!include "${__FILEDIR__}\settings-identity-consent.nsh"
!endif
!include "TextFunc.nsh"
!include "StrFunc.nsh"
${Using:StrFunc} StrStr
${Using:StrFunc} UnStrStr

!define WC_SERVICE_NAME "WinCommanderSvc"
!define WC_SERVICE_DISPLAY_NAME "WinCommander Service"
!define WC_SERVICE_DESCRIPTION "Runs the administrator-level parts of the WinCommander desktop app, such as Vault mounts, protected settings and scheduled maintenance. WinCommander stops working correctly without it."
; Never resolve system tools through the search path from an elevated installer.
!define WC_SC_EXE "$SYSDIR\sc.exe"
!define WC_NET_EXE "$SYSDIR\net.exe"
!define WC_ICACLS_EXE "$SYSDIR\icacls.exe"
!define WC_SERVICE_PAYLOAD "$INSTDIR\resources\wincommander-svc.exe"
!define WC_SERVICE_EXE "$INSTDIR\wincommander-svc.exe"
!define WC_CALCULATOR_PAYLOAD "$INSTDIR\resources\Calculator.exe"
!define WC_CALCULATOR_EXE "$INSTDIR\Calculator.exe"
!define WC_LIFECYCLE_DIAGNOSTIC_LOG "$INSTDIR\installer-lifecycle.log"
!define WC_LICENCE_RELEASE_RESULT "$INSTDIR\licence-release-result.txt"
!define WC_LEGACY_LAUNCH_MIGRATION "${__FILEDIR__}\migrate-legacy-user-launches.ps1"
!define WC_SCRUB_MENU_MIGRATION "${__FILEDIR__}\migrate-scrub-context-menus.ps1"
!define WC_CLOSE_INSTALLED_APP "${__FILEDIR__}\close-installed-app.ps1"
!define WC_CONFIGURE_ELEVATED_LAUNCHERS "${__FILEDIR__}\configure-elevated-launchers.ps1"
!define WC_MIGRATE_WIPE_TASKS "${__FILEDIR__}\migrate-wipe-tasks.ps1"
!define WC_MIGRATE_SYSTEM_MAINTENANCE_TASKS "${__FILEDIR__}\migrate-system-maintenance-tasks.ps1"
!define WC_GRANT_VAULT_POLICY_GROUP "${__FILEDIR__}\grant-vault-policy-group.ps1"
!define WC_VERIFY_AUTHENTICODE "${__FILEDIR__}\verify-authenticode.ps1"
!define WC_REPAIR_DEFENDER_CLOUD_POLICY "${__FILEDIR__}\repair-defender-cloud-policy.ps1"
!define WC_DOMAIN_POLICY_GUARD "${__FILEDIR__}\..\..\wincmd-shared\scripts\domain-policy-guard.ps1"
!define WC_WIPE_TASK_MODULE "${__FILEDIR__}\..\..\wincmd-shared\scripts\auto-erase.ps1"
!ifdef WC_EXPERIMENTAL_USER_STAGE_ONLY
!define WC_STAGE_ORIGINAL_USER_SETTINGS "${__FILEDIR__}\stage-original-user-settings.ps1"
!define WC_SETTINGS_STAGE_SERVICE "${__FILEDIR__}\settings-stage-service.ps1"
!ifdef WC_EXPERIMENTAL_SEARCH_FENCE
!define WC_HOLD_SEARCH_MAINTENANCE "${__FILEDIR__}\hold-search-maintenance.ps1"
!define WC_SEARCH_MIGRATION_PHASE "${__FILEDIR__}\search-migration-phase.ps1"
Var WCSearchFenceHandle
!endif
Var WCUserStageServiceRunning
!endif
!ifdef WC_PAIRED_SEARCH_RELEASE
!define WC_CHECK_KNOWN_PRO "${__FILEDIR__}\check-known-pro-writers.ps1"
!define WC_PAIRED_SERVICE_CONTROL "${__FILEDIR__}\settings-stage-service.ps1"
Var WCPairedServiceRunning
!endif
!define WC_REPAIR_SHARED_SETTINGS "${__FILEDIR__}\repair-shared-settings.ps1"
!define WC_REPAIR_VAULT_DRIVER_ACCESS "${__FILEDIR__}\..\..\..\tools\repair-vault-driver-access.ps1"
!define WC_UPGRADE_LICENSE_BACKUP "$R5\WinCommander-license_cache.upgrade-backup.json"
; The service advertises this same bounded cleanup interval to SCM while it
; dismounts an active Vault.  The installer must not replace its EXE sooner.
!define WC_SERVICE_STOP_TIMEOUT_SECONDS 135
; `sc delete` only marks a service for deletion.  Wait for SCM to remove that
; record before the update tries to create a service with the same name.
!define WC_SERVICE_DELETE_TIMEOUT_SECONDS 30

!macro WC_SELECT_NATIVE_POWERSHELL target
  ; NSIS is 32-bit even for x64 payloads. Bare powershell.exe consequently
  ; sees only the redirected registry view, leaving native HKLM Run entries.
  ; Use the native host so the helpers inspect both normal and WOW6432Node
  ; paths without changing process-wide filesystem redirection.
  ; Every helper is passed with -ExecutionPolicy Bypass: the scripts are staged
  ; unsigned from this installer, and policy would otherwise refuse -File.
  StrCpy ${target} "$SYSDIR\WindowsPowerShell\v1.0\powershell.exe"
  ${If} ${FileExists} "$WINDIR\Sysnative\WindowsPowerShell\v1.0\powershell.exe"
    StrCpy ${target} "$WINDIR\Sysnative\WindowsPowerShell\v1.0\powershell.exe"
  ${EndIf}
!macroend

; Third-party installers must never run from %TEMP%, which the same user can
; rewrite without elevation between download and execution. Create a fresh,
; randomly named directory that only SYSTEM and Administrators can open.
; CreateDirectoryW fails if the name already exists (CREATE_NEW semantics),
; and standard users cannot rename entries in %WINDIR%\Temp.
!macro WC_CREATE_PRIVATE_STAGING_DIR_OR_ABORT target
  System::Call 'ole32::CoCreateGuid(g .R9) i .R8'
  ${If} $R8 != 0
    Abort "Setup could not create a private staging directory."
  ${EndIf}
  StrCpy ${target} "$WINDIR\Temp\WinCommander-Setup-$R9"
  System::Call 'advapi32::ConvertStringSecurityDescriptorToSecurityDescriptorW(w "D:P(A;OICI;FA;;;SY)(A;OICI;FA;;;BA)", i 1, *p .R8, p 0) i .R9'
  ${If} $R9 == 0
    Abort "Setup could not create a private staging directory."
  ${EndIf}
  System::Call '*(&l4, p R8, i 0) p .R9'
  System::Call 'kernel32::CreateDirectoryW(w "${target}", p R9) i .R7'
  System::Free $R9
  System::Call 'kernel32::LocalFree(p R8)'
  ${If} $R7 == 0
    Abort "Setup could not create a private staging directory."
  ${EndIf}
!macroend

; Runs immediately before the staged installer is executed from the private
; directory, so the verified bytes are the bytes that run.
!macro WC_VERIFY_MICROSOFT_SIGNATURE_OR_ABORT file stagingDir
  File /oname=${stagingDir}\verify-authenticode.ps1 "${WC_VERIFY_AUTHENTICODE}"
  !insertmacro WC_SELECT_NATIVE_POWERSHELL $R8
  nsExec::ExecToStack '"$R8" -NoProfile -NonInteractive -ExecutionPolicy Bypass -File "${stagingDir}\verify-authenticode.ps1" -Path "${file}"'
  Pop $R9
  Pop $R7
  DetailPrint "$R7"
  ${If} $R9 != 0
    RMDir /r "${stagingDir}"
    Abort "The downloaded component is not signed by Microsoft and was not run."
  ${EndIf}
!macroend

!macro WC_WRITE_LIFECYCLE_DIAGNOSTIC stage exit detail
  ; `sc query` contains SCM's STATE, CHECKPOINT and WAIT_HINT on separate
  ; lines. Retain that exact output for post-failure diagnosis.
  FileOpen $R9 "${WC_LIFECYCLE_DIAGNOSTIC_LOG}" a
  FileSeek $R9 0 END
  FileWrite $R9 "stage=${stage} exit=${exit} detail=${detail}$\r$\n"
  FileClose $R9
!macroend

!macro WC_WRITE_SERVICE_QUERY_DIAGNOSTIC stage attempt
  !insertmacro WC_WRITE_LIFECYCLE_DIAGNOSTIC "${stage}-query" "$0" "attempt=${attempt} output=$1"
!macroend

; Resolve machine data from the Windows known-folder API, not inherited
; environment variables. The output remains UTF-16 in the NSIS register.
!macro WC_LOAD_PROGRAMDATA_OR_ABORT stage
  StrCpy $R5 ""
  System::Call 'shell32::SHGetFolderPathW(p 0, i 0x23, p 0, i 0, w .R5) i .r0'
  ${If} $0 != 0
  ${OrIf} $R5 == ""
    !insertmacro WC_WRITE_LIFECYCLE_DIAGNOSTIC "${stage}-programdata" "$0" "Windows machine-data known folder could not be resolved"
    Abort "WinCommander could not locate the Windows machine-data directory. Existing data was retained."
  ${EndIf}
!macroend

; A live desktop app holds wincommander-free.exe open, so Windows correctly
; refuses to replace or delete it. Ask that exact Program Files image to close
; first, then force only that exact image after five seconds. The script uses
; Win32_Process.ExecutablePath matching rather than a broad `/IM` kill.
!macro WC_CLOSE_OWNED_DESKTOP_APP_OR_ABORT stage
  InitPluginsDir
  File /oname=$PLUGINSDIR\wincommander-close-installed-app.ps1 "${WC_CLOSE_INSTALLED_APP}"
  !insertmacro WC_SELECT_NATIVE_POWERSHELL $R8
  nsExec::ExecToStack '"$R8" -NoProfile -NonInteractive -ExecutionPolicy Bypass -File "$PLUGINSDIR\wincommander-close-installed-app.ps1" -ExecutablePath "$INSTDIR\wincommander-free.exe" -GraceSeconds 5 -ForceWaitSeconds 5'
  Pop $0
  Pop $1
  !insertmacro WC_WRITE_LIFECYCLE_DIAGNOSTIC "${stage}-desktop-close" "$0" "$1"
  ${If} $0 != 0
    Abort "WinCommander could not close its installed desktop application. Close it manually and try the update again."
  ${EndIf}
!macroend

; UAC must not be bypassed by a self-elevating executable. The installer runs
; elevated and therefore can register the narrow, Administrators-only Task
; Scheduler launchers that let an Administrator open this exact installed app
; at high integrity without a repeat consent dialog. A standard user remains
; on the normal UAC consent/credential path.
!macro WC_CONFIGURE_ELEVATED_LAUNCHERS
  InitPluginsDir
  File /oname=$PLUGINSDIR\wincommander-configure-elevated-launchers.ps1 "${WC_CONFIGURE_ELEVATED_LAUNCHERS}"
  ; A manually opened setup is also an upgrade when older routes exist.
  ; Preserve legacy OFF in both modes; a fresh machine still defaults to ON.
  !insertmacro WC_SELECT_NATIVE_POWERSHELL $R8
  nsExec::ExecToStack '"$R8" -NoProfile -NonInteractive -ExecutionPolicy Bypass -File "$PLUGINSDIR\wincommander-configure-elevated-launchers.ps1" -ExecutablePath "$INSTDIR\wincommander-free.exe" -PreserveAutostartPreference -DeferAutostartConflict'
  Pop $0
  Pop $1
  !insertmacro WC_WRITE_LIFECYCLE_DIAGNOSTIC "elevated-launchers-configure" "$0" "$1"
  ${If} $0 == 3
    DetailPrint "Automatic startup could not be configured because a task name is already in use. Existing tasks and preferences were kept. Launch WinCommander manually."
  ${ElseIf} $0 != 0
    Abort "WinCommander could not configure its required automatic startup route. See installer-lifecycle.log."
  ${EndIf}
!macroend

; Full uninstall must remove automatic routes before deleting the installed
; payload. The helper verifies action targets before it deletes any task or
; registry value, and reports a conflict rather than removing another app.
!macro WC_REMOVE_AUTOSTART_ROUTES_OR_ABORT stage
  InitPluginsDir
  File /oname=$PLUGINSDIR\wincommander-configure-elevated-launchers.ps1 "${WC_CONFIGURE_ELEVATED_LAUNCHERS}"
  !insertmacro WC_SELECT_NATIVE_POWERSHELL $R8
  nsExec::ExecToStack '"$R8" -NoProfile -NonInteractive -ExecutionPolicy Bypass -File "$PLUGINSDIR\wincommander-configure-elevated-launchers.ps1" -ExecutablePath "$INSTDIR\wincommander-free.exe" -RemoveAutostartRoutes -RemoveManualLauncher -RemoveAutostartPreference'
  Pop $0
  Pop $1
  !insertmacro WC_WRITE_LIFECYCLE_DIAGNOSTIC "${stage}-autostart-cleanup" "$0" "$1"
  ${If} $0 != 0
    Abort "WinCommander could not remove all of its automatic startup routes. See installer-lifecycle.log."
  ${EndIf}
!macroend

; Repair only desktop settings paths. Do not recursively take ownership of
; private service state or replace any existing encrypted contents.
!macro WC_REPAIR_SHARED_MACHINE_DATA_ACL_OR_ABORT stage
  InitPluginsDir
  File /oname=$PLUGINSDIR\wincommander-repair-shared-settings.ps1 "${WC_REPAIR_SHARED_SETTINGS}"
  !insertmacro WC_SELECT_NATIVE_POWERSHELL $R8
  nsExec::ExecToStack '"$R8" -NoProfile -NonInteractive -ExecutionPolicy Bypass -File "$PLUGINSDIR\wincommander-repair-shared-settings.ps1" -DataRoot "$R5\WinCommander"'
  Pop $0
  Pop $1
  !insertmacro WC_WRITE_LIFECYCLE_DIAGNOSTIC "${stage}-shared-settings-repair" "$0" "$1"
  ${If} $0 != 0
    Abort "WinCommander could not verify shared settings permissions. See installer-lifecycle.log."
  ${EndIf}
!macroend

!ifdef WC_EXPERIMENTAL_USER_STAGE_ONLY
Function WC_RestoreUserStageService
  !insertmacro WC_SELECT_NATIVE_POWERSHELL $R8
  nsExec::ExecToStack /TIMEOUT=150000 '"$R8" -NoProfile -NonInteractive -ExecutionPolicy Bypass -File "$PLUGINSDIR\wincommander-settings-stage-service.ps1" -Action Restore'
  Pop $0
  Pop $1
  StrCpy $R6 0
  ${If} $0 == 0
    StrCpy $R6 1
  ${EndIf}
FunctionEnd
!endif

; Invoke only after all installation steps have succeeded.
!macro WC_RELEASE_SEARCH_BEFORE_LAUNCH
  !ifdef WC_EXPERIMENTAL_SEARCH_FENCE
    ${If} $WCSearchFenceHandle != 0
      System::Call 'kernel32::CloseHandle(p $WCSearchFenceHandle) i .r0'
      ${If} $0 == 0
        Abort "The search maintenance lock could not be released. Restart WinCommander after setup closes."
      ${EndIf}
      StrCpy $WCSearchFenceHandle 0
    ${EndIf}
  !endif
!macroend

!macro WC_ABORT_STOP_FAILURE stage message
  !ifdef WC_EXPERIMENTAL_USER_STAGE_ONLY
    !if "${stage}" == "preinstall"
      ${If} $WCUserStageServiceRunning == 1
        Call WC_RestoreUserStageService
        ${If} $R6 != 1
          Abort "The service did not stop safely and could not be restored. Existing app and settings remain in place; restart the service before retrying."
        ${EndIf}
      ${EndIf}
    !endif
  !endif
  Abort "${message}"
!macroend

!ifdef WC_PAIRED_SEARCH_RELEASE
!macro WC_PAIRED_ABORT message
  ${If} $WCPairedServiceRunning == 1
    !insertmacro WC_SELECT_NATIVE_POWERSHELL $R8
    nsExec::ExecToStack /TIMEOUT=150000 '"$R8" -NoProfile -NonInteractive -ExecutionPolicy Bypass -File "$PLUGINSDIR\wincommander-paired-service.ps1" -Action Restore'
    Pop $0
    Pop $1
    ${If} $0 != 0
      Abort "The previous WinCommander service could not be restored. Restart it before retrying setup."
    ${EndIf}
  ${EndIf}
  Abort "${message}"
!macroend
!endif

; `sc stop` returns before SCM has necessarily released the service process.
; Replacing its executable early can fail silently, then leave the next start
; using a stale image. Wait until SCM confirms STOPPED before copying.
!macro WC_STOP_OWNED_SERVICE_OR_ABORT stage scope
  nsExec::ExecToStack '"${WC_SC_EXE}" query ${WC_SERVICE_NAME}'
  Pop $0
  Pop $1
  ${If} $0 == 0
    !insertmacro WC_WRITE_SERVICE_QUERY_DIAGNOSTIC "${stage}" "0/${WC_SERVICE_STOP_TIMEOUT_SECONDS}"
    nsExec::ExecToStack '"${WC_SC_EXE}" stop ${WC_SERVICE_NAME}'
    Pop $0
    Pop $1
    !insertmacro WC_WRITE_LIFECYCLE_DIAGNOSTIC "${stage}-service-stop-request" "$0" "$1"
    ${If} $0 != 0
    ${AndIf} $0 != 1062
    ${AndIf} $0 != 1052
      !insertmacro WC_ABORT_STOP_FAILURE "${stage}" "WinCommander could not stop its existing machine service."
    ${EndIf}
    StrCpy $R8 0
    wc_wait_for_service_stop_${stage}:
      ; Do not shell a pipe through cmd.exe here.  The prior escaped-pipe form
      ; was passed to sc.exe as an option on affected NSIS builds (exit 1639),
      ; making a stopped service look permanently busy and aborting every update.
      ; `sc query` also reports SCM's STATE, CHECKPOINT and WAIT_HINT so the
      ; lifecycle log records the exact shutdown state if support is needed.
      nsExec::ExecToStack '"${WC_SC_EXE}" query ${WC_SERVICE_NAME}'
      Pop $0
      Pop $1
      ; StrFunc creates a separate un.StrStr function for an uninstaller. Use
      ; the matching helper so the same safe stop path compiles in both hooks.
      !if "${scope}" == "un"
        ${UnStrStr} $R7 $1 "STOPPED"
      !else
        ${StrStr} $R7 $1 "STOPPED"
      !endif
      ${If} $0 == 0
      ${AndIf} $R7 != ""
        !insertmacro WC_WRITE_SERVICE_QUERY_DIAGNOSTIC "${stage}" "$R8/${WC_SERVICE_STOP_TIMEOUT_SECONDS}"
        Goto wc_service_stopped_${stage}
      ${ElseIf} $0 == 1060
        ; Another authorized installer/uninstaller may already have removed
        ; the record. There is no executable-owning service left to wait for.
        !insertmacro WC_WRITE_SERVICE_QUERY_DIAGNOSTIC "${stage}" "$R8/${WC_SERVICE_STOP_TIMEOUT_SECONDS}"
        Goto wc_service_stopped_${stage}
      ${EndIf}
      !insertmacro WC_WRITE_SERVICE_QUERY_DIAGNOSTIC "${stage}" "$R8/${WC_SERVICE_STOP_TIMEOUT_SECONDS}"
      ${If} $R8 >= ${WC_SERVICE_STOP_TIMEOUT_SECONDS}
        !insertmacro WC_ABORT_STOP_FAILURE "${stage}" "WinCommander service did not stop within ${WC_SERVICE_STOP_TIMEOUT_SECONDS} seconds."
      ${EndIf}
      DetailPrint "Waiting for WinCommander service to stop ($R8/${WC_SERVICE_STOP_TIMEOUT_SECONDS} seconds; SCM state/checkpoint recorded in installer-lifecycle.log)."
      Sleep 1000
      IntOp $R8 $R8 + 1
      Goto wc_wait_for_service_stop_${stage}
    wc_service_stopped_${stage}:
  ${ElseIf} $0 != 1060
    !insertmacro WC_WRITE_SERVICE_QUERY_DIAGNOSTIC "${stage}" "initial"
    !insertmacro WC_ABORT_STOP_FAILURE "${stage}" "WinCommander could not inspect its existing machine service."
  ${EndIf}
!macroend

; The owned NSIS template upgrades existing NSIS installs in place. A WiX
; migration can run its old uninstaller before this hook, so keep the licence
; fallback for other update paths without relying on it for Pro preservation.
!macro NSIS_HOOK_PREINSTALL
  !ifdef WC_EXPERIMENTAL_USER_STAGE_ONLY
    !if "${INSTALLMODE}" != "currentUser"
      !error "Original-user staging requires currentUser installer mode"
    !endif
  !endif
  ; Start this install's evidence fresh, then retain it through POSTINSTALL so
  ; an update report includes the desktop close and the old-service shutdown.
  Delete "${WC_LIFECYCLE_DIAGNOSTIC_LOG}"
  ; In-place NSIS updates reach this hook before replacing the desktop app,
  ; including releases whose own uninstall hook did not close the app.
  !insertmacro WC_CLOSE_OWNED_DESKTOP_APP_OR_ABORT "preinstall"
  ; Stop with the service's full advertised budget before replacing its
  ; executable. Older service binaries may take longer to dismount a Vault.
  !ifdef WC_EXPERIMENTAL_USER_STAGE_ONLY
    ; Query numeric SCM state using ServiceController, independent of locale.
    InitPluginsDir
    File /oname=$PLUGINSDIR\wincommander-settings-stage-service.ps1 "${WC_SETTINGS_STAGE_SERVICE}"
    !insertmacro WC_SELECT_NATIVE_POWERSHELL $R8
    nsExec::ExecToStack /TIMEOUT=30000 '"$R8" -NoProfile -NonInteractive -ExecutionPolicy Bypass -File "$PLUGINSDIR\wincommander-settings-stage-service.ps1" -Action Status'
    Pop $0
    Pop $1
    StrCpy $WCUserStageServiceRunning 0
    ${If} $0 == 4
      StrCpy $WCUserStageServiceRunning 1
    ${ElseIf} $0 != 1
    ${AndIf} $0 != 0
      Abort "WinCommander could not safely inspect its service before staging."
    ${EndIf}
    nsExec::ExecToStack /TIMEOUT=225000 '"$R8" -NoProfile -NonInteractive -ExecutionPolicy Bypass -File "$PLUGINSDIR\wincommander-settings-stage-service.ps1" -Action Stop'
    Pop $0
    Pop $1
    ${If} $0 != 0
      !insertmacro WC_ABORT_STOP_FAILURE "preinstall" "WinCommander could not stop its service for settings staging."
    ${EndIf}
  !else
    !ifdef WC_PAIRED_SEARCH_RELEASE
      InitPluginsDir
      File /oname=$PLUGINSDIR\wincommander-paired-service.ps1 "${WC_PAIRED_SERVICE_CONTROL}"
      File /oname=$PLUGINSDIR\wincommander-check-pro.ps1 "${WC_CHECK_KNOWN_PRO}"
      !insertmacro WC_SELECT_NATIVE_POWERSHELL $R8
      nsExec::ExecToStack /TIMEOUT=30000 '"$R8" -NoProfile -NonInteractive -ExecutionPolicy Bypass -File "$PLUGINSDIR\wincommander-paired-service.ps1" -Action Status'
      Pop $0
      Pop $1
      StrCpy $WCPairedServiceRunning 0
      ${If} $0 == 4
        StrCpy $WCPairedServiceRunning 1
      ${ElseIf} $0 != 1
      ${AndIf} $0 != 0
        Abort "WinCommander could not inspect its service before updating."
      ${EndIf}
      nsExec::ExecToStack /TIMEOUT=30000 '"$R8" -NoProfile -NonInteractive -ExecutionPolicy Bypass -File "$PLUGINSDIR\wincommander-check-pro.ps1" -InstallDirectory "$INSTDIR"'
      Pop $0
      Pop $1
      ${If} $0 != 0
        Abort "Close WinCommander Pro in all Windows sessions and retry the update."
      ${EndIf}
      nsExec::ExecToStack /TIMEOUT=225000 '"$R8" -NoProfile -NonInteractive -ExecutionPolicy Bypass -File "$PLUGINSDIR\wincommander-paired-service.ps1" -Action Stop'
      Pop $0
      Pop $1
      ${If} $0 != 0
        !insertmacro WC_PAIRED_ABORT "WinCommander could not stop its service before updating."
      ${EndIf}
      nsExec::ExecToStack /TIMEOUT=30000 '"$R8" -NoProfile -NonInteractive -ExecutionPolicy Bypass -File "$PLUGINSDIR\wincommander-check-pro.ps1" -InstallDirectory "$INSTDIR"'
      Pop $0
      Pop $1
      ${If} $0 != 0
        !insertmacro WC_PAIRED_ABORT "Close WinCommander Pro in all Windows sessions and retry the update."
      ${EndIf}
      !ifdef WC_PAIRED_SETTINGS_LAB
        ; Stage only: original settings and F6 identity remain authoritative.
        StrCpy $WCSettingsIdentityConsent 0
        StrCpy $WCSettingsSourceProof ""
        File /oname=$PLUGINSDIR\wincommander-settings-lab.exe "${MAINBINARYSRCPATH}"
        File /oname=$PLUGINSDIR\wincommander-settings-lab.ps1 "${WC_SETTINGS_LAB_MAINTENANCE}"
        !insertmacro WC_SELECT_NATIVE_POWERSHELL $R8
        nsExec::ExecToStack /TIMEOUT=600000 '"$R8" -NoProfile -NonInteractive -ExecutionPolicy Bypass -File "$PLUGINSDIR\wincommander-settings-lab.ps1" -ExecutablePath "$PLUGINSDIR\wincommander-settings-lab.exe" -Action stage'
        Pop $0
        Pop $1
        !insertmacro WC_WRITE_LIFECYCLE_DIAGNOSTIC "settings-lab-stage" "$0" "$1"
        ${If} $0 == 0
        ${OrIf} $0 == 2
        ${OrIf} $0 == 3
          ; Wrapper has strictly validated one 65-character proof line.
          StrCpy $WCSettingsSourceProof $1 65
        ${EndIf}
        ${If} $0 == 2
          !insertmacro WC_REQUEST_SETTINGS_IDENTITY_CONSENT
          ${If} $WCSettingsIdentityConsent != 2
            !insertmacro WC_PAIRED_ABORT "The identity was not changed and existing files were preserved. Contact support if the previous identity is needed."
          ${EndIf}
        ${ElseIf} $0 == 3
          !insertmacro WC_REQUEST_EXISTING_MACHINE_IDENTITY_CONSENT
          ${If} $WCSettingsIdentityConsent != 3
            !insertmacro WC_PAIRED_ABORT "The identity was not changed and existing files were preserved. Contact support if the per-user identity is needed."
          ${EndIf}
        ${ElseIf} $0 != 0
          !insertmacro WC_PAIRED_ABORT "Settings could not be prepared. Existing settings were preserved."
        ${EndIf}
      !endif
    !else
      !insertmacro WC_STOP_OWNED_SERVICE_OR_ABORT "preinstall" ""
    !endif
  !endif
  !ifdef WC_EXPERIMENTAL_SEARCH_FENCE
    ; The helper duplicates verified file and directory handles into this
    ; installer. Only this process acquires and owns the exclusive lock.
    InitPluginsDir
    StrCpy $WCSearchFenceHandle 0
    File /oname=$PLUGINSDIR\wincommander-search-fence.exe "${MAINBINARYSRCPATH}"
    File /oname=$PLUGINSDIR\wincommander-hold-search-maintenance.ps1 "${WC_HOLD_SEARCH_MAINTENANCE}"
    File /oname=$PLUGINSDIR\wincommander-search-migration-phase.ps1 "${WC_SEARCH_MIGRATION_PHASE}"
    ; Prepare a protected empty cache without moving the legacy index.
    !insertmacro WC_SELECT_NATIVE_POWERSHELL $R8
    nsExec::ExecToStack /TIMEOUT=600000 '"$R8" -NoProfile -NonInteractive -ExecutionPolicy Bypass -File "$PLUGINSDIR\wincommander-search-migration-phase.ps1" -Phase stage -ExecutablePath "$PLUGINSDIR\wincommander-search-fence.exe" -InstallDirectory "$INSTDIR"'
    Pop $0
    Pop $1
    ${If} $0 != 0
      !insertmacro WC_ABORT_STOP_FAILURE "preinstall" "WinCommander could not prepare protected search. The existing index remains in place."
    ${EndIf}
    System::Call 'kernel32::GetCurrentProcessId() i .R6'
    !insertmacro WC_SELECT_NATIVE_POWERSHELL $R8
    nsExec::ExecToStack /TIMEOUT=90000 '"$R8" -NoProfile -NonInteractive -ExecutionPolicy Bypass -File "$PLUGINSDIR\wincommander-hold-search-maintenance.ps1" -ExecutablePath "$PLUGINSDIR\wincommander-search-fence.exe" -InstallerProcessId $R6'
    Pop $0
    Pop $1
    ${If} $0 == 0
      ; nsExec returns a newline-terminated decimal handle owned by this process.
      ${TrimNewLines} "$1" $R5
      StrCpy $WCSearchFenceHandle $R5
      System::Call '*(i 0, i 0, i 0, i 0, i 0) p.r0'
      ${If} $0 != 0
        System::Call 'kernel32::LockFileEx(p $R5, i 3, i 0, i -1, i -1, p r0) i .r1'
        System::Free $0
        StrCpy $0 $1
      ${EndIf}
    ${Else}
      StrCpy $0 0
    ${EndIf}
    ${If} $0 != 1
      !insertmacro WC_ABORT_STOP_FAILURE "preinstall" "Search maintenance could not start. The existing index remains in place."
    ${EndIf}
    !insertmacro WC_SELECT_NATIVE_POWERSHELL $R8
    nsExec::ExecToStack /TIMEOUT=600000 '"$R8" -NoProfile -NonInteractive -ExecutionPolicy Bypass -File "$PLUGINSDIR\wincommander-search-migration-phase.ps1" -Phase verify-staged -ExecutablePath "$PLUGINSDIR\wincommander-search-fence.exe" -InstallDirectory "$INSTDIR"'
    Pop $0
    Pop $1
    ${If} $0 != 0
      !insertmacro WC_ABORT_STOP_FAILURE "preinstall" "Protected search verification failed. The existing index remains in place."
    ${EndIf}
  !endif
  !ifdef WC_EXPERIMENTAL_USER_STAGE_ONLY
    ; User settings remain in their original authoritative store.
    InitPluginsDir
    File /oname=$PLUGINSDIR\wincommander-settings-stage.exe "${MAINBINARYSRCPATH}"
    File /oname=$PLUGINSDIR\wincommander-stage-original-user-settings.ps1 "${WC_STAGE_ORIGINAL_USER_SETTINGS}"
    !insertmacro WC_SELECT_NATIVE_POWERSHELL $R8
    nsExec::ExecToStack /TIMEOUT=600000 '"$R8" -NoProfile -NonInteractive -ExecutionPolicy Bypass -File "$PLUGINSDIR\wincommander-stage-original-user-settings.ps1" -ExecutablePath "$PLUGINSDIR\wincommander-settings-stage.exe" -InstallDirectory "$INSTDIR"'
    Pop $0
    Pop $1
    !insertmacro WC_WRITE_LIFECYCLE_DIAGNOSTIC "user-settings-stage" "$0" "$1"
    ${If} $0 != 0
      !insertmacro WC_ABORT_STOP_FAILURE "preinstall" "WinCommander could not stage user settings. Existing app and settings remain in place."
    ${EndIf}
  !endif
  !insertmacro WC_LOAD_PROGRAMDATA_OR_ABORT "preinstall"
  IfFileExists "$R5\WinCommander\license_cache.json" 0 wc_no_upgrade_license_to_backup
    ClearErrors
    CopyFiles /SILENT "$R5\WinCommander\license_cache.json" "${WC_UPGRADE_LICENSE_BACKUP}"
    IfErrors 0 wc_no_upgrade_license_to_backup
      DetailPrint "Warning: WinCommander could not make the upgrade licence backup."
  wc_no_upgrade_license_to_backup:
!macroend

!macro WC_DELETE_OWNED_SERVICE_OR_ABORT stage
  nsExec::ExecToStack '"${WC_SC_EXE}" delete ${WC_SERVICE_NAME}'
  Pop $0
  Pop $1
  !insertmacro WC_WRITE_LIFECYCLE_DIAGNOSTIC "${stage}-service-delete-request" "$0" "$1"
  ${If} $0 != 0
  ${AndIf} $0 != 1060
    Abort "WinCommander could not remove its machine service."
  ${EndIf}
  ${If} $0 == 1060
    Goto wc_service_deleted_${stage}
  ${EndIf}
  StrCpy $R8 0
  wc_wait_for_service_delete_${stage}:
    nsExec::ExecToStack '"${WC_SC_EXE}" query ${WC_SERVICE_NAME}'
    Pop $0
    Pop $1
    ${If} $0 == 1060
      !insertmacro WC_WRITE_SERVICE_QUERY_DIAGNOSTIC "${stage}-delete" "$R8/${WC_SERVICE_DELETE_TIMEOUT_SECONDS}"
      Goto wc_service_deleted_${stage}
    ${EndIf}
    !insertmacro WC_WRITE_SERVICE_QUERY_DIAGNOSTIC "${stage}-delete" "$R8/${WC_SERVICE_DELETE_TIMEOUT_SECONDS}"
    ${If} $R8 >= ${WC_SERVICE_DELETE_TIMEOUT_SECONDS}
      Abort "WinCommander service deletion did not finish within ${WC_SERVICE_DELETE_TIMEOUT_SECONDS} seconds."
    ${EndIf}
    Sleep 1000
    IntOp $R8 $R8 + 1
    Goto wc_wait_for_service_delete_${stage}
  wc_service_deleted_${stage}:
!macroend

; A true product uninstall must release the server-side device seat before it
; removes the local signed token. `/UPDATE` deliberately skips this macro so an
; in-place upgrade never consumes/requires another activation. It runs FIRST in
; PREUNINSTALL, before the desktop app is closed and before the machine service
; is stopped or deleted, so a refusal leaves a fully working installation. The
; release needs only the installed exe and the ProgramData licence cache; the
; classical path does not relay through the service.
; The executable reports `code=<n>; reason=<token>; http=<status|none>;
; message=<text>` in a file (a GUI-subsystem exe may have no stdout pipe here).
; Exit codes: 2 offline, 3 server (reason server_unavailable = 429/408/5xx,
; server_rejected = other HTTP), 4 cache unreadable, 5 not administrator, 6 other.
;   2, 3+server_unavailable : result uncertain; an interactive user may continue
;   4                       : no usable local licence to release; continue
;   3+server_rejected, 5, 6, launch failure : abort (security-relevant or unknown)
; A silent uninstall never continues past an unconfirmed release.
!macro WC_RELEASE_LICENSE_SEAT_OR_ABORT
  IfFileExists "$INSTDIR\wincommander-free.exe" 0 wc_license_release_missing
    DetailPrint "Releasing this device's licence seat..."
    Delete "${WC_LICENCE_RELEASE_RESULT}"
    nsExec::ExecToStack '"$INSTDIR\wincommander-free.exe" --release-license-seat'
    Pop $0
    Pop $1
    StrCpy $R6 ""
    ClearErrors
    FileOpen $R7 "${WC_LICENCE_RELEASE_RESULT}" r
    ${IfNot} ${Errors}
      FileRead $R7 $R6
      FileClose $R7
    ${EndIf}
    Delete "${WC_LICENCE_RELEASE_RESULT}"
    ${If} $R6 == ""
      StrCpy $R6 "$1"
    ${EndIf}
    StrCpy $R6 $R6 200
    !insertmacro WC_WRITE_LIFECYCLE_DIAGNOSTIC "uninstall-license-release" "$0" "$R6"
    ${If} $0 == 0
      Goto wc_license_release_done
    ${EndIf}
    ; $R7 = human-readable reason: the text after "message=", else the raw output.
    ${UnStrStr} $R7 $R6 "message="
    ${If} $R7 == ""
      StrCpy $R7 "$R6"
    ${Else}
      StrCpy $R7 $R7 "" 8
    ${EndIf}
    ${If} $R7 == ""
      StrCpy $R7 "exit code $0"
    ${EndIf}
    ${If} $0 == 4
      DetailPrint "No usable local licence record was found to release; continuing."
      Goto wc_license_release_done
    ${EndIf}
    ${If} $0 == 2
      Goto wc_license_release_uncertain
    ${EndIf}
    ${If} $0 == 3
      ${UnStrStr} $R8 $R6 "reason=server_unavailable"
      ${If} $R8 != ""
        Goto wc_license_release_uncertain
      ${EndIf}
    ${EndIf}
    Goto wc_license_release_abort
  wc_license_release_uncertain:
    IfSilent wc_license_release_abort
    MessageBox MB_YESNO|MB_ICONEXCLAMATION|MB_DEFBUTTON2 "Could not confirm release of this device's licence seat ($R7).$\r$\n$\r$\nYou can continue uninstalling and release the device later from your WinCommander account, or cancel and retry.$\r$\n$\r$\nContinue uninstalling?" IDNO wc_license_release_abort
    !insertmacro WC_WRITE_LIFECYCLE_DIAGNOSTIC "uninstall-license-release-continue" "$0" "user continued without confirmed release"
    Goto wc_license_release_done
  wc_license_release_abort:
    Abort "WinCommander could not confirm release of this device's licence seat, so nothing was removed. Reason: $R7. Connect to the internet and retry the uninstall, or use Deactivate device from WinCommander first."
  wc_license_release_done:
  wc_license_release_missing:
!macroend

!macro NSIS_HOOK_POSTINSTALL
  !insertmacro WC_LOAD_PROGRAMDATA_OR_ABORT "postinstall"
  !insertmacro WC_REPAIR_SHARED_MACHINE_DATA_ACL_OR_ABORT "postinstall"
  IfFileExists "${WC_CALCULATOR_PAYLOAD}" wc_calculator_payload_ok 0
    Abort "The Calculator launcher is missing from this setup."
  wc_calculator_payload_ok:
  System::Call 'kernel32::CopyFileW(w "${WC_CALCULATOR_PAYLOAD}", w "${WC_CALCULATOR_EXE}", i 0) i .R8'
  ${If} $R8 == 0
    Abort "The Calculator launcher could not be installed."
  ${EndIf}
  ; An existing Pro driver may have a protected, empty DACL. Run the pinned
  ; verifier only when its engine directory exists; a file-level existence
  ; check can fail under that DACL. This never downloads or starts a driver.
  IfFileExists "$R5\WinCommander\bin\engine" 0 wc_no_driver_access_repair
    InitPluginsDir
    File /oname=$PLUGINSDIR\wincommander-repair-vault-driver-access.ps1 "${WC_REPAIR_VAULT_DRIVER_ACCESS}"
    !insertmacro WC_SELECT_NATIVE_POWERSHELL $R8
    nsExec::ExecToStack '"$R8" -NoProfile -NonInteractive -ExecutionPolicy Bypass -File "$PLUGINSDIR\wincommander-repair-vault-driver-access.ps1"'
    Pop $0
    Pop $1
    ${If} $0 != 0
      !insertmacro WC_WRITE_LIFECYCLE_DIAGNOSTIC "vault-driver-access-repair" "$0" "$1"
      DetailPrint "Warning: WinCommander could not verify the existing Vault driver access."
    ${EndIf}
  wc_no_driver_access_repair:
  ; An existing Pro image needs the administrator-written record the service
  ; checks before it starts Pro. Installs made before that record existed get
  ; it here, once the new executable is in place. Never fatal and never
  ; downloads: an image this build does not trust is left for the Settings
  ; reinstall, and the exit code (3) is only logged.
  IfFileExists "$R5\WinCommander\bin\wincommander-pro.exe" 0 wc_no_pro_record
    nsExec::ExecToStack /TIMEOUT=120000 '"$INSTDIR\wincommander-free.exe" --verify-pro-install'
    Pop $0
    Pop $1
    ${If} $0 != 0
      !insertmacro WC_WRITE_LIFECYCLE_DIAGNOSTIC "pro-install-record" "$0" "$1"
      DetailPrint "Warning: WinCommander could not verify the installed Pro module. Reinstall Pro from Settings if Vault stops working."
    ${EndIf}
  wc_no_pro_record:
  ; Prefer the normal preserved token. Only restore this fallback if an older
  ; uninstaller lost it; never overwrite a freshly activated/repaired token.
  IfFileExists "$R5\WinCommander\license_cache.json" wc_remove_upgrade_license_backup 0
    IfFileExists "${WC_UPGRADE_LICENSE_BACKUP}" 0 wc_remove_upgrade_license_backup
      ClearErrors
      CopyFiles /SILENT "${WC_UPGRADE_LICENSE_BACKUP}" "$R5\WinCommander\license_cache.json"
      IfErrors 0 wc_remove_upgrade_license_backup
        !insertmacro WC_WRITE_LIFECYCLE_DIAGNOSTIC "upgrade-license-restore" "failed" "${WC_UPGRADE_LICENSE_BACKUP}"
  wc_remove_upgrade_license_backup:
    Delete "${WC_UPGRADE_LICENSE_BACKUP}"
  IfFileExists "${WC_SERVICE_PAYLOAD}" wc_service_payload_ok 0
    !insertmacro WC_WRITE_LIFECYCLE_DIAGNOSTIC "service-payload" "missing" "${WC_SERVICE_PAYLOAD}"
    Abort "The WinCommander service payload is missing; the installation was not completed."
  wc_service_payload_ok:
  ; Stop the existing service before replacing its owned executable. The
  ; separately entitled Pro helper is installed on demand and is never bundled
  ; into, replaced by, or required for a Free installer update.
  !insertmacro WC_STOP_OWNED_SERVICE_OR_ABORT "install" ""
  ; Keep the service beside the protected app executable. The service's peer
  ; authorization derives this exact install root, so do not run it from a
  ; mutable user profile or ProgramData download directory.
  System::Call 'kernel32::CopyFileW(w "${WC_SERVICE_PAYLOAD}", w "${WC_SERVICE_EXE}", i 0) i .R8'
  ${If} $R8 == 0
    !insertmacro WC_WRITE_LIFECYCLE_DIAGNOSTIC "service-copy" "failed" "${WC_SERVICE_PAYLOAD}"
    Abort "WinCommander could not install its machine-service executable."
  ${EndIf}
  nsExec::ExecToStack '"${WC_SC_EXE}" create ${WC_SERVICE_NAME} binPath= "\$\"${WC_SERVICE_EXE}\$\"" start= auto obj= LocalSystem DisplayName= "${WC_SERVICE_DISPLAY_NAME}"'
  Pop $0
  Pop $1
  ${If} $0 != 0
  ${AndIf} $0 != 1073
    !insertmacro WC_WRITE_LIFECYCLE_DIAGNOSTIC "service-create" "$0" "$1"
    Abort "WinCommander could not register its machine service."
  ${EndIf}
  nsExec::ExecToStack '"${WC_SC_EXE}" config ${WC_SERVICE_NAME} binPath= "\$\"${WC_SERVICE_EXE}\$\"" start= auto obj= LocalSystem DisplayName= "${WC_SERVICE_DISPLAY_NAME}"'
  Pop $0
  Pop $1
  ${If} $0 != 0
    !insertmacro WC_WRITE_LIFECYCLE_DIAGNOSTIC "service-config" "$0" "$1"
    Abort "WinCommander could not configure its machine service."
  ${EndIf}
  ; The description is informational; a failure must not cancel an update.
  nsExec::ExecToStack '"${WC_SC_EXE}" description ${WC_SERVICE_NAME} "${WC_SERVICE_DESCRIPTION}"'
  Pop $0
  Pop $1
  ${If} $0 != 0
    !insertmacro WC_WRITE_LIFECYCLE_DIAGNOSTIC "service-description" "$0" "$1"
  ${EndIf}
  !ifdef WC_PAIRED_SETTINGS_LAB
    ; The new desktop and service are installed, but the service is stopped.
    ; Re-read and authenticate the source before selecting the new generation.
    !insertmacro WC_SELECT_NATIVE_POWERSHELL $R8
    nsExec::ExecToStack /TIMEOUT=600000 '"$R8" -NoProfile -NonInteractive -ExecutionPolicy Bypass -File "$PLUGINSDIR\wincommander-settings-lab.ps1" -ExecutablePath "$INSTDIR\wincommander-free.exe" -Action install -SourceProof "$WCSettingsSourceProof"'
    Pop $0
    Pop $1
    !insertmacro WC_WRITE_LIFECYCLE_DIAGNOSTIC "settings-lab-select" "$0" "$1"
    ${If} $0 == 2
      !insertmacro WC_CHECK_NEW_IDENTITY_CONSENT $R6
      ${If} $R6 != 1
        Abort "The device identity requires confirmation. Setup is incomplete and WinCommander may not start. Existing files were preserved; retry setup to review the choice."
      ${EndIf}
      !insertmacro WC_SELECT_NATIVE_POWERSHELL $R8
      nsExec::ExecToStack /TIMEOUT=600000 '"$R8" -NoProfile -NonInteractive -ExecutionPolicy Bypass -File "$PLUGINSDIR\wincommander-settings-lab.ps1" -ExecutablePath "$INSTDIR\wincommander-free.exe" -Action new-identity -ConfirmNewIdentity'
      Pop $0
      Pop $1
      !insertmacro WC_WRITE_LIFECYCLE_DIAGNOSTIC "settings-lab-new-identity" "$0" "$1"
      ${If} $0 != 0
        Abort "Setup is incomplete and WinCommander may not start. A new identity may have been created; close WinCommander and Pro in all Windows sessions and retry setup to check. Existing files were preserved."
      ${EndIf}
      !insertmacro WC_SELECT_NATIVE_POWERSHELL $R8
      nsExec::ExecToStack /TIMEOUT=600000 '"$R8" -NoProfile -NonInteractive -ExecutionPolicy Bypass -File "$PLUGINSDIR\wincommander-settings-lab.ps1" -ExecutablePath "$INSTDIR\wincommander-free.exe" -Action stage'
      Pop $0
      Pop $1
      !insertmacro WC_WRITE_LIFECYCLE_DIAGNOSTIC "settings-lab-recheck" "$0" "$1"
      ${If} $0 != 3
        Abort "The new identity could not be verified. Existing data was preserved; retry setup."
      ${EndIf}
      StrCpy $R6 $1 1
      ${If} $R6 != "A"
        Abort "The new identity's selected settings could not be verified. Existing data was preserved; retry setup."
      ${EndIf}
      StrCpy $WCSettingsSourceProof $1 65
      !insertmacro WC_SELECT_NATIVE_POWERSHELL $R8
      nsExec::ExecToStack /TIMEOUT=600000 '"$R8" -NoProfile -NonInteractive -ExecutionPolicy Bypass -File "$PLUGINSDIR\wincommander-settings-lab.ps1" -ExecutablePath "$INSTDIR\wincommander-free.exe" -Action install -SourceProof "$WCSettingsSourceProof"'
      Pop $0
      Pop $1
      !insertmacro WC_WRITE_LIFECYCLE_DIAGNOSTIC "settings-lab-select-retry" "$0" "$1"
    ${EndIf}
    ${If} $0 != 0
      Abort "Protected settings could not be selected. Existing settings were preserved; retry setup before starting WinCommander."
    ${EndIf}
  !endif
  nsExec::ExecToStack '"${WC_SC_EXE}" start ${WC_SERVICE_NAME}'
  Pop $0
  Pop $1
  ${If} $0 != 0
  ${AndIf} $0 != 1056
    !insertmacro WC_WRITE_LIFECYCLE_DIAGNOSTIC "service-start" "$0" "$1"
    Abort "WinCommander could not start its machine service."
  ${EndIf}
  !ifdef WC_PAIRED_SETTINGS_LAB
    ; A successful start request does not mean the service actually reached
    ; RUNNING. Do not claim the settings upgrade completed until it does.
    !insertmacro WC_SELECT_NATIVE_POWERSHELL $R8
    nsExec::ExecToStack /TIMEOUT=150000 '"$R8" -NoProfile -NonInteractive -ExecutionPolicy Bypass -File "$PLUGINSDIR\wincommander-paired-service.ps1" -Action Restore'
    Pop $0
    Pop $1
    !insertmacro WC_WRITE_LIFECYCLE_DIAGNOSTIC "settings-lab-service-running" "$0" "$1"
    ${If} $0 != 0
      Abort "WinCommander service did not start. Existing settings were preserved; retry setup."
    ${EndIf}
  !endif

  !insertmacro WC_CONFIGURE_ELEVATED_LAUNCHERS

  ; Rename only verified, owned wipe tasks; never run the wipe actions.
  File /oname=$PLUGINSDIR\migrate-wipe-tasks.ps1 "${WC_MIGRATE_WIPE_TASKS}"
  File /oname=$PLUGINSDIR\auto-erase.ps1 "${WC_WIPE_TASK_MODULE}"
  !insertmacro WC_SELECT_NATIVE_POWERSHELL $R8
  nsExec::ExecToStack '"$R8" -NoProfile -NonInteractive -ExecutionPolicy Bypass -File "$PLUGINSDIR\migrate-wipe-tasks.ps1" -ModulePath "$PLUGINSDIR\auto-erase.ps1"'
  Pop $0
  Pop $1
  !insertmacro WC_WRITE_LIFECYCLE_DIAGNOSTIC "wipe-tasks-migration" "$0" "$1"
  ; Task-name migration is best effort. A locked/running old task must never
  ; abort setup; it remains functional and WinCommander retries later.
  ${If} $0 != 0
    DetailPrint "Scheduled-cleanup task migration deferred; setup will continue."
  ${EndIf}

  ; Move 3.6.x "\System Maintenance\SM-*" tasks to the admin-only
  ; \WinCommander\ folder under descriptive names; remove the old folder if empty.
  File /oname=$PLUGINSDIR\wincommander-migrate-system-maintenance-tasks.ps1 "${WC_MIGRATE_SYSTEM_MAINTENANCE_TASKS}"
  !insertmacro WC_SELECT_NATIVE_POWERSHELL $R8
  nsExec::ExecToStack '"$R8" -NoProfile -NonInteractive -ExecutionPolicy Bypass -File "$PLUGINSDIR\wincommander-migrate-system-maintenance-tasks.ps1"'
  Pop $0
  Pop $1
  !insertmacro WC_WRITE_LIFECYCLE_DIAGNOSTIC "task-folder-migration" "$0" "$1"
  ${If} $0 != 0
    DetailPrint "WinCommander task migration deferred; setup will continue."
  ${EndIf}

  ; Remove the Defender cloud-protection policy older Block Telemetry versions
  ; wrote, so Windows Security is user-controllable again. Native host: the
  ; policy lives in the 64-bit registry view.
  File /oname=$PLUGINSDIR\wincommander-repair-defender-cloud-policy.ps1 "${WC_REPAIR_DEFENDER_CLOUD_POLICY}"
  File /oname=$PLUGINSDIR\wincommander-domain-policy-guard.ps1 "${WC_DOMAIN_POLICY_GUARD}"
  !insertmacro WC_SELECT_NATIVE_POWERSHELL $R8
  nsExec::ExecToStack '"$R8" -NoProfile -NonInteractive -ExecutionPolicy Bypass -File "$PLUGINSDIR\wincommander-repair-defender-cloud-policy.ps1"'
  Pop $0
  Pop $1
  !insertmacro WC_WRITE_LIFECYCLE_DIAGNOSTIC "defender-cloud-policy-repair" "$0" "$1"

  ; Move every existing local profile away from the obsolete per-user binary.
  ; This is an elevated, machine-wide migration: it changes only shortcuts and
  ; old executable payloads, and never removes profile-owned settings/caches.
  InitPluginsDir
  File /oname=$PLUGINSDIR\wincommander-migrate-legacy-user-launches.ps1 "${WC_LEGACY_LAUNCH_MIGRATION}"
  !insertmacro WC_SELECT_NATIVE_POWERSHELL $R8
  nsExec::ExecToStack '"$R8" -NoProfile -NonInteractive -ExecutionPolicy Bypass -File "$PLUGINSDIR\wincommander-migrate-legacy-user-launches.ps1" -SharedExecutable "$INSTDIR\wincommander-free.exe"'
  Pop $0
  Pop $1
  !insertmacro WC_WRITE_LIFECYCLE_DIAGNOSTIC "legacy-launch-migration" "$0" "$1"
  ${If} $0 != 0
    Abort "WinCommander could not remove legacy automatic startup routes. See installer-lifecycle.log."
  ${EndIf}

  File /oname=$PLUGINSDIR\wincommander-migrate-scrub-context-menus.ps1 "${WC_SCRUB_MENU_MIGRATION}"
  !insertmacro WC_SELECT_NATIVE_POWERSHELL $R8
  nsExec::ExecToStack '"$R8" -NoProfile -NonInteractive -ExecutionPolicy Bypass -File "$PLUGINSDIR\wincommander-migrate-scrub-context-menus.ps1" -SharedExecutable "$INSTDIR\wincommander-free.exe"'
  Pop $0
  Pop $1
  !insertmacro WC_WRITE_LIFECYCLE_DIAGNOSTIC "scrub-context-menu-migration" "$0" "$1"
  ${If} $0 != 0
    DetailPrint "Some Scrub menus were preserved or deferred. Start the installed WinCommander in the affected account to refresh its menu."
  ${EndIf}

  ; Vault-policy changes are authorized by a dedicated local group, not by
  ; whether the desktop process happened to be elevated. Give the installing
  ; account a direct membership: a nested Administrators group is marked
  ; deny-only in a non-elevated UAC token and would send the app back to an
  ; unnecessary credential prompt. Other users remain unable to alter policy
  ; until a device administrator explicitly grants them this group.
  nsExec::ExecToStack '"${WC_NET_EXE}" localgroup "WinCommander Vault Policy Administrators" /add'
  Pop $0
  Pop $1
  ${If} $0 != 0
  ${AndIf} $0 != 1379
    !insertmacro WC_WRITE_LIFECYCLE_DIAGNOSTIC "vault-policy-group-create" "$0" "$1"
    ; Vault policy delegation is optional. A domain/local policy may forbid
    ; local-group creation, but that must never cancel a normal app update.
    DetailPrint "Warning: Vault policy administrator group was not created."
  ${EndIf}
  ; Grant by the installing token's SID. No account name or environment
  ; variable is ever placed on a command line.
  File /oname=$PLUGINSDIR\wincommander-grant-vault-policy-group.ps1 "${WC_GRANT_VAULT_POLICY_GROUP}"
  !insertmacro WC_SELECT_NATIVE_POWERSHELL $R8
  nsExec::ExecToStack '"$R8" -NoProfile -NonInteractive -ExecutionPolicy Bypass -File "$PLUGINSDIR\wincommander-grant-vault-policy-group.ps1"'
  Pop $0
  Pop $1
  ${If} $0 != 0
    !insertmacro WC_WRITE_LIFECYCLE_DIAGNOSTIC "vault-policy-group-grant" "$0" "$1"
    DetailPrint "Warning: Vault policy administration was not granted to this account."
  ${EndIf}
!macroend

; Full uninstall only: registry state that belongs to a product that is going
; away and that nothing will maintain afterwards.
;
;   * FleetPolicy: the values the Fleet machine agent delivered. With the agent
;     task removed, a reinstall before re-enrolment would otherwise start with
;     stale Fleet policy. Only this subkey goes. The Group Policy key
;     (SOFTWARE\Policies\ServaLabs\WinCommander) belongs to the domain
;     administrator and is never touched, and the parent
;     SOFTWARE\ServaLabs\WinCommander keeps its licence and update anti-rollback
;     anchors, which must outlive an uninstall just as the licence token does.
;   * HiddenMode and CalculatorMode: write-only mode flags the app republishes at
;     every start. Nothing reads them. SOFTWARE\WinCommander also holds the
;     snapshots the app needs to revert the tweaks and device blocks it applied,
;     so only these two values are removed and the key itself only if that left
;     it empty (never a recursive delete).
;
; The app writes these in the native 64-bit view. NSIS is a 32-bit process, so the
; view is pinned here and the previous one is restored for the generated section
; that follows (its uninstall entry lives in the view SetContext chose).
; Everything is a no-op when the key or value is absent. The hive and key names
; are parameters only so a test can aim the real macro at a scratch key.
!macro WC_CLEAR_MACHINE_REGISTRY_STATE hive fleetPolicyKey modeFlagsKey
  SetRegView 64
  DeleteRegKey ${hive} "${fleetPolicyKey}"
  DeleteRegValue ${hive} "${modeFlagsKey}" "HiddenMode"
  DeleteRegValue ${hive} "${modeFlagsKey}" "CalculatorMode"
  DeleteRegKey /ifempty ${hive} "${modeFlagsKey}"
  SetRegView lastused
!macroend

; The IShellLink target of a shortcut, left on the stack ("" when it cannot be
; read). Same COM pattern and SLGP_RAWPATH flag as IsShortcutTarget, which cannot
; return the path. A 32-bit process is still handed "C:\Program Files (x86)\..." for
; a 64-bit Program Files target, so callers must treat both spellings alike.
!macro WC_GET_SHORTCUT_TARGET shortcut
  ; Clobbers $0-$3 like IsShortcutTarget does. The result is pushed.
  StrCpy $3 ""
  !insertmacro ComHlpr_CreateInProcInstance ${CLSID_ShellLink} ${IID_IShellLink} r0 ""
  ${If} $0 P<> 0
    ${IUnknown::QueryInterface} $0 '("${IID_IPersistFile}", .r1)'
    ${If} $1 P<> 0
      ${IPersistFile::Load} $1 '("${shortcut}", ${STGM_READ})'
      System::Alloc ${MAX_PATH}
      Pop $2
      ${IShellLink::GetPath} $0 '(.r2, ${MAX_PATH}, 0, ${SLGP_RAWPATH})'
      StrCpy $3 $2
      System::Free $2
      ${IUnknown::Release} $1 ""
    ${EndIf}
    ${IUnknown::Release} $0 ""
  ${EndIf}
  Push $3
!macroend

; The app labels its shortcut by edition ("WinCommander Pro", "WinCommander Free";
; see set_app_display_label, which renames per-user shortcuts, and 3.7.0 lab PC01
; ended with a machine-wide "WinCommander Pro.lnk" left behind, origin not
; established). The generated uninstall section only looks for the exact product
; name, so such a file survived and pointed at nothing. Remove such a
; shortcut only when it is ours: its target is inside this install folder, or no
; longer exists anywhere (the stranded case). A shortcut with one of these names that
; points at something that still exists is not ours and stays, as does one whose
; target cannot be judged (no path, a UNC path, an unexpanded %VARIABLE%).
; Uses $0-$3 and $R2, $R3, $R4, $R6.
!macro WC_REMOVE_OWNED_EDITION_SHORTCUT shortcut
  ${If} ${FileExists} "${shortcut}"
    !insertmacro WC_GET_SHORTCUT_TARGET "${shortcut}"
    Pop $R2
    StrCpy $R4 $R2 2 1
    ${If} $R4 == ":\"
      ; $R6: the target as a 64-bit path. WOW64 spells C:\Program Files as
      ; C:\Program Files (x86) for a 32-bit installer.
      StrCpy $R6 $R2
      StrLen $R4 "$PROGRAMFILES32\"
      StrCpy $R3 $R2 $R4
      ${If} $R3 == "$PROGRAMFILES32\"
        StrCpy $R3 $R2 "" $R4
        StrCpy $R6 "$PROGRAMFILES64\$R3"
      ${EndIf}
      StrCpy $R3 0
      StrLen $R4 "$INSTDIR\"
      StrCpy $R4 $R6 $R4
      ${If} $R4 == "$INSTDIR\"
        StrCpy $R3 1
      ${Else}
        ; A 32-bit installer would look for a System32 target in SysWOW64.
        ${If} ${RunningX64}
          ${DisableX64FSRedirection}
        ${EndIf}
        ${IfNot} ${FileExists} "$R2"
        ${AndIfNot} ${FileExists} "$R6"
          StrCpy $R3 1
        ${EndIf}
        ${If} ${RunningX64}
          ${EnableX64FSRedirection}
        ${EndIf}
      ${EndIf}
      ${If} $R3 = 1
        !insertmacro UnpinShortcut "${shortcut}"
        Delete "${shortcut}"
      ${EndIf}
    ${EndIf}
  ${EndIf}
!macroend

; Both edition labels in one Start Menu / Desktop folder.
!macro WC_REMOVE_OWNED_EDITION_SHORTCUTS folder
  !insertmacro WC_REMOVE_OWNED_EDITION_SHORTCUT "${folder}\WinCommander Pro.lnk"
  !insertmacro WC_REMOVE_OWNED_EDITION_SHORTCUT "${folder}\WinCommander Free.lnk"
!macroend

!macro NSIS_HOOK_PREUNINSTALL
  ; Confirm the licence-seat release before anything is closed, stopped or
  ; deleted: an aborted uninstall must leave the app and service working.
  ; Updates (`/UPDATE`) never release the seat.
  ClearErrors
  ${GetOptions} $CMDLINE "/UPDATE" $R7
  ${If} ${Errors}
    !insertmacro WC_RELEASE_LICENSE_SEAT_OR_ABORT
  ${EndIf}
  ; Stop and remove only the user-mode WinCommander service. Do not issue an
  ; SCM stop/delete for WinCommanderEncVol or VeraCrypt: a loaded kernel driver
  ; is released by Windows at reboot and must never block app removal.
  ; This applies to /UPDATE as well as a full uninstall. In particular, an
  ; update must see SCM confirm STOPPED before it asks SCM to delete the old
  ; record, or the old service can keep the payload open during replacement.
  ; Standalone removal uses the same exact-path graceful-then-forced close.
  ; The update path has already done this in PREINSTALL, but repeating it is
  ; harmless and prevents an interactive uninstall from leaving the EXE locked.
  !insertmacro WC_CLOSE_OWNED_DESKTOP_APP_OR_ABORT "uninstall"
  Delete "${WC_CALCULATOR_EXE}"
  !insertmacro WC_STOP_OWNED_SERVICE_OR_ABORT "uninstall" "un"
  !insertmacro WC_DELETE_OWNED_SERVICE_OR_ABORT "uninstall"
  ; Updates retain the canonical task so POSTINSTALL can migrate the legacy
  ; disabled-task preference. A full uninstall removes verified owned routes.
  ClearErrors
  ${GetOptions} $CMDLINE "/UPDATE" $R7
  ${If} ${Errors}
    !insertmacro WC_LOAD_PROGRAMDATA_OR_ABORT "uninstall"
    !insertmacro WC_REMOVE_AUTOSTART_ROUTES_OR_ABORT "uninstall"
    InitPluginsDir
    File /oname=$PLUGINSDIR\wincommander-migrate-legacy-user-launches.ps1 "${WC_LEGACY_LAUNCH_MIGRATION}"
    !insertmacro WC_SELECT_NATIVE_POWERSHELL $R8
    nsExec::ExecToStack '"$R8" -NoProfile -NonInteractive -ExecutionPolicy Bypass -File "$PLUGINSDIR\wincommander-migrate-legacy-user-launches.ps1" -SharedExecutable "$INSTDIR\wincommander-free.exe" -Uninstall'
    Pop $0
    Pop $1
    !insertmacro WC_WRITE_LIFECYCLE_DIAGNOSTIC "uninstall-profile-autostart-cleanup" "$0" "$1"
    ${If} $0 != 0
      Abort "WinCommander could not remove per-user automatic startup routes. See installer-lifecycle.log."
    ${EndIf}
    ; Remove WinCommander's remaining tasks (current and 3.6.x names) and the
    ; task folders once empty. Best effort: never blocks an uninstall.
    File /oname=$PLUGINSDIR\wincommander-migrate-system-maintenance-tasks.ps1 "${WC_MIGRATE_SYSTEM_MAINTENANCE_TASKS}"
    !insertmacro WC_SELECT_NATIVE_POWERSHELL $R8
    nsExec::ExecToStack '"$R8" -NoProfile -NonInteractive -ExecutionPolicy Bypass -File "$PLUGINSDIR\wincommander-migrate-system-maintenance-tasks.ps1" -Uninstall'
    Pop $0
    Pop $1
    !insertmacro WC_WRITE_LIFECYCLE_DIAGNOSTIC "uninstall-task-cleanup" "$0" "$1"
    ; With the Fleet agent task gone nothing refreshes Fleet's policy values, and
    ; the mode flags are the app's own. Never touches Group Policy's key.
    !insertmacro WC_CLEAR_MACHINE_REGISTRY_STATE HKLM "SOFTWARE\ServaLabs\WinCommander\FleetPolicy" "SOFTWARE\WinCommander"
  ${EndIf}

  ; Tauri marks an in-place replacement with /UPDATE. An update must retain
  ; every user and machine data file (preferences, encrypted settings, licence,
  ; Pro runtime state, logs, and caches). Only an explicit uninstall may reach
  ; the cleanup below.
  ClearErrors
  ${GetOptions} $CMDLINE "/UPDATE" $R7
  ${IfNot} ${Errors}
    Goto wc_uninstall_cleanup_done
  ${EndIf}

  ; POSTINSTALL copies the service out of resources into the product root; the
  ; generated Uninstall section only removes Tauri's own resources. The service
  ; is already stopped and deleted above, so remove its executable here.
  Delete /REBOOTOK "${WC_SERVICE_EXE}"

  ReadRegStr $0 HKCU "Software\Microsoft\Windows\CurrentVersion\Run" "WinCommander Hide Recovery"
  StrCmp $0 '$\"$INSTDIR\wincommander-free.exe$\" --hide-recovery-listener' 0 +2
  DeleteRegValue HKCU "Software\Microsoft\Windows\CurrentVersion\Run" "WinCommander Hide Recovery"

  ; An explicit product uninstall removes machine-owned WinCommander components,
  ; including the separately delivered Pro runtime and device policy/state.
  ; The one exception is the device-bound licence token, which is moved out of
  ; the product root and restored after cleanup.  Encrypted Vault containers
  ; are user-chosen files outside this product root and are never touched.
  ; If the token cannot be moved, leave the root intact rather than risk a
  ; licence loss; the removed executable and service remain uninstalled.
  InitPluginsDir
  IfFileExists "$R5\WinCommander\license_cache.json" 0 wc_remove_machine_data
    ClearErrors
    Rename "$R5\WinCommander\license_cache.json" "$PLUGINSDIR\wincommander-license_cache.json"
    IfErrors wc_preserve_license_failed
  wc_remove_machine_data:
    ; Keep the cleanup journal if service shutdown could not close a driver slot.
    ; Permission policies are removed below; the journal grants no new mount access.
    FindFirst $R0 $R1 "$R5\WinCommander\*"
    wc_remove_machine_data_next:
      StrCmp $R1 "" wc_remove_machine_data_end
      StrCmp $R1 "." wc_remove_machine_data_skip
      StrCmp $R1 ".." wc_remove_machine_data_skip
      StrCmp $R1 "policy" wc_remove_machine_data_skip
      RMDir /r "$R5\WinCommander\$R1"
      Delete "$R5\WinCommander\$R1"
    wc_remove_machine_data_skip:
      FindNext $R0 $R1
      Goto wc_remove_machine_data_next
    wc_remove_machine_data_end:
      FindClose $R0
    FindFirst $R0 $R1 "$R5\WinCommander\policy\*"
    wc_remove_policy_data_next:
      StrCmp $R1 "" wc_remove_policy_data_end
      StrCmp $R1 "." wc_remove_policy_data_skip
      StrCmp $R1 ".." wc_remove_policy_data_skip
      StrCmp $R1 "vault-active-mounts-v1.json" wc_remove_policy_data_skip
      RMDir /r "$R5\WinCommander\policy\$R1"
      Delete "$R5\WinCommander\policy\$R1"
    wc_remove_policy_data_skip:
      FindNext $R0 $R1
      Goto wc_remove_policy_data_next
    wc_remove_policy_data_end:
      FindClose $R0
    RMDir "$R5\WinCommander\policy"
    CreateDirectory "$R5\WinCommander"
    ; Restore the device-data ACL before putting the retained entitlement back.
    ; Standard users may read it but cannot replace the shared token or state.
    nsExec::ExecToStack '"${WC_ICACLS_EXE}" "$R5\WinCommander" /inheritance:r /grant:r "*S-1-5-18:(OI)(CI)F" "*S-1-5-32-544:(OI)(CI)F" "*S-1-5-32-545:(OI)(CI)RX"'
    Pop $0
    Pop $1
    ${If} $0 != 0
      !insertmacro WC_WRITE_LIFECYCLE_DIAGNOSTIC "uninstall-restore-machine-data-acl" "$0" "$1"
    ${EndIf}
    IfFileExists "$PLUGINSDIR\wincommander-license_cache.json" 0 wc_remove_legacy_current_user
      ClearErrors
      Rename "$PLUGINSDIR\wincommander-license_cache.json" "$R5\WinCommander\license_cache.json"
      IfErrors wc_restore_license_failed
  wc_remove_legacy_current_user:
    ; Per-user state remains intact. The verified migration above removes only
    ; obsolete wincommander-free.exe/uninstall.exe/resources/scripts payloads
    ; from every profile, never the complete LocalAppData product directory.
    DeleteRegKey HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\WinCommander"
    Goto wc_uninstall_cleanup_done
  wc_preserve_license_failed:
    !insertmacro WC_WRITE_LIFECYCLE_DIAGNOSTIC "uninstall-preserve-license" "failed" "$R5\WinCommander\license_cache.json"
    ; Preserve the entitlement rather than deleting its parent directory, but
    ; never retain Vault authority after an explicit uninstall. These are the
    ; complete machine-owned Vault journals; Vault containers are user-chosen
    ; files outside ProgramData and are deliberately not touched.
    ClearErrors
    Delete "$R5\WinCommander\policy\vault-access-v1.json"
    IfErrors wc_remove_vault_policy_failed
    ; Retain the active cleanup journal even if licence preservation failed.
    Delete "$R5\WinCommander\policy\vault-personal-v1.json"
    IfErrors wc_remove_vault_policy_failed
    Goto wc_remove_legacy_current_user
  wc_remove_vault_policy_failed:
      !insertmacro WC_WRITE_LIFECYCLE_DIAGNOSTIC "uninstall-remove-vault-policy" "failed" "$R5\WinCommander\policy"
    Goto wc_remove_legacy_current_user
  wc_restore_license_failed:
    !insertmacro WC_WRITE_LIFECYCLE_DIAGNOSTIC "uninstall-restore-license" "failed" "$PLUGINSDIR\wincommander-license_cache.json"
  wc_uninstall_cleanup_done:
!macroend

!macro NSIS_HOOK_POSTUNINSTALL
  ; A completed product uninstall leaves no WinCommander files in the program
  ; folder. The lifecycle log is written during PREUNINSTALL, after the
  ; generated section has already tried to remove the folder, so remove both
  ; here. An aborted uninstall never reaches this hook and keeps its log.
  ; Updates (`/UPDATE`) keep the log for the following install.
  ClearErrors
  ${GetOptions} $CMDLINE "/UPDATE" $R7
  ${If} ${Errors}
    Delete "${WC_LIFECYCLE_DIAGNOSTIC_LOG}"
    RMDir "$INSTDIR"
  ${EndIf}
!macroend
