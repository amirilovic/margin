# FilmCraft video editor

FilmCraft's video editor as a Margin extension. Margin starts `filmcraft-margin --margin-editor`, one process for every video tab. It opens `*.mp4`, `*.m4v`, `*.mov` and `*.fcproj`, and writes only the `.fcproj` project beside the video.

## Imports

The agent's `import_files` brings photos, clips and sound into the open project: Margin checks the paths and calls FilmCraft's `media_import` tool, which the agent cannot call itself. A person uses the Import… button in the status bar, Cmd+I or a drop on the tab, and sees the result in the Project panel. A project's ingest settings are ignored, so the files are only read: nothing is copied, transcoded or proxied beside them, and the project file still holds its own ingest settings. The agent's `command_list` shows `file.import`, `file.importImageSequence`, `file.importFromMediaBrowser`, `edit.pasteMedia` and `media.relink` as blocked by Margin, with `instead: "import_files"`.

## Exports

File > Export opens FilmCraft's own Export screen for the active sequence, the same screen its Export button opens. Nothing is written until you confirm there. A strip at the top of the tab shows each running export with a progress bar and a Cancel button, whether you started it, the agent did or `margin export` did.

The agent's `export_formats` and `export_document` and the CLI's `margin export <project>.fcproj --format mp4` go through Margin's shared export. They write one format, `mp4` (H.264 and AAC), and nothing else: no other formats, presets or ranges.

- The video is the whole active sequence, whatever In and Out marks it has, at the sequence's frame size and rate. The settings are the preset the Export screen starts with, "Match Source – Adaptive High Bitrate".
- It includes unsaved edits. The export does not save, mark the project changed or touch the undo stack.
- FilmCraft renders on its own background job and writes into the temporary file Margin names, so a long export does not block the tab or travel over the control channel. Margin moves the file to the target when it is complete. A failed or cancelled export leaves no file.
- `options: {"captions": true}` burns the sequence's captions into the picture. Without it the captions are not in the video, and the result has a warning that says so.
- Margin refuses a target that exists unless the request asks to overwrite. FilmCraft also refuses the project file and the project's source media as a target.
- A project with no sequence, or an empty one, fails with "There is nothing to export" and writes no file. On Linux a system without an H.264 or AAC encoder fails with the sentence that names the package to install.
- The agent cannot run FilmCraft's own export commands (`mode.export`, `file.exportMedia`, `file.exportFrame` and `export.*`). `command_list` shows them as blocked by Margin (`blockedBy: "margin"`) with `instead: "export_document"`, and running one is refused with a sentence that names Margin's export.

`app/src/export.rs` has the export, `app/src/editor.rs` the hooks Margin calls, and `vendor/PATCHES.md` patch 27 the strip.

## Codecs

H.264, HEVC and AAC go through the codecs the operating system provides: VideoToolbox and AudioToolbox on macOS, Media Foundation on Windows, GStreamer on Linux. FilmCraft's own H.264, HEVC and AAC codecs are not in the build (`vendor/PATCHES.md`). A codec the machine lacks gives a sentence that names what to install.

On Linux the build links no codec library. It loads GStreamer at run time (`libgstreamer-1.0.so.0`) and uses the plugins the system has. H.264 and HEVC decode through VA-API or NVDEC where the driver offers them and through a GStreamer decoder otherwise. AAC decode and encode and H.264 export use GStreamer elements. The window needs `libasound.so.2` for sound. When GStreamer or a codec is missing, the tab gives the install command for the running distribution (apt, dnf, zypper or pacman).

## Windows build was not checked on real hardware

The Windows build was not checked on real hardware. Hardware video decoding, hardware H.264 export (NVENC) and sound sync have not been tried on a computer with a graphics card and speakers. They were built and tested with Microsoft's software codecs only. If a hardware decoder or NVENC fails, FilmCraft falls back to the software path, and a test forces that failure.

## Linux build was not checked on real hardware

The Linux build was not checked on real hardware. VA-API and NVDEC decoding, NVENC export and sound sync were not tried on a computer with a graphics card and speakers. Decoding, export and the missing-codec sentences were tested in containers (Ubuntu 22.04 and 24.04, Debian 12, Fedora 41, openSUSE Tumbleweed) with GStreamer's software elements. If VA-API or NVDEC fails in the middle of a stream, FilmCraft continues in GStreamer, and a test forces that failure.
