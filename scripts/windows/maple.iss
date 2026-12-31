#ifndef MAPLE_DIST
  #define MAPLE_DIST "..\..\dist\maple-win64"
#endif
#ifndef STAGE_DIR
  #define STAGE_DIR "..\..\dist\usb-stage"
#endif
#ifndef OUT_DIR
  #define OUT_DIR "..\..\dist"
#endif

[Setup]
AppId={{9B7E5C42-3A61-4F90-8E21-5D1A2B3C4D5E}
AppName=Maple
AppVersion=0.1.0
AppPublisher=Maple
DefaultDirName={autopf}\Maple
DefaultGroupName=Maple
OutputDir={#OUT_DIR}
OutputBaseFilename=Maple-Setup
Compression=lzma2/fast
SolidCompression=no
WizardStyle=modern
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
PrivilegesRequired=admin
DisableProgramGroupPage=yes
SetupIconFile=..\..\assets\icons\maple.ico

[Types]
Name: "full"; Description: "Full studio setup (recommended)"
Name: "custom"; Description: "Custom installation"; Flags: iscustom

[Components]
Name: "maple"; Description: "Maple Practice Studio (required)"; Types: full custom; Flags: fixed
Name: "pneuma"; Description: "Tool - Pneuma Song Bundle (9 FLAC Audio Mixes + Guitar Pro Tab)"; Types: full
#if FileExists(AddBackslash(STAGE_DIR) + "installers\BIAS_FX_2_Setup.exe")
Name: "biasfx2"; Description: "BIAS FX 2 Installer (interactive setup)"; Types: full
#endif
Name: "presets"; Description: "Tool - Pneuma BIAS FX 2 Presets & MIDI Map"; Types: full
#if FileExists(AddBackslash(STAGE_DIR) + "installers\loopMIDI_Setup.exe")
Name: "loopmidi"; Description: "loopMIDI Virtual MIDI Port (for AUTO scene switching)"; Types: full
#endif

[Files]
; Core Maple runtime & MSYS2 GTK4/Cairo/mpv/ffmpeg DLLs
Source: "{#MAPLE_DIST}\*"; DestDir: "{app}"; Flags: ignoreversion recursesubdirs createallsubdirs; Components: maple

; Pre-compressed Pneuma Audio Mixes & Guitar Pro tab
#if DirExists(AddBackslash(STAGE_DIR) + "songs")
Source: "{#STAGE_DIR}\songs\*.flac"; DestDir: "{userdocs}\BIAS-FX2\songs"; Flags: ignoreversion recursesubdirs createallsubdirs nocompression; Components: pneuma
Source: "{#STAGE_DIR}\songs\*"; Excludes: "*.flac"; DestDir: "{userdocs}\BIAS-FX2\songs"; Flags: ignoreversion recursesubdirs createallsubdirs; Components: pneuma
#endif

; Staged Pneuma BIAS FX 2 Presets & MIDI map (passed to maple.exe --install-bundle-presets)
#if DirExists(AddBackslash(STAGE_DIR) + "pneuma-presets")
Source: "{#STAGE_DIR}\pneuma-presets\*"; DestDir: "{tmp}\pneuma-presets"; Flags: ignoreversion recursesubdirs createallsubdirs deleteafterinstall; Components: presets
#endif

; Optional local installers (stored uncompressed for fast build & extraction)
#if FileExists(AddBackslash(STAGE_DIR) + "installers\BIAS_FX_2_Setup.exe")
Source: "{#STAGE_DIR}\installers\BIAS_FX_2_Setup.exe"; DestDir: "{tmp}"; Flags: nocompression deleteafterinstall; Components: biasfx2
#endif
#if FileExists(AddBackslash(STAGE_DIR) + "installers\loopMIDI_Setup.exe")
Source: "{#STAGE_DIR}\installers\loopMIDI_Setup.exe"; DestDir: "{tmp}"; Flags: nocompression deleteafterinstall; Components: loopmidi
#endif

[Icons]
Name: "{group}\Maple"; Filename: "{app}\maple.exe"; IconFilename: "{app}\maple.ico"
Name: "{autodesktop}\Maple"; Filename: "{app}\maple.exe"; IconFilename: "{app}\maple.ico"

[Run]
#if FileExists(AddBackslash(STAGE_DIR) + "installers\BIAS_FX_2_Setup.exe")
Filename: "{tmp}\BIAS_FX_2_Setup.exe"; StatusMsg: "Running BIAS FX 2 installer..."; Flags: waituntilterminated; Components: biasfx2
#endif
#if FileExists(AddBackslash(STAGE_DIR) + "installers\loopMIDI_Setup.exe")
Filename: "{tmp}\loopMIDI_Setup.exe"; StatusMsg: "Running loopMIDI installer..."; Flags: waituntilterminated skipifsilent; Components: loopmidi
#endif
#if DirExists(AddBackslash(STAGE_DIR) + "pneuma-presets")
Filename: "{app}\maple.exe"; Parameters: "--install-bundle-presets ""{tmp}\pneuma-presets"""; StatusMsg: "Importing or staging Pneuma BIAS FX 2 presets..."; Flags: runhidden waituntilterminated; Components: presets
#endif
Filename: "{app}\maple.exe"; Description: "Launch Maple"; Flags: nowait postinstall skipifsilent

[Messages]
FinishedLabel=Setup has finished installing Maple.%n%nIf this is a fresh BIAS FX 2 installation, launch BIAS FX 2 once to sign in and initialize its library, close it, then open Settings in Maple and click "Import Pneuma Presets".%n%nFor AUTO scene switching on Windows, run loopMIDI with a port named "Maple MIDI".
