# FilmCraft video editor

FilmCraft's video editor as a Margin extension. Margin starts `filmcraft-margin --margin-editor`, one process for every video tab. It opens `*.mp4`, `*.m4v`, `*.mov` and `*.fcproj`, and writes only the `.fcproj` project beside the video.

## Codecs

H.264, HEVC and AAC go through the codecs the operating system provides: VideoToolbox and AudioToolbox on macOS, Media Foundation on Windows. FilmCraft's own H.264, HEVC and AAC codecs are not in the build (`vendor/PATCHES.md`). A codec the machine lacks gives a sentence that names what to install.

## Windows build was not checked on real hardware

The Windows build was not checked on real hardware. Hardware video decoding, hardware H.264 export (NVENC) and sound sync have not been tried on a computer with a graphics card and speakers. They were built and tested with Microsoft's software codecs only. If a hardware decoder or NVENC fails, FilmCraft falls back to the software path, and a test forces that failure.

On Windows the last 21 milliseconds of a file's sound are left out. Microsoft's AAC decoder returns each block of sound with the next block, and FilmCraft has no block after the last one to ask for it.
