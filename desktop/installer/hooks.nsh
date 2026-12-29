; Tauri's own check looks for Orchestra.exe, which only starts the app and ends. The app is
; orchestra-desktop.exe: while it runs its file can't be replaced or deleted. This asks first, and
; ends it; its agents end with it.
!macro NSIS_HOOK_PREINSTALL
  !insertmacro CheckIfAppIsRunning "$INSTDIR\orchestra-desktop.exe" "${PRODUCTNAME}"
!macroend

!macro NSIS_HOOK_PREUNINSTALL
  !insertmacro CheckIfAppIsRunning "$INSTDIR\orchestra-desktop.exe" "${PRODUCTNAME}"
!macroend
