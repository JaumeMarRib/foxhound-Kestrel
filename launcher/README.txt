foxhound-Kestrel (fork of foxhound v0.8.3.5)
====================================

A compatibility layer that runs Xbox Series (GDK) executables on Windows.
It has been developed and tested against one title so far; other programs
are not expected to run without further work. No game files are included.

What you need
-------------
- The game's files (its folder with the .exe), from a copy you may run.
- The title profile: two files supplied separately, profile.toml and
  bcpack-tables.bin (see "The title profile" below). The game starts
  without them, but much is missing.
- Windows 11, or Windows 10 22H2: there the launcher offers to fetch
  Microsoft's newer Direct3D 12 runtime (about 20 MB, once) before the first
  start. Linux with Proton or Wine: not tested by us.
- A Direct3D 12 graphics card (Shader Model 6.6, mesh shaders) with a
  current driver. Developed on NVIDIA RTX; AMD runs, with defaults chosen
  for NVIDIA; Intel Arc is not tested.
- 32 GB of RAM recommended, 16 GB at least; RAM and page file together
  52 GB, or a page file that Windows manages. An SSD, and about 10 GB free
  for the caches.
- 12 GB of video memory for the Series X profile at 1440p. Less: the
  Series S profile ("1080p class"); Recommended picks it for you.
- Only for DLSS: NVIDIA's Streamline SDK, downloaded by you
  (github.com/NVIDIA-RTX/Streamline, a release .zip; its licence does not let
  it be shipped here).
- Only for FSR: AMD's FidelityFX SDK 2.x, downloaded by you
  (github.com/GPUOpen-LibrariesAndSDKs/FidelityFX-SDK).

Start
-----
1. Unpack the whole .zip into one folder. Keep foxhound-Kestrel.exe and victory.exe
   together.
2. Start foxhound-Kestrel.exe. Windows may warn about an unknown publisher (the
   programs are not signed): "More info" > "Run anyway". You can build both
   programs yourself from the source instead (see the repository's README).
3. The window has three steps; the one to do next is shown in orange.
   1  Game folder     choose the folder of your copy of the game (asked once;
                      the .exe in it is found).
   2  Title profile   should say "Loaded". If not, see below.
   3  Settings        chosen for your PC at the first start ("Recommended").
                      "Preset" switches between Recommended, Best
                      performance, Balanced and Best quality; "All
                      settings..." has every option.
   A shortcut "foxhound-Kestrel" is put on the desktop on the first start.
4. Under the settings, one line says what the next run will be (output,
   upscaler, frame generation, frame rate). An orange "Not applied now" line
   names any choice that cannot apply yet, and why.
5. Press Play. If a choice cannot apply, Play says so first and offers to load
   the title profile, to play without those choices, or to go back.
6. "Getting ready": the game's shaders are translated (a few minutes, once
   per version of foxhound-Kestrel and of the title profile) and the pipelines earlier
   runs used are compiled (seconds; minutes after an update of foxhound-Kestrel or of
   the graphics driver). The 0.8.3.5 title profile lists the game's pipelines:
   the first time, all of them are compiled before the game starts (many
   minutes, once; those the game draws first come first). Let it finish.
   Cancel keeps what is done. "Skip: start now" starts the game at once: the
   pipelines not compiled yet are compiled while you play, and until each is
   ready what it draws is missing and the frame rate is low.
7. While playing, F1 opens the settings. Each one says whether it takes
   effect "at once" or "after restart". "Controls", "Restart the game" and
   "Quit the game" are there too.

The title profile
-----------------
Two files, supplied separately from foxhound-Kestrel: profile.toml and
bcpack-tables.bin. They tell foxhound-Kestrel where the game sets its output size,
upscaler and frame rate, which of its shaders need fixes, and how to unpack
its BCPack textures.

Use them in one of these ways:
- Put both files beside foxhound-Kestrel.exe (or in a folder inside it, or beside
  the game's .exe), then press Play or restart foxhound-Kestrel.
- Or press "Load title profile..." and choose profile.toml (keep
  bcpack-tables.bin beside it). They are checked against your game and
  copied to %LOCALAPPDATA%\foxhound-kestrel\profiles. A copy loaded this way wins
  over copies elsewhere.
- A profile*.toml in your Downloads folder or on the desktop is found and
  offered ("Install found profile"). Renamed copies such as
  "profile (1).toml" work.

Step 2 then says "Loaded" and from where. When it says something else:
- "Not loaded": no profile was found. Do one of the above.
- "Not used: <reason>": a profile was found but cannot be used (for example
  a damaged or incomplete file). Load a good copy.
- "Loaded, for another copy of the game's .exe": the profile was made for
  another version of the .exe. Its shader fixes are used; its 1440p,
  DLSS/FSR and frame-rate parts are not.
- "No bcpack-tables.bin": put the table file beside profile.toml.

Without the title profile the game still starts, but:
- no 1440p or 3440x1440 output: the Series X profile runs at the game's own
  4K output, which is heavier;
- no DLSS, no FSR, no frame generation;
- no 40 or 60 fps: the game's own 30;
- textures packed with BCPack show flat colour (the table file is needed
  for them even with a profile);
- the light estimate ("Dark areas") cannot find the game's light passes:
  the game's own light runs with nothing to stop its rays, and lit rooms
  and places flood with white glare;
- the "Water" choice does nothing, and some known shader faults are not
  fixed.
Those rows show "Needs the title profile" in place of their choices. Your
choices are kept and apply once the profile is loaded.

The profile handed out with this version also keeps the game's HUD and
menus at their console size at 1440p (also on a 1080p monitor, where the
1440p picture is scaled down). The profile of 0.8.3 still works, with the
HUD and menus drawn larger at 1440p; step 2 says so.

Presets
-------
Recommended       checks this PC (graphics card and its memory, monitor,
                  RAM, processor threads, Windows' GPU scheduling) and picks
                  from that. Only a 12 GB card with 32 GB of RAM was measured;
                  for other hardware its choices are rules, not tests.
Best performance  Recommended with DLSS or FSR at Performance (scene at
                  50%), and with the title profile the water's light left
                  out.
Balanced          Recommended with DLSS or FSR at Balanced (58%).
Best quality      Recommended with DLSS or FSR at Quality (67%; Balanced
                  on cards under 10 GB).
A preset changes only the scene size of an upscaler Recommended turns on:
without the Streamline or FidelityFX folder there is none to change.
Custom            shown when you changed rows yourself.
"Recommended settings..." in All settings shows what it would change and
changes it only if you agree.

All settings
------------
Picture
  Resolution          1080p class = Series S profile (lightest);
                      1440p or 3440x1440 = Series X profile at that size
                      (needs the title profile; at 1440p this version's
                      profile keeps the HUD at its console size); 4K = the
                      game's own output.
  Display             Fullscreen (black bars keep the picture's aspect ratio
                      when the monitor differs) / borderless window / window.
  DLSS                Off / DLAA / Quality / Balanced / Performance / Ultra
                      Performance. NVIDIA RTX; needs the title profile and
                      the Streamline folder. DLAA has a known fault at 1440p:
                      white blocks low in the picture, on lit floors. Use
                      Quality until it is fixed.
  FSR upscaling       Off / FSR (FSR 4 where the driver offers it, else 3.1) /
                      FSR 3.1. Any card; used only when DLSS is off. Needs the
                      title profile and the FidelityFX folder.
  FSR quality         The scene size FSR starts from: Quality (67%) /
                      Balanced (58%) / Performance (50%) / Ultra Performance
                      (33%).
  Frame generation    DLSS 2x: RTX 40 or later, with DLSS. AMD FSR 2x: any
                      card, with DLSS (not DLAA) or FSR upscaling. Lossless
                      Scaling: start it yourself. Best from a steady 30 fps.
  Frame generation    Keep it on, or turn it off while the game runs under
  under 30 fps        30 fps.
Light and water
  Dark areas          How much light reaches rooms and shadows while ray
                      tracing is off (0.6 to 1.6; 0.8 as tested). Needs the
                      title profile.
  Water               With its light (dark patches can show) / no dark
                      patches (darker water, faster). Needs the title profile.
  Ray tracing         Off / software (experimental; up to 4 GB more video
                      memory: asked first on cards under 12 GB). Hardware
                      ray tracing for shadows is only in Further switches,
                      for testers: HW_RT=1 and HW_RT_LIFT=shadows.
Performance
  Frame rate          30 fps (the game's own) / 40 / 60 / no limit. Other
                      than 30 needs the title profile.
  VRAM limit          The most video memory the layer plans with. Auto = what
                      Windows reports; only limits under your card's memory
                      are listed.
  Texture loading     Auto / all detail loaded / detail on demand (less video
                      memory; textures can stay blurry or missing).
  PC memory           Normal / save PC memory (for 16 GB PCs; experimental).
  Process priority    Normal / above normal / high. Changes at once.
Game
  Player (saves)      Players 1 to 4, each with its own saves and settings.
  PlayStation pads    Read directly (USB and Bluetooth) / only through
                      Windows (choose this with Steam Input or DS4Windows).
On screen and diagnostics
  Frame-rate counter  A small frame-rate figure in a corner of the picture.
                      With frame generation a second line shows the frames
                      shown; while pipelines are being made, a line counts
                      them.
  Statistics on screen  Frame rate, longest frame, draws, memory (F3 hides
                      and shows it).
  Layer build         Release / diagnostics (needs victory-diag.exe, built
                      from the source; F2 saves the frame).
  Log                 Full (for bug reports) / warnings only. The title
                      profile's state is written either way.
Folders
  Streamline SDK      the unpacked Streamline SDK, for DLSS. A folder named
                      streamline beside foxhound-Kestrel.exe is found.
  FidelityFX SDK      the unpacked FidelityFX SDK, for FSR. A folder named
                      fidelityfx beside foxhound-Kestrel.exe is found. FSR upscaling
                      needs amd_fidelityfx_upscaler_dx12.dll; FSR frame
                      generation needs amd_fidelityfx_loader_dx12.dll and
                      amd_fidelityfx_framegeneration_dx12.dll.
  Cache folder        where translated shaders and compiled pipelines are kept
                      (several GB). Choose another drive if C: is short of
                      room. "Caches..." lists what each choice removes, then
                      asks: "Clear old builds" (the translated shaders of
                      other foxhound-Kestrel versions), "Prepare again" (this
                      version's translated shaders and compiled pipelines:
                      the next Play makes them again) or "Start fresh"
                      (also the list of pipelines and the patched copies:
                      the next start is a first start). Saves and settings
                      are never removed.
Further switches      One NAME=value a line (VICTORY_ is put in front); they
                      override the rows. TITLE_PROFILE_DIR and BCPACK_TABLES
                      set here are used for the profile check too. See the
                      repository's README for the switches.

Controls
--------
A gamepad works. For keyboard and mouse, "Controls" in the launcher or the F1
menu gives every pad function two keys or mouse buttons and sets mouse look
(on/off, sensitivity, invert). Changes apply at once. Defaults: WASD move,
mouse or IJKL look, Enter or Space = A, Backspace = B, X = X, Y = Y,
Esc = Menu, Tab = View, Q/E = bumpers, right/left mouse button or Z/C =
left/right trigger, F or Shift = left stick press, H or middle button = right
stick press, arrow keys = d-pad.

Where things are
----------------
Settings   %LOCALAPPDATA%\foxhound-kestrel\launcher.ini (an older foxhound-Kestrel can still
           read it)
Profiles   %LOCALAPPDATA%\foxhound-kestrel\profiles   (copies made by "Load title
           profile...")
Logs       %LOCALAPPDATA%\foxhound-kestrel\logs   (the "Logs" button; attach the
           newest foxhound-<date>-<time>.log to a bug report: its first line
           says which settings applied and which did not)
Caches     %LOCALAPPDATA%\victory\cache   (shaders and pipelines; safe to delete)
Saves      %LOCALAPPDATA%\victory\data
Mods       %LOCALAPPDATA%\victory\mods    (every .dll there is loaded; only
           ones you trust; remove them before reporting a problem)
Controls   %LOCALAPPDATA%\foxhound-kestrel\controls.txt

Troubleshooting and known problems: the repository's README and the release
notes.
