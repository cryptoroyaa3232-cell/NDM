Bundled at release time by CI:
- ffmpeg.exe, ffprobe.exe, yt-dlp.exe, deno.exe
- nova-host.exe (browser native-messaging bridge)
- nova-extension-chrome.zip, nova-extension-firefox.zip

The installer workflow treats all of these resources as required and fails before packaging if any are missing.
