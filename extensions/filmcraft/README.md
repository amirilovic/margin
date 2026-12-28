# FilmCraft video editor

FilmCraft's video editor as a Margin extension. Margin starts `filmcraft-margin --margin-editor`, one process for every video tab. It opens `*.mp4`, `*.m4v`, `*.mov` and `*.fcproj`, and writes only the `.fcproj` project beside the video.

## Codecs

H.264, HEVC and AAC go through the codecs the operating system provides: VideoToolbox and AudioToolbox on macOS, Media Foundation on Windows, GStreamer on Linux. FilmCraft's own H.264, HEVC and AAC codecs are not in the build (`vendor/PATCHES.md`). A codec the machine lacks gives a sentence that names what to install.

On Linux the build links no codec library. It loads GStreamer at run time (`libgstreamer-1.0.so.0`) and uses the plugins the system has. H.264 and HEVC decode through VA-API or NVDEC where the driver offers them and through a GStreamer decoder otherwise. AAC decode and encode and H.264 export use GStreamer elements. The window needs `libasound.so.2` for sound. When GStreamer or a codec is missing, the tab gives the install command for the running distribution (apt, dnf, zypper or pacman).

## Windows build was not checked on real hardware

The Windows build was not checked on real hardware. Hardware video decoding, hardware H.264 export (NVENC) and sound sync have not been tried on a computer with a graphics card and speakers. They were built and tested with Microsoft's software codecs only. If a hardware decoder or NVENC fails, FilmCraft falls back to the software path, and a test forces that failure.

On Windows the last 21 milliseconds of a file's sound are left out. Microsoft's AAC decoder returns each block of sound with the next block, and FilmCraft has no block after the last one to ask for it.

## Linux build was not checked on real hardware

The Linux build was not checked on real hardware. VA-API and NVDEC decoding, NVENC export and sound sync were not tried on a computer with a graphics card and speakers. Decoding, export and the missing-codec sentences were tested in containers (Ubuntu 22.04 and 24.04, Debian 12, Fedora 41, openSUSE Tumbleweed) with GStreamer's software elements. If VA-API or NVDEC fails in the middle of a stream, FilmCraft continues in GStreamer, and a test forces that failure.
