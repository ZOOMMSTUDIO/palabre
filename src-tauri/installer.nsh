; À la désinstallation, Palabre quitte la liste des navigateurs de Windows. Une mise à jour n'y touche pas.
!macro NSIS_HOOK_POSTUNINSTALL
  ${If} $UpdateMode <> 1
    DeleteRegValue HKCU "Software\RegisteredApplications" "Palabre"
    DeleteRegKey HKCU "Software\Clients\StartMenuInternet\Palabre"
    DeleteRegKey HKCU "Software\Classes\PalabreURL"
  ${EndIf}
!macroend
