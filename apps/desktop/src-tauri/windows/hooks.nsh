; Removes the browser-integration entries the app writes at start-up, so an uninstalled
; Nova leaves no native-messaging registration pointing at a missing file.
!macro NSIS_HOOK_POSTUNINSTALL
  DeleteRegKey HKCU "Software\Google\Chrome\NativeMessagingHosts\app.nova.host"
  DeleteRegKey HKCU "Software\Microsoft\Edge\NativeMessagingHosts\app.nova.host"
  DeleteRegKey HKCU "Software\BraveSoftware\Brave-Browser\NativeMessagingHosts\app.nova.host"
  DeleteRegKey HKCU "Software\Mozilla\NativeMessagingHosts\app.nova.host"
!macroend
