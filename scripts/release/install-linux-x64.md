1. Download `{file}` and `{file}.sha256` into the same folder.
2. Check the file: `sha256sum -c {file}.sha256`. It prints `OK`.
3. Make it runnable with `chmod +x {file}`, then run `./{file}`. The build needs glibc 2.35 or newer (Ubuntu 22.04, Debian 12, Fedora 36 and later).
4. Without FUSE, run `./{file} --appimage-extract-and-run`.
5. Choose Margin > Add to applications menu... to put Margin in the applications menu and register its file types.

The rendered view of an HTML file needs WebKitGTK 4.1 (2.44 or newer). Audio and video need GStreamer and its plugins. Without them Margin still runs, and says which package is missing.

| System | WebKitGTK 4.1 | GStreamer and plugins |
|---|---|---|
| Ubuntu and Debian | `sudo apt install libwebkit2gtk-4.1-0` | `sudo apt install gstreamer1.0-plugins-base gstreamer1.0-plugins-good gstreamer1.0-libav` |
| Fedora | `sudo dnf install webkit2gtk4.1` | `sudo dnf install gstreamer1-plugins-base gstreamer1-plugins-good gstreamer1-plugin-libav gstreamer1-plugin-openh264` |
| openSUSE | `sudo zypper install libwebkit2gtk-4_1-0` | `sudo zypper install gstreamer-plugins-base gstreamer-plugins-good gstreamer-plugins-libav` |
| Arch | `sudo pacman -S webkit2gtk-4.1` | `sudo pacman -S gstreamer gst-plugins-base gst-plugins-good gst-libav` |

Ubuntu GNOME, Debian GNOME and Fedora Workstation install WebKitGTK already. Kubuntu and Fedora KDE do not, and KDE desktops often lack it.

Margin runs the rendered page in WebKit's sandbox and never without it. The sandbox needs bubblewrap (`sudo apt install bubblewrap`, `sudo dnf install bubblewrap`, `sudo zypper install bubblewrap` or `sudo pacman -S bubblewrap`), which WebKitGTK usually installs, and unprivileged user namespaces. Ubuntu 24.04 and later restrict those with AppArmor until a profile for bubblewrap is loaded:

```
sudo apt install apparmor-profiles && sudo cp /usr/share/apparmor/extra-profiles/bwrap-userns-restrict /etc/apparmor.d/ && sudo apparmor_parser -r /etc/apparmor.d/bwrap-userns-restrict
```

When the sandbox cannot start, the HTML tab shows the source and a card with the reason. It does not run the page unsandboxed.

Margin does not update itself on Linux. Download the next release by hand. The AppImage is not signed.
